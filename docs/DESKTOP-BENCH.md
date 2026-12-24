# Comparing the Windows x64 profiles

**English** · [Русский](DESKTOP-BENCH.ru.md)

For an ordinary build use `cargo build --release -p likes-ui`. This profile is
Balanced + PNG. The command with `--profile desktop-png` still works and has the same
settings. The former `release` is now called `desktop-baseline`.

## Running the comparison again

From the root of the project, in PowerShell with Rust MSVC and Python 3.11+ installed, run

```powershell
foreach ($name in 'desktop-baseline', 'desktop-speed', 'desktop-balanced', 'release', 'desktop-small', 'desktop-min') {
    cargo build --locked --target-dir target/desktop-bench --profile $name -p likes-ui --bin likes-sync
    if ($LASTEXITCODE) { throw "Build failed: $name" }
}
python scripts/bench-desktop.py
```

The builds are in `target/desktop-bench/<profile>/likes-sync.exe`. The script writes the
measurements to `target/desktop-bench/samples.csv`, replacing the previous report. Run it
after compilation has finished and with no other heavy work going on.

| Profile | opt-level | LTO | codegen-units | panic |
|---|---|---|---:|---|
| desktop-baseline | 3 | thin | 4 | unwind |
| desktop-speed | 3 | fat | 1 | unwind |
| desktop-balanced | s / 3 | fat | 1 | unwind |
| release | s / 3 | fat | 1 | unwind |
| desktop-small | s | fat | 1 | unwind |
| desktop-min | z | fat | 1 | abort |

The profile `desktop-balanced` inherits `desktop-small` and sets `opt-level = 3` for `image`,
`png`, `zune-jpeg` and `likes-core`. The other libraries are built with the settings of
`desktop-small`.

The profile `release` keeps the settings of `desktop-balanced` and adds `opt-level = 3` for
compression, decompression and checksums: `fdeflate`, `flate2`, `zlib-rs`, both versions of
`miniz_oxide`, `crc32fast`, `adler2` and `simd-adler32`. This also affects other components that
use these libraries. The PNG format and the way PNGs are written do not change.

## Results

Windows x64, rustc 1.100.1. Times are in milliseconds, memory in MiB. The comparison holds
for this data and this computer.

The table has the results of earlier measurements under the current profile names. Savings
are relative to `desktop-baseline`.

| Metric | desktop-baseline | desktop-speed | desktop-balanced | release | desktop-small | desktop-min |
|---|---:|---:|---:|---:|---:|---:|
| EXE, bytes | 47,495,168 | 43,450,880 | 31,305,216 | 31,329,792 | 29,903,872 | 18,070,016 |
| Saved | — | 8.5% | 34.1% | 34.0% | 37.0% | 62.0% |
| Service ready | 43.23 | 37.15 | 45.94 | 39.03 | 36.57 | 38.26 |
| Window appears | 352.93 | 339.24 | 341.96 | 337.30 | 338.15 | 337.25 |
| Client working set | 82.33 | 80.34 | 79.11 | 78.98 | 78.90 | 77.49 |
| Client private memory | 83.59 | 83.72 | 83.84 | 83.67 | 83.81 | 83.62 |
| Service working set | 22.77 | 22.42 | 21.98 | 22.03 | 22.01 | 21.77 |
| Service private memory | 7.88 | 7.91 | 7.87 | 7.87 | 7.87 | 7.81 |
| List of 100 downloads | 4.07 | 4.04 | 4.43 | 4.43 | 4.43 | 4.50 |
| Making a JPEG | 24.39 | 23.73 | 19.09 | 19.18 | 21.36 | 40.82 |
| Making a PNG | 16.14 | 16.02 | 21.23 | 20.27 | 27.04 | 44.05 |
| JPEG from cache | 0.67 | 0.68 | 0.74 | 0.59 | 0.58 | 0.67 |
| PNG from cache | 0.78 | 0.93 | 1.05 | 0.60 | 0.99 | 1.03 |

Compared with `desktop-balanced`, the profile `release` added 24 KiB and cut the median time
of making a PNG by 4.5% (0.96 ms). On this picture it won 11 of 12 rounds. For JPEG each
profile won 6 rounds. Compared with `desktop-baseline`, the new EXE is 34.0% smaller, making
a JPEG takes 21.4% less time and making a PNG takes 25.6% more.

Service start and cache reads vary a lot, and their interquartile ranges overlap. These
figures show no clear winner.

## Method

The script starts the built EXEs on a separate invisible Windows desktop. A temporary folder
isolates the settings, IPC, SQLite, the cache and the test sign-in data. The service listens
on loopback only. The scheduler is off, and model downloads are blocked by a file in place
of the models folder. No photos of the user are needed.

One warm-up of each profile is left out. Twelve rounds follow. Within the rounds each
profile takes every position twice and follows every other profile twice. The service and
the window are started anew for every measurement. The final values are medians over the
rounds.

- `bytes`: the size of the EXE alone, without the PDB and the web client.
- `service_ms`: from starting the process with `--background` to an answer from `/healthz`.
- `window_ms`: from starting the client with the service already running to finding a visible
  “Likes Sync” window by PID and title. This is not the time to a complete drawing, nor FPS.
- `*_ws` and `*_private`: working set and private committed memory in MiB. The service is
  measured 200 ms after it is ready, the client a second after its window appears. Working
  sets may include shared pages.
- `recent_ms`: the average time of 50 requests in a row for the 100 latest downloads out of
  2,000 records through the local HTTP API.
- `jpg_ms` and `png_ms`: the median time of 10 requests for a grid thumbnail in each format,
  with the modification time changed before every request. Two 1920×1080 pictures are made
  from one drawing with a fixed seed. The script checks that the cache grows and that the
  SHA-256 of the thumbnails is the same between runs.
- `*_cached_ms`: the average time of 50 requests in a row for a finished thumbnail.

All HTTP measurements include sending the answer over loopback. They are taken with a warm
file cache. The results say nothing about starting after a reboot, neural network inference,
downloads from outside services or smooth scrolling.
