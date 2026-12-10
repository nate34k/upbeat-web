#!/usr/bin/env bash
# Build the Leptos front-end into ./dist (embedded into the server binary at compile time).
set -euo pipefail
cd "$(dirname "$0")/.."
PROFILE="${1:-release}"
FLAG=""; STRIP=""
[ "$PROFILE" = "release" ] && FLAG="--release" && STRIP="--remove-name-section --remove-producers-section"
cargo build -p web --target wasm32-unknown-unknown $FLAG
mkdir -p dist
find dist -mindepth 1 ! -name .gitignore -delete
wasm-bindgen --target web --no-typescript $STRIP --out-dir dist --out-name web \
  "target/wasm32-unknown-unknown/$PROFILE/web.wasm"
if command -v wasm-opt >/dev/null 2>&1 && [ "$PROFILE" = "release" ]; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int -o dist/web_bg.wasm dist/web_bg.wasm || true
fi
cp crates/web/static/* dist/
echo "front-end built into dist/ ($(du -sh dist | cut -f1))"
