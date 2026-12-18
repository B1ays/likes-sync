#!/usr/bin/env bash
# Builds the browser client (crates/web) into target/<profile>/web, like
# scripts/build-web.ps1 does on Windows. Used by the Docker image and Linux builds.
#
#   scripts/build-web.sh [release|debug]
#
# Needs the wasm32-unknown-unknown target. wasm-bindgen-cli of the version in
# Cargo.lock is installed into ./tools on first use.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
PROFILE="${1:-release}"
FLAGS=(); [ "$PROFILE" = release ] && FLAGS=(--release)
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

cargo build -p likes-web --target wasm32-unknown-unknown "${FLAGS[@]}"

# wasm-bindgen must match the library version exactly
VER="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)"
[ -n "$VER" ] || { echo "wasm-bindgen not found in Cargo.lock" >&2; exit 1; }
BINDGEN="$ROOT/tools/bin/wasm-bindgen"
HAVE="$([ -x "$BINDGEN" ] && "$BINDGEN" --version | sed 's/wasm-bindgen //' || true)"
if [ "$HAVE" != "$VER" ]; then
    cargo install wasm-bindgen-cli --version "$VER" --locked --force --root "$ROOT/tools"
fi

OUT="$TARGET_DIR/$PROFILE/web"
rm -rf "$OUT"; mkdir -p "$OUT"
"$BINDGEN" --target web --no-typescript --out-dir "$OUT/pkg" "$TARGET_DIR/wasm32-unknown-unknown/$PROFILE/likes_web.wasm"
cp -r crates/web/static/. "$OUT/"

# icons the components draw, from the gpui-kit-assets crate
MANIFEST="$(cargo metadata --format-version 1 --filter-platform wasm32-unknown-unknown \
    | tr ',' '\n' | sed -n 's/.*"manifest_path":"\([^"]*gpui-kit-assets[^"]*\)".*/\1/p' | head -n1)"
[ -n "$MANIFEST" ] || { echo "gpui-kit-assets not found" >&2; exit 1; }
mkdir -p "$OUT/assets"
cp -r "$(dirname "$MANIFEST")/assets/icons" "$OUT/assets/icons"
echo "web client: $OUT"
