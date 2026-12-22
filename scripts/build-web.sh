#!/usr/bin/env bash
# Builds the browser client (crates/web) into target/<profile>/web, like
# scripts/build-web.ps1 does on Windows. Used by the Docker image and Linux builds.
#
#   scripts/build-web.sh [release|debug]
#
# Needs Node.js 18+, npm and the wasm32-unknown-unknown target. wasm-bindgen-cli of the version in
# Cargo.lock is installed into ./tools on first use.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
PROFILE="${1:-release}"
FLAGS=()
BIND_FLAGS=()
CARGO_PROFILE="$PROFILE"
if [ "$PROFILE" = release ]; then
    CARGO_PROFILE=web-release
    FLAGS=(--profile "$CARGO_PROFILE")
    BIND_FLAGS=(--remove-name-section --remove-producers-section)
    if [ -z "${WASM_OPT:-}" ] && [ ! -f scripts/wasm/node_modules/binaryen/bin/wasm-opt ]; then
        (cd scripts/wasm && npm ci --ignore-scripts --no-audit --no-fund)
    fi
elif [ "$PROFILE" != debug ]; then
    echo "Expected release or debug" >&2; exit 1
fi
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

DEST="$TARGET_DIR/$PROFILE/web"
mkdir -p "$TARGET_DIR/$PROFILE"
OUT="$(mktemp -d "$TARGET_DIR/$PROFILE/web-build-XXXXXXXX")"
# a failed build leaves no partial copy behind (after the move it is gone)
trap 'rm -rf "$OUT"' EXIT
"$BINDGEN" --target web --no-typescript "${BIND_FLAGS[@]}" --out-dir "$OUT/pkg" "$TARGET_DIR/wasm32-unknown-unknown/$CARGO_PROFILE/likes_web.wasm"
cp -r crates/web/static/. "$OUT/"
node scripts/wasm/pack.mjs "$OUT" "$PROFILE"

# icons the components draw, from the gpui-kit-assets crate
MANIFEST="$(cargo metadata --format-version 1 --filter-platform wasm32-unknown-unknown \
    | tr ',' '\n' | sed -n 's/.*"manifest_path":"\([^"]*gpui-kit-assets[^"]*\)".*/\1/p' | head -n1)"
[ -n "$MANIFEST" ] || { echo "gpui-kit-assets not found" >&2; exit 1; }
mkdir -p "$OUT/assets"
cp -r "$(dirname "$MANIFEST")/assets/icons" "$OUT/assets/icons"
chmod 755 "$OUT"
rm -rf "$DEST"
mv "$OUT" "$DEST"
echo "web client: $DEST"
