#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

mkdir -p frontend/dist/styles
cp frontend/index.html frontend/dist/index.html
cp frontend/styles/main.css frontend/dist/styles/main.css
bun build frontend/src/main.ts --outfile frontend/dist/app.js --minify
