#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT_DIR"

echo "[1/3] Bundling minimal frontend..."
bash scripts/build-frontend.sh

echo "[2/3] Running test suite..."
cargo test --locked

echo "[3/3] Installing mobi binary globally to Cargo bin..."
cargo install --path . --locked

BIN_PATH="${CARGO_HOME:-$HOME/.cargo}/bin/mobi"
echo "Installed: $BIN_PATH"
if command -v mobi >/dev/null 2>&1; then
  echo "mobi is available globally at: $(command -v mobi)"
else
  echo "Note: ensure ${CARGO_HOME:-$HOME/.cargo}/bin is in your PATH."
fi
