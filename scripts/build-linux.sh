#!/usr/bin/env bash
# Builds Likes Sync for Linux x86_64: a .tar.gz, a .deb and an AppImage in dist/linux.
#
#   scripts/build-linux.sh [--no-web] [--no-deb] [--no-appimage] [--licenses]
#                          [--components] [--out DIR]
#
#   --no-web       without the browser client
#   --no-deb       skip the .deb package
#   --no-appimage  skip the AppImage
#   --licenses     add the licenses of the Rust libraries (needs cargo-about); for releases
#   --components   put the models and ONNX Runtime into the packages too, so that the program
#                  downloads nothing. Read the licenses of the models before giving such
#                  packages to others
#   --out DIR      where to put the result (default dist/linux)
#
# Needs: Rust 1.100+, the -dev packages listed in packaging/linux/BUILD.md
# and, for the AppImage, appimagetool (downloaded from its GitHub releases into
# tools/ on first use). The browser client is built first by
# scripts/build-web.sh, or build-web.ps1 on Windows (target/release/web), or taken from WEB_DIR.
# CARGO_TARGET_DIR defaults to target/linux so a Windows build in the same
# folder is not disturbed; under WSL point it at the Linux disk for speed, and
# pass --out on the Linux disk too: dpkg-deb rejects the 777 modes of /mnt/c.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
WEB=1; DEB=1; APPIMAGE=1; LICENSES=0; COMPONENTS=0; OUT="$ROOT/dist/linux"
while [ $# -gt 0 ]; do
    case "$1" in
        --no-web) WEB=0 ;;
        --no-deb) DEB=0 ;;
        --no-appimage) APPIMAGE=0 ;;
        --licenses) LICENSES=1 ;;
        --components) COMPONENTS=1 ;;
        --out) OUT="$2"; shift ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)"
[ -n "$VERSION" ] || { echo "workspace version not found in Cargo.toml" >&2; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/linux}"
WEB_DIR="${WEB_DIR:-$ROOT/target/release/web}"
if [ "$WEB" = 1 ] && ! compgen -G "$WEB_DIR/pkg/likes_web_bg*.wasm" >/dev/null; then
    echo "browser client not found in $WEB_DIR: build it with scripts/build-web.ps1, set WEB_DIR, or pass --no-web" >&2
    exit 1
fi

echo "== building Likes Sync $VERSION for Linux"
# likes-sync: every mode; likes-login: the sign-in window, kept apart so the
# program itself needs no GTK or WebKit and also runs on servers
cargo build --release -p likes-ui -p likes-login
BIN="$CARGO_TARGET_DIR/release"

FULL=""; [ "$COMPONENTS" = 1 ] && FULL="-full"
NAME="LikesSync-$VERSION-linux-x64$FULL"
STAGE="$OUT/$NAME"
rm -rf "$STAGE"; mkdir -p "$STAGE/licenses"
for b in likes-sync likes-login; do
    install -m 755 "$BIN/$b" "$STAGE/$b"
    strip "$STAGE/$b" 2>/dev/null || true
done
[ "$WEB" = 1 ] && cp -r "$WEB_DIR" "$STAGE/web"
install -m 644 packaging/linux/likes-sync.png packaging/linux/likes-sync.desktop "$STAGE/"
# what the program looks for next to itself
mkdir -p "$STAGE/components"
cp packaging/components/*.bin "$STAGE/components/"
if [ "$COMPONENTS" = 1 ]; then
    # kept between builds
    cargo run --release -p likes-classifier --example fetch_components -- "$CARGO_TARGET_DIR/components"
    cp -r "$CARGO_TARGET_DIR/components/." "$STAGE/components/"
fi
# server mode: systemd unit, proxy examples, docs
mkdir -p "$STAGE/server"
cp packaging/server/likes-sync.service packaging/server/server.env.example packaging/server/nginx.conf packaging/server/Caddyfile docs/SERVER.md docs/SERVER.ru.md docs/API.md docs/API.ru.md "$STAGE/server/"
cp LICENSE "$STAGE/licenses/Likes-Sync.txt"
cp crates/web/fonts/Inter-LICENSE.txt "$STAGE/licenses/Inter-OFL.txt"
cp crates/web/fonts/DejaVu-LICENSE.txt "$STAGE/licenses/DejaVu.txt"
LUCIDE="$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -path '*gpui-kit-assets-*/LICENSE-LUCIDE' 2>/dev/null | head -n1)"
[ -n "$LUCIDE" ] && cp "$LUCIDE" "$STAGE/licenses/Lucide-icons.txt"
if [ "$LICENSES" = 1 ]; then
    cargo about generate --workspace --fail --locked -c packaging/licenses/about.toml -o "$STAGE/licenses/Rust-libraries.txt" packaging/licenses/about.hbs
fi
for f in README.txt README.ru.txt; do
    if [ "$WEB" = 1 ]; then
        sed -e "s/{VERSION}/$VERSION/g" -e '/^<web>$/d' -e '/^<\/web>$/d' "packaging/linux/$f" > "$STAGE/$f"
    else
        sed -e "s/{VERSION}/$VERSION/g" -e '/^<web>$/,/^<\/web>$/d' "packaging/linux/$f" > "$STAGE/$f"
    fi
done

tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
echo "tar.gz:   $OUT/$NAME.tar.gz"

# files of one installed copy under $1/<prefix>
install_tree() {
    local lib="$1/$2"
    mkdir -p "$lib"
    cp -r "$STAGE/likes-sync" "$STAGE/likes-login" "$STAGE/licenses" "$STAGE/server" "$STAGE/components" "$lib/"
    [ "$WEB" = 1 ] && cp -r "$STAGE/web" "$lib/"
    return 0
}

if [ "$DEB" = 1 ]; then
    PKG="$OUT/deb"; rm -rf "$PKG"
    install_tree "$PKG" opt/likes-sync
    mkdir -p "$PKG/usr/bin" "$PKG/usr/share/applications" "$PKG/usr/share/icons/hicolor/256x256/apps" "$PKG/usr/share/doc/likes-sync" "$PKG/DEBIAN"
    ln -s /opt/likes-sync/likes-sync "$PKG/usr/bin/likes-sync"
    install -m 644 packaging/linux/likes-sync.desktop "$PKG/usr/share/applications/"
    install -m 644 packaging/linux/likes-sync.png "$PKG/usr/share/icons/hicolor/256x256/apps/"
    install -m 644 "$STAGE/README.txt" "$STAGE/README.ru.txt" "$PKG/usr/share/doc/likes-sync/"
    SIZE="$(du -sk --exclude=DEBIAN "$PKG" | cut -f1)"
    cat > "$PKG/DEBIAN/control" <<EOF
Package: likes-sync
Version: $VERSION
Architecture: amd64
Maintainer: Likes Sync <likes-sync@localhost>
Installed-Size: $SIZE
Depends: libc6 (>= 2.39), libdbus-1-3, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libfontconfig1, libvulkan1
Recommends: libwebkit2gtk-4.1-0, libgtk-3-0t64 | libgtk-3-0, gnome-keyring | kwalletmanager
Section: graphics
Priority: optional
Description: Downloads the pictures you like and sorts them into folders
 A window, a background service with a tray icon, or a server without a
 screen (likes-sync server): syncs liked and saved posts, downloads their
 pictures and sorts them by characters, fandoms and tags recognised by local
 models. The sign-in window needs WebKitGTK; servers sign in with cookies.
EOF
    dpkg-deb --root-owner-group --build "$PKG" "$OUT/likes-sync${FULL}_${VERSION}_amd64.deb" >/dev/null
    rm -rf "$PKG"
    echo "deb:      $OUT/likes-sync${FULL}_${VERSION}_amd64.deb"
fi

if [ "$APPIMAGE" = 1 ]; then
    TOOL="$ROOT/tools/appimagetool-x86_64.AppImage"
    if [ ! -x "$TOOL" ]; then
        mkdir -p "$ROOT/tools"
        curl -fsSL -o "$TOOL.part" https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
        echo "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  $TOOL.part" | sha256sum -c --quiet
        mv "$TOOL.part" "$TOOL"
        chmod +x "$TOOL"
    fi
    APPDIR="$OUT/AppDir"; rm -rf "$APPDIR"
    install_tree "$APPDIR" usr/lib/likes-sync
    install -m 755 packaging/linux/AppRun "$APPDIR/AppRun"
    install -m 644 packaging/linux/likes-sync.desktop packaging/linux/likes-sync.png "$APPDIR/"
    mkdir -p "$APPDIR/usr/share/icons/hicolor/256x256/apps"
    cp packaging/linux/likes-sync.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/"
    ln -s likes-sync.png "$APPDIR/.DirIcon"
    # without FUSE (containers, WSL) the tool unpacks itself instead of mounting
    APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "$OUT/LikesSync-$VERSION-x86_64$FULL.AppImage" >/dev/null
    rm -rf "$APPDIR"
    echo "AppImage: $OUT/LikesSync-$VERSION-x86_64$FULL.AppImage"
fi
