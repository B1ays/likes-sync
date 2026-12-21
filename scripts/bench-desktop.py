"""Windows x64 desktop profile comparison. See docs/DESKTOP-BENCH.md."""
import csv
import ctypes as w
import hashlib
import http.client
import json
import os
import secrets
import socket
import sqlite3
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

TARGET = Path("target/desktop-bench").resolve()
PROFILES = ["desktop-baseline", "desktop-speed", "desktop-balanced", "release", "desktop-small", "desktop-min"]
ROUNDS = 2 * len(PROFILES)
clock = time.perf_counter
user = w.windll.user32
kernel = w.windll.kernel32
user.CreateDesktopW.restype = w.c_void_p
desktop = "LikesSyncBench" + secrets.token_hex(6)


class Startup(w.Structure):
    _fields_ = [
        ("cb", w.c_ulong), ("reserved", w.c_void_p), ("desktop", w.c_wchar_p),
        ("title", w.c_void_p), ("options", w.c_ulong * 8), ("reserved2", w.c_void_p),
        ("stdin", w.c_void_p), ("stdout", w.c_void_p), ("stderr", w.c_void_p),
    ]


class Process(w.Structure):
    _fields_ = [("handle", w.c_void_p), ("thread", w.c_void_p),
                ("pid", w.c_ulong), ("tid", w.c_ulong)]


@contextmanager
def launch(exe, args=""):
    # Run the actual application on an invisible desktop, without taking focus.
    startup = Startup(w.sizeof(Startup), None, desktop)
    proc = Process()
    command = w.create_unicode_buffer(f'"{exe}" {args}')
    if not kernel.CreateProcessW(str(exe), command, None, None, False, 0, None,
                                 None, w.byref(startup), w.byref(proc)):
        raise w.WinError()
    kernel.CloseHandle(w.c_void_p(proc.thread))
    handle = w.c_void_p(proc.handle)
    try:
        yield proc
    finally:
        kernel.TerminateProcess(handle, 0)
        kernel.WaitForSingleObject(handle, 5000)
        kernel.CloseHandle(handle)


def memory(proc):
    # PROCESS_MEMORY_COUNTERS_EX starts with two DWORDs followed by nine SIZE_Ts.
    class Counters(w.Structure):
        _fields_ = [("cb", w.c_ulong), ("faults", w.c_ulong), ("sizes", w.c_size_t * 9)]
    counters = Counters()
    if not kernel.K32GetProcessMemoryInfo(w.c_void_p(proc.handle), w.byref(counters), w.sizeof(counters)):
        raise w.WinError()
    return counters.sizes[1] / 2**20, counters.sizes[8] / 2**20


def wait_window(proc, desk):
    found = False

    @w.WINFUNCTYPE(w.c_int, w.c_void_p, w.c_ssize_t)
    def visit(hwnd, _):
        nonlocal found
        pid = w.c_ulong()
        handle = w.c_void_p(hwnd)
        user.GetWindowThreadProcessId(handle, w.byref(pid))
        if pid.value == proc.pid and user.IsWindowVisible(handle):
            title = w.create_unicode_buffer(128)
            user.GetWindowTextW(handle, title, len(title))
            found = title.value == "Likes Sync"
        return not found

    deadline = clock() + 10
    while clock() < deadline:
        user.EnumDesktopWindows(desk, visit, 0)
        if found:
            return
        time.sleep(0.001)
    raise RuntimeError("No visible Likes Sync window on the test desktop")


def fixture(root, exe, port):
    for key in ["CONFIG", "DATA", "STORAGE"]:
        os.environ[f"LIKES_SYNC_{key}_DIR"] = str(root)
    # Startup always tries to prepare models. Disallow downloads in this fixture.
    (root / "models").touch()
    (root / "settings.toml").write_text(
        f"sync_interval_minutes=0\n[classifier]\nenabled=false\n[web]\nenabled=true\nlan=false\nport={port}\n")
    subprocess.run([exe, "server", "password"], input=secrets.token_hex(24).encode() + b"\n",
                   capture_output=True, check=True)
    token = subprocess.check_output([exe, "server", "token", "create", "bench", "--read-only"])
    auth = next(line for line in token.decode().splitlines() if line.startswith("lsk_"))
    subprocess.run(["powershell.exe", "-NoProfile", "-Command", r"""
        $ErrorActionPreference = 'Stop'
        Add-Type -AssemblyName System.Drawing
        $img = [Drawing.Bitmap]::new(1920,1080)
        $g = [Drawing.Graphics]::FromImage($img)
        $rand = [Random]::new(42)
        for ($i=0; $i -lt 4000; $i++) {
            $brush = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(200,$rand.Next(256),$rand.Next(256),$rand.Next(256)))
            $g.FillEllipse($brush,$rand.Next(1920),$rand.Next(1080),$rand.Next(160),$rand.Next(160))
            $brush.Dispose()
        }
        $g.Dispose()
        $img.Save("$pwd\sample.png",[Drawing.Imaging.ImageFormat]::Png)
        $img.Save("$pwd\sample.jpg",[Drawing.Imaging.ImageFormat]::Jpeg)
        $img.Dispose()
    """], cwd=root, check=True)
    return {"Authorization": "Bearer " + auth}


def seed(root):
    db = sqlite3.connect(root / "likes.sqlite3")
    with db:
        for i in range(1, 2001):
            src = root / ("sample.jpg" if i % 2 else "sample.png")
            stamp = "2026-01-01T00:00:00Z"
            db.execute("INSERT INTO posts(platform,post_id,author,title,permalink,first_seen) "
                       "VALUES('reddit',?,'author','sample','',?)", (str(i), stamp))
            db.execute("INSERT INTO media(id,platform,post_id,source,idx,url,kind,status,path,size,downloaded_at,analyzed_at) "
                       "VALUES(?,'reddit',?,'reddit_saved',0,?,'image','done',?,?,?,?)",
                       (i, str(i), f"https://example.invalid/{i}", str(src), src.stat().st_size, stamp, stamp))
    db.close()


def get(conn, path, headers):
    conn.request("GET", path, headers=headers)
    r = conn.getresponse()
    data = r.read()
    if r.status != 200:
        raise RuntimeError((path, r.status, data[:150]))
    return data


def mean_request_ms(conn, path, headers, count=50):
    start = clock()
    for _ in range(count):
        get(conn, path, headers)
    return (clock() - start) * 1000 / count


@contextmanager
def service(exe, port):
    start = clock()
    with launch(exe, "--background") as proc:
        deadline = start + 10
        while clock() < deadline:
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                # Avoid the Windows timeout on a refused blocking connect.
                with socket.socket() as sock:
                    sock.settimeout(0.002)
                    sock.connect(("127.0.0.1", port))
                get(conn, "/healthz", {})
                break
            except OSError:
                conn.close()
        else:
            raise RuntimeError("Service failed to start")
        try:
            yield proc, conn, (clock() - start) * 1000
        finally:
            conn.close()


def measure(root, exe, port, headers, desk, hashes):
    row = {"bytes": exe.stat().st_size}
    with service(exe, port) as (proc, conn, row["service_ms"]):
        time.sleep(0.2)
        row["service_ws"], row["service_private"] = memory(proc)
        start = clock()
        with launch(exe) as ui:
            wait_window(ui, desk)
            row["window_ms"] = (clock() - start) * 1000
            time.sleep(1)
            row["ui_ws"], row["ui_private"] = memory(ui)
        api = "/api/v1/media/recent?limit=100"
        if len(json.loads(get(conn, api, headers))) != 100:
            raise RuntimeError("Unexpected media count")
        row["recent_ms"] = mean_request_ms(conn, api, headers)
        for i, fmt in enumerate(["jpg", "png"], 1):
            src = root / f"sample.{fmt}"
            path = f"/api/v1/media/{i}/preview/grid"
            cache = root / "cache" / "previews"
            before = len(list(cache.glob(f"*.{fmt}")))
            samples = []
            for _ in range(10):
                os.utime(src, ns=(time.time_ns(), time.time_ns()))
                start = clock()
                data = get(conn, path, headers)
                samples.append((clock() - start) * 1000)
                digest = hashlib.sha256(data).hexdigest()
                if digest != hashes.setdefault(fmt, digest) or data == src.read_bytes():
                    raise RuntimeError("Unexpected preview output")
            row[fmt + "_ms"] = statistics.median(samples)
            row[fmt + "_cached_ms"] = mean_request_ms(conn, path, headers)
            if len(list(cache.glob(f"*.{fmt}"))) != before + len(samples):
                raise RuntimeError("Unexpected preview cache growth")
        return row


def round_order(n):
    # Rotate a Williams design and reverse the second block. Each profile
    # occupies every position twice and follows every other profile twice.
    size = len(PROFILES)
    offsets = [0]
    for i in range(1, size):
        offsets.append((i + 1) // 2 if i % 2 else -(i // 2))
    order = [PROFILES[(n + offset) % size] for offset in offsets]
    return order if n < size else order[::-1]


def run(root, desk):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    exes = {p: TARGET / p / "likes-sync.exe" for p in PROFILES}
    for exe in exes.values():
        if not exe.is_file():
            raise FileNotFoundError(exe)
    headers = fixture(root, exes["release"], port)
    with service(exes["release"], port):
        seed(root)
    hashes = {}
    rows = []
    with (TARGET / "samples.csv").open("w", newline="") as out:
        for n in range(-1, ROUNDS):
            for p in round_order(n):
                row = measure(root, exes[p], port, headers, desk, hashes)
                print(n, p, *[round(v, 3) for v in row.values()], flush=True)
                if n < 0:
                    continue
                if not rows:
                    writer = csv.DictWriter(out, ["round", "profile", *row])
                    writer.writeheader()
                writer.writerow(dict(round=n, profile=p, **row))
                out.flush()
                rows.append(dict(profile=p, **row))
    for p in PROFILES:
        print(p, {k: round(statistics.median(r[k] for r in rows if r["profile"] == p), 3) for k in row})


if __name__ == "__main__":
    TARGET.mkdir(parents=True, exist_ok=True)
    desk = w.c_void_p(user.CreateDesktopW(desktop, None, None, 0, 0x1FF, None))
    if not desk:
        raise w.WinError()
    try:
        with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
            run(Path(tmp), desk)
    finally:
        user.CloseDesktop(desk)
