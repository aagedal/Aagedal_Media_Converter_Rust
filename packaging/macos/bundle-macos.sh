#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
APP_NAME="Aagedal Media Converter.app"
OUT_DIR="${ROOT_DIR}/dist/${APP_NAME}"

cargo build --release --workspace --manifest-path "${ROOT_DIR}/Cargo.toml"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}/Contents/MacOS" "${OUT_DIR}/Contents/Resources" "${OUT_DIR}/Contents/MacOS/bin"

cp "${ROOT_DIR}/packaging/macos/Info.plist" "${OUT_DIR}/Contents/Info.plist"
cp "${ROOT_DIR}/target/release/aagedal-media-converter" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter"
cp "${ROOT_DIR}/target/release/aagedal-media-converter-mcp" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter-mcp"
cp "${ROOT_DIR}/assets/icon.svg" "${OUT_DIR}/Contents/Resources/icon.svg"

echo "Built macOS bundle at: ${OUT_DIR}"
