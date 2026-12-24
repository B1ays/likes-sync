# Building for Linux

Tested on Ubuntu 24.04 (also under WSL2). Packages for building:

```
sudo apt-get install -y pkg-config cmake clang libgtk-3-dev libwebkit2gtk-4.1-dev \
  libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
  libdbus-1-dev libfontconfig-dev libfreetype-dev libwayland-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libvulkan1 mesa-vulkan-drivers \
  desktop-file-utils file libfuse2t64
```

GTK and WebKit are only for `likes-login`, the sign-in window; `likes-sync` itself
does not link them.

Then `scripts/build-linux.sh` (see its header for options). The browser client
(`web/`) is a WebAssembly build made first by `scripts/build-web.sh release`, or on
Windows by `scripts/build-web.ps1`; pass `--no-web` to leave it out.

Under WSL2 build on the Linux disk, not under /mnt/c:

```
CARGO_TARGET_DIR=~/likes-sync-target scripts/build-linux.sh
```
