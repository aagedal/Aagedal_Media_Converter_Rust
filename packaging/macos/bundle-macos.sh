#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
APP_NAME="Aagedal Media Converter.app"
OUT_DIR="${ROOT_DIR}/dist/${APP_NAME}"

cargo build --release --workspace --manifest-path "${ROOT_DIR}/Cargo.toml"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}/Contents/MacOS" "${OUT_DIR}/Contents/Resources" "${OUT_DIR}/Contents/Resources/models" "${OUT_DIR}/Contents/MacOS/bin" "${OUT_DIR}/Contents/Frameworks"

cp "${ROOT_DIR}/packaging/macos/Info.plist" "${OUT_DIR}/Contents/Info.plist"
cp "${ROOT_DIR}/target/release/aagedal-media-converter" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter"
cp "${ROOT_DIR}/target/release/aagedal-media-converter-mcp" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter-mcp"
cp "${ROOT_DIR}/assets/icon.svg" "${OUT_DIR}/Contents/Resources/icon.svg"

# Bundle self-contained libmpv.2.dylib (built via packaging/macos/build-libmpv-from-mpvkit.sh)
LIBMPV_SRC="${AMC_LIBMPV_PATH:-${ROOT_DIR}/packaging/macos/dist/lib/libmpv.2.dylib}"
if [ -f "${LIBMPV_SRC}" ]; then
  cp "${LIBMPV_SRC}" "${OUT_DIR}/Contents/Frameworks/libmpv.2.dylib"
  ln -sf libmpv.2.dylib "${OUT_DIR}/Contents/Frameworks/libmpv.dylib"
  echo "Bundled libmpv.2.dylib into Contents/Frameworks/"
else
  echo "Note: libmpv.2.dylib not found at ${LIBMPV_SRC}. Run packaging/macos/build-libmpv-from-mpvkit.sh to bundle MPV preview support."
fi

if [ -n "${AMC_SILERO_VAD_PATH:-}" ] && [ -f "${AMC_SILERO_VAD_PATH}" ]; then
  cp "${AMC_SILERO_VAD_PATH}" "${OUT_DIR}/Contents/Resources/models/ggml-silero-v6.2.0.bin"
fi

# Bundle any available media tools (ffmpeg, ffprobe, raw2bmx, bmxtranswrap, mxf2raw)
for tool in ffmpeg ffprobe raw2bmx bmxtranswrap mxf2raw; do
  if [ -n "${AMC_BUNDLE_BIN_DIR:-}" ] && [ -x "${AMC_BUNDLE_BIN_DIR}/${tool}" ]; then
    cp "${AMC_BUNDLE_BIN_DIR}/${tool}" "${OUT_DIR}/Contents/MacOS/bin/${tool}"
  elif command -v "${tool}" >/dev/null 2>&1; then
    cp "$(command -v "${tool}")" "${OUT_DIR}/Contents/MacOS/bin/${tool}"
  fi
done

echo "Built macOS bundle at: ${OUT_DIR}"
