<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/cover-en-dark.webp">
  <img src="docs/images/cover-en.webp" alt="Likes Sync: the pictures you liked, in one library on your computer">
</picture>

# Likes Sync

[![CI](../../actions/workflows/ci.yml/badge.svg)](../../actions/workflows/ci.yml)

**English** · [Русский](README.ru.md)

Likes Sync downloads the pictures from posts you liked or saved on Reddit, X, Tumblr,
Bluesky and Pixiv and sorts them into folders with tags: characters, fandoms, what is in the picture. It runs
on Windows and Linux: as a regular windowed program, in the background with a tray
icon, or on a headless server with a web interface.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/flow-en-dark.webp">
  <img src="docs/images/flow-en.webp" alt="You like a post, Likes Sync looks at the picture on your computer and puts it in a folder">
</picture>

## Features

- **Sources:** Reddit (Upvoted, Saved), X (Likes, Bookmarks), Tumblr (Likes),
  Bluesky (Likes, Bookmarks) and Pixiv (public and private bookmarks).
- **Sync** on a schedule and on demand. Posts already fetched are skipped, and
  identical files are stored once. The delay between downloads and the number of
  parallel downloads can be set.
- **Local sorting**, no cloud:
  - [WD Tagger v3](https://huggingface.co/SmilingWolf/wd-vit-tagger-v3) finds
    characters, fandoms and tags;
  - [CLIP](https://huggingface.co/Xenova/clip-vit-base-patch32) decides the kind of
    picture (art, comic, meme, photo, screenshot) and the folder it goes to.
  - [PP-OCRv6](https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_rec_onnx) reads the
    text on pictures (Latin, Japanese and Chinese scripts; Russian with PP-OCRv5).
  - The models run on [ONNX Runtime](https://github.com/microsoft/onnxruntime).
  - On Windows the analysis can use the video card (DirectML).
- **Tags in files (XMP):** they show up in Explorer's "Tags" field and in search.
- **Library:** search by several tags and by the text on pictures, filters by folder and service, arrow keys, and a
  built-in viewer with zoom. It follows the order of your likes, newest or oldest first.
- **Copies on one card:** the same picture from several posts, even resized or
  recompressed, is one card that lists every source.
- **Account sign-in**, either:
  - through the site (a browser window, a Reddit one-time link, or pasted cookies);
  - through the official API (OAuth, with your own app).
- **Web interface:** the whole program in a browser, with a phone layout. Password
  sign-in, tokens for scripts, an [HTTP API](docs/API.md) and an
  [OpenAPI spec](docs/openapi.yaml).
- **Themes:** system, light and dark.
- **Languages:** English and Russian. The texts are in [`locales`](locales/README.md).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/library-en-dark.webp">
  <img src="docs/images/library-en.webp" alt="The library: filters by service, character, fandom and tag, cards with pictures, and the details of the selected one">
</picture>

## Modes

One program, `likes-sync`. What it does depends on its arguments:

| Command | Mode |
|---|---|
| `likes-sync` | the window; it starts the background part itself |
| `likes-sync --background` | background work only, with a tray icon |
| `likes-sync server` | headless server: only the web interface and API, see [docs/SERVER.md](docs/SERVER.md) |
| `likes-sync server --help` | server commands: `password`, `token create/list/revoke`, `check`, `health` |

The background part does the syncing. You can close the window and the work goes on.

## Install

### Windows

1. Download `LikesSync-<version>-win-x64.zip` and unpack it anywhere.
2. Run `likes-sync.exe`. Nothing gets installed.

It needs Windows 10/11 x64, WebView2 (built into Windows 11) and the
[Visual C++ Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe), which is
usually installed already.

### Linux

It needs a distribution with glibc 2.39 or newer (Ubuntu 24.04+, Debian 13+). There
are three builds:

- `LikesSync-<version>-linux-x64.tar.gz`: unpack it and run `./likes-sync`. The same
  archive works on servers.
- `likes-sync_<version>_amd64.deb`: `sudo apt install ./likes-sync_*.deb`.
- `LikesSync-<version>-x86_64.AppImage`.

Required packages: `libdbus-1-3 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libfontconfig1 libvulkan1`. The sign-in
window for Reddit, X and Pixiv also needs `libwebkit2gtk-4.1-0 libgtk-3-0t64`. Without them
you can sign in by pasting cookies. The tray icon shows up in desktops with
StatusNotifierItem (KDE, GNOME with the AppIndicator extension, and others).

### Server

You can install it with systemd or Docker. [docs/SERVER.md](docs/SERVER.md) covers
both, with nginx and Caddy examples.

### First start

A new installation starts with three steps: a short introduction, signing in to a
service (you can skip it) and choosing the AI features. A headless server shows the
same steps in the browser and waits for them.

| AI features | What they do | Download |
|---|---|---|
| None | pictures are only downloaded; copies are still found | nothing |
| Basic | CLIP sorts pictures into folders: art, memes, photos, screenshots | about 170 MB |
| Full | also a folder for comics, characters, fandoms, tags and search by text on pictures | about 690 MB |

GPU acceleration on Windows adds about 520 MB: DirectML from nuget.org and the fp16
CLIP from Hugging Face. The rest comes from Hugging Face and GitHub (ONNX Runtime).

The overview shows the progress, and you can use the app meanwhile. The choice can be
changed under **Settings → AI features**; missing components are downloaded after
saving. **Settings → Components** retries a failed download.

The installer checks SHA-256 for the models, tag list and runtime packages.

## Usage

1. **Accounts** → choose a service → sign in. Reddit and X work through the
   site, or through the official API if you have your own app (client_id). See below for
   [Tumblr](#tumblr), [Bluesky](#bluesky) and [Pixiv](#pixiv).
2. **Overview** → **Sync now**. After that the
   schedule from the settings takes over (hourly by default).
3. **Library**: search by characters, fandoms, tags and the text on pictures. Double-click a
   file, or tap it on a phone, to open it.
4. **Settings** cover:
   - the schedule, download folder and sources;
   - folder names, the tag threshold and your own characters;
   - video card acceleration, theme, language, autostart and the web server;
   - what opens pictures: the built-in viewer or the system program (a new tab in a
     browser).

Files go to `<download folder>/<kind folder>/`; the default is `~/Pictures/LikesSync`.
The kind folders (Art, Comics, Memes, Photos, Screenshots, Other) can be renamed in the
settings.

### Library keys

| Key | In the library | In the viewer |
|---|---|---|
| Arrows | move the selection | ← → previous and next picture |
| Enter | open the selected file | |
| Ctrl+C | copy the selected picture | copy the open picture |
| Ctrl+Shift+C | copy the link to the post | copy the link to the post |
| `+` `-` `0` | | zoom in, zoom out, reset |
| Esc | | close |

The original is copied. On Windows it pastes both as a picture and as a file into a
folder; in a browser, only as a picture. The browser needs HTTPS or the address
`127.0.0.1` for that; links copy without them. The program's window on Linux copies only
links for now.

The sidebar collapses to icons: point at the app icon and click the button that
replaces it. Each window and browser remembers its own choice.

On a phone, swipe between pictures and pinch to zoom.

### Copies

When several posts have the same picture, the card shows the number of copies, and the
file details list them with their services, authors and sizes. **Show this
one** puts another copy on the card. **Show separately**
splits them into their own cards for good; exact copies stay with their original. Copies are only grouped: the program does
not delete files. Edited versions of a picture stay separate.

### Tumblr

[Register a Tumblr app](https://www.tumblr.com/oauth/apps) with the OAuth 2 redirect
URL `http://localhost:65010/callback`. In the desktop app, open **Accounts → Tumblr**,
enter the OAuth Consumer Key and Secret Key, click **Sign in** and approve access
in the browser. The app requests `basic offline_access` to read likes and refresh
access automatically. You can sync and filter the connected account from the web
interface. Desktop OAuth requires a final confirmation on the local callback page.
On a headless server, open **Accounts → Tumblr** in the web interface, enter
the Consumer Key and click **Get the link → Open Tumblr**. Approve access,
copy the entire callback URL (even if localhost fails to load), then paste it
and the Secret Key into the original tab and click **Connect Tumblr**.
Use HTTPS or a local connection. The link expires after ten minutes.

### Bluesky

Create an app password in Bluesky: Settings → Privacy and security →
[App passwords](https://bsky.app/settings/app-passwords). Open **Accounts → Bluesky**
and enter your handle and that password. It works the same in the window and in the web
interface, also on a headless server. The password is not stored, and you can revoke it
in Bluesky at any time. The program refuses your main account password.

### Pixiv

Pixiv has no official API for other programs, so the only way in is through the site.
In the desktop app, open **Accounts → Pixiv** and click **Sign in**. In the web interface,
also on a headless server, paste the `PHPSESSID` cookie from a browser where you are
signed in. If the sign-in window refuses to sign in with Google, use the cookie too.

Public and private bookmarks are separate feeds, each with its own switch. Illustrations
are downloaded with all their pages; manga and animations (ugoira) are skipped. R-18 works
need the program's 18+ switch and must also be allowed in your Pixiv account settings.

### Web server on a desktop

**Settings → Web server**: set a password and turn it on. By default it
is open only to this computer, at `http://127.0.0.1:8790`. With **Access from the
home network** on, other devices such as a phone or tablet can connect
too. That connection is plain HTTP with no encryption, so only turn it on in a network
you trust. A browser stays signed in for 30 days, also after the program restarts.
Changing the password signs out every device.

## Where data lives

| | Windows | Linux |
|---|---|---|
| Settings | `%APPDATA%\likes-sync` | `~/.config/likes-sync` |
| Database, models, logs | `%LOCALAPPDATA%\likes-sync` | `~/.local/share/likes-sync` |

Account tokens and cookies, and the hashes of the web password, web sessions and API
tokens are kept in `secrets.bin`, which only its owner can read. How it is encrypted:

- on Windows, with the current user's DPAPI;
- on Linux, with a key from the password store (GNOME Keyring, KWallet), or on a
  server with a key from the file `LIKES_SYNC_SECRET_KEY_FILE`. With neither, the
  file is not encrypted.

Secrets never go into the logs.

## Please note

- Site sign-in talks to the internal endpoints of Reddit, X and Pixiv the way a browser does.
  This may go against the services' terms and can break when they change. The
  official API is more stable, but X charges for it and Reddit hands out keys only
  after reviewing an application.
- Only download what you are allowed to keep. The pictures belong to their authors.

## Building from source

You need:

- Rust 1.100 or newer;
- on Windows, Visual Studio Build Tools (MSVC and the Windows SDK);
- for the web interface, `rustup target add wasm32-unknown-unknown` and Node.js 18+
  with npm (packing the client and, for release builds, wasm-opt). The scripts
  fetch the matching wasm-bindgen into `tools/` themselves.

```powershell
# Windows: a portable folder and zip in dist\
scripts\build-portable.cmd              # or -NoWeb, without the web interface
```

```bash
# Linux (or WSL2): tar.gz, .deb and AppImage in dist/linux
scripts/build-linux.sh                  # build packages: packaging/linux/BUILD.md
```

```bash
cargo run -p likes-ui                   # the window, debug build
cargo test --workspace --exclude likes-web
```

### Checks and releases

Format the code with `cargo fmt --all` before a commit; the rules are in
[rustfmt.toml](rustfmt.toml).

GitHub Actions check the formatting, run clippy and the tests on Windows and Linux and
build the web client for every push and pull request ([ci.yml](.github/workflows/ci.yml)); dependencies are checked
for known vulnerabilities weekly. To release, set the version in `Cargo.toml` and push the
tag `v<version>`: [release.yml](.github/workflows/release.yml) builds all the packages and
puts them into a draft release.

### Layout

| Crate | What it does |
|---|---|
| `crates/ui` | the `likes-sync` program: window (GPUI), background mode with tray icon, server mode |
| `crates/daemon` | the engine: scheduling, downloads, sorting, IPC and the web server (axum) |
| `crates/gui` | interface pages shared by the window and the browser |
| `crates/web` | the web interface: the same pages built for WebAssembly |
| `crates/core` | data model, settings, SQLite database, secrets, previews, XMP |
| `crates/providers` | Reddit and X (site and API), Tumblr and Bluesky (API), Pixiv (site) |
| `crates/classifier` | WD Tagger, CLIP and PP-OCR on ONNX Runtime |
| `crates/ipc` | protocol between the window and the background part (named pipe / Unix socket) |
| `crates/login` | the sign-in window (WebView2 / WebKitGTK); on Linux the separate `likes-login` |

## Documentation

- [docs/SERVER.md](docs/SERVER.md): server mode, systemd, Docker, proxies, cookie sign-in.
- [docs/API.md](docs/API.md): the HTTP API.
- [docs/openapi.yaml](docs/openapi.yaml): the OpenAPI 3.1 spec.
- [docs/WEB-BUILD.md](docs/WEB-BUILD.md): building the web client.
- [docs/DESKTOP-BENCH.md](docs/DESKTOP-BENCH.md): size and speed of the desktop build profiles.
- [CONTRIBUTING.md](CONTRIBUTING.md): reporting problems and sending changes.
- [SECURITY.md](SECURITY.md): how to report a vulnerability.

## License

Likes Sync is released under the [MIT license](LICENSE). The bundled fonts, icons and
libraries keep their own licenses. The service logos are trademarks of their owners.
The models are downloaded separately under the terms of their authors.


**Cancel sync** stops new requests and lets any active file write finish safely. Saved files remain, unfinished items stay queued, and the automatic schedule stays paused for this daemon session until you manually start a sync again. Cancellation is recorded separately from failures.

### Google Photos

Open **Accounts → Google Photos** and use the website sign-in, or paste the complete Cookie request header from the signed-in photos.google.com document into the first masked field. If downloads require media-host authorization, use the optional Image Cookie field for the request to `photos.fife.usercontent.google.com`; the two headers stay scoped separately. Google may reject embedded login; use the manual form in that case. These cookies grant access to your Google account: never share them or send them over unencrypted connections. On Windows the existing credential vault uses DPAPI. When using the web client connected to a desktop host, the website sign-in opens a window on that host; a headless server supports manual cookies.

This unofficial, read-only provider scans your main and archived library without the first-sync likes limit, reuses temporary CDN addresses from the scan, with a guarded original-download fallback and sends files through the same local classification and duplicate detection pipeline. It cannot change or delete cloud photos. The current program skips video and does not support every camera format. Google may change its website, invalidating the integration. A separate account session may require reauthorization.

Google Photos has separate programmatic HTTP request budgets: two account/metadata requests per second (including timeline pages and item-info lookups) and eight validated image/CDN requests per second. Each redirect uses its destination’s budget; both budgets share an overload cooldown. Up to eight file transfers may be in flight, further limited by the global concurrency setting. A transfer slot is released when the image bytes are available, before local classification and storage; the global concurrency setting still bounds the combined network and processing queue. On HTTP 429 or server overload (5xx), pending downloads pause; Retry-After (seconds or HTTP-date) and exponential backoff are respected, and the pause survives restart. An authenticated HTTP 403 without Retry-After defers that item without a fixed 15-minute pause or alternate-route retry; repeated failures still open the circuit. The full timeline is still checked for older-dated new media. Existing Google Photos records with matching media are skipped instead of rewritten, and new records are committed in page-sized batches; pending downloads still receive their current addresses.

**Reconnect automatically** (enabled by default in the Google Photos settings) reopens the application's own saved sign-in window once after an authentication rejection and resumes pending downloads in the same full sync. It cannot change accounts or bypass Google confirmation. If the attempt is cancelled or unsuccessful, pending files stay queued. No retries for rate limits, no automatic reconnect in the five-file test or headless server.

Use **Test download (5)** on the desktop or web Google Photos account page to fetch the first library page and try at most five pending images through the normal download, sorting and file-saving pipeline. Duplicate and unsupported files are skipped, so fewer than five files may be saved. Actual saved, failed and deferred counts appear in the sync log. Full-size responses are checked against known dimensions; a Google-transformed file is not guaranteed to be byte-for-byte identical to the uploaded original. For a test with no scheduled sync, start a fresh desktop process with `LIKES_SYNC_MANUAL_SYNC_ONLY=1` in its environment (the background process inherits it; existing settings are unchanged).

Protocol reference: [google_photos_web_client](https://github.com/xob0t/google_photos_web_client) (MIT).


The optional Ember, Ember Dark and Ember Light palettes adapt the design tokens and rounded shapes of [B1ays/luci-theme-ember](https://github.com/B1ays/luci-theme-ember) (Apache-2.0). Standard themes retain their palettes. On Windows 11 the native title bar and border follow the selected palette; older Windows versions retain the native frame with dark-mode support where available. High-contrast Windows colors are always respected.

**Cancel sorting** is available during analysis and re-sorting in Overview, Storage and the classifier settings (desktop and web). The current file finishes safely; the remaining files are left untouched. Start a new pass when ready.
