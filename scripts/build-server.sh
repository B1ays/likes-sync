#!/usr/bin/env bash
# Builds likes-server for Linux x86_64: dist/server/LikesSync-Server-<version>-linux-x64.tar.gz
# with the program, the browser client, the systemd unit and proxy examples.
#
#   scripts/build-server.sh [--no-web] [--out DIR]
#
# The browser client comes from WEB_DIR (default target/release/web; build it
# with scripts/build-web.sh or scripts/build-web.ps1).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
WEB=1; OUT="$ROOT/dist/server"
while [ $# -gt 0 ]; do
    case "$1" in
        --no-web) WEB=0 ;;
        --out) OUT="$2"; shift ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/linux}"
WEB_DIR="${WEB_DIR:-$ROOT/target/release/web}"
if [ "$WEB" = 1 ] && [ ! -f "$WEB_DIR/pkg/likes_web_bg.wasm" ]; then
    echo "browser client not found in $WEB_DIR: build it with scripts/build-web.sh, set WEB_DIR, or pass --no-web" >&2
    exit 1
fi

cargo build --release -p likes-server
NAME="LikesSync-Server-$VERSION-linux-x64"
STAGE="$OUT/$NAME"
rm -rf "$STAGE"; mkdir -p "$STAGE"
install -m 755 "$CARGO_TARGET_DIR/release/likes-server" "$STAGE/likes-server"
strip "$STAGE/likes-server" 2>/dev/null || true
[ "$WEB" = 1 ] && cp -r "$WEB_DIR" "$STAGE/web"
cp packaging/server/likes-server.service packaging/server/server.env.example packaging/server/nginx.conf packaging/server/Caddyfile "$STAGE/"
cp docs/SERVER.md docs/API.md "$STAGE/"
tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
echo "server: $OUT/$NAME.tar.gz"
