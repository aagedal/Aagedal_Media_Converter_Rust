#!/usr/bin/env bash
# Build and assemble a self-contained Linux bundle containing:
#   - aagedal-media-converter & aagedal-media-converter-mcp
#   - bin/ffmpeg & bin/ffprobe (built via packaging/linux/media-build)
#   - bin/raw2bmx, bin/bmxtranswrap, bin/mxf2raw (BBC bmxtools)
#   - bin/rclone, bin/avmenc, bin/avmdec, bin/ssimulacra2_rs, bin/tesseract
#   - lib/libmpv.so.2 (self-contained libmpv)
#   - models/ggml-silero-v6.2.0.bin (Silero VAD)
#   - tessdata/eng.traineddata (Tesseract OCR)
#   - desktop entry, AppStream metainfo, and icon
#
# Note: yt-dlp and deno are auto-downloaded at runtime into the user-writable
# data directory (~/.local/share/AagedalMediaConverter/bin) so updates work
# seamlessly even inside read-only AppImage or Flatpak packages.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ARCH="$(uname -m)"
MEDIA_DIR="${ROOT_DIR}/packaging/linux/media-build/dist/${ARCH}"
SKIP_CARGO=0
CORE_ONLY=0

usage() {
    cat << 'EOF'
Usage: packaging/linux/bundle-linux.sh [OPTIONS]

Options:
  --media-dir <path>   Path containing bin/, lib/libmpv.so.2, models/, tessdata/
                       (default: packaging/linux/media-build/dist/<arch>)
  --skip-cargo         Skip running cargo build --release --workspace
  --core-only          Only require core media artifacts (ffmpeg, ffprobe, bmxtools, libmpv, Silero VAD)
  -h, --help           Show this help message
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --media-dir)
            if [ $# -lt 2 ]; then echo "ERROR: --media-dir requires a path argument" >&2; exit 1; fi
            MEDIA_DIR="$2"; shift
            ;;
        --skip-cargo) SKIP_CARGO=1 ;;
        --core-only) CORE_ONLY=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
    esac
    shift
done

OUT_DIR="${ROOT_DIR}/dist/aagedal-media-converter-linux-${ARCH}"

CORE_REQS=(
    "${MEDIA_DIR}/bin/ffmpeg"
    "${MEDIA_DIR}/bin/ffprobe"
    "${MEDIA_DIR}/bin/raw2bmx"
    "${MEDIA_DIR}/bin/bmxtranswrap"
    "${MEDIA_DIR}/bin/mxf2raw"
    "${MEDIA_DIR}/lib/libmpv.so.2"
    "${MEDIA_DIR}/models/ggml-silero-v6.2.0.bin"
)

EXTRA_REQS=(
    "${MEDIA_DIR}/bin/rclone"
    "${MEDIA_DIR}/bin/avmenc"
    "${MEDIA_DIR}/bin/avmdec"
    "${MEDIA_DIR}/bin/ssimulacra2_rs"
    "${MEDIA_DIR}/bin/tesseract"
    "${MEDIA_DIR}/tessdata/eng.traineddata"
)

for req in "${CORE_REQS[@]}"; do
    if [ ! -e "${req}" ]; then
        echo "ERROR: Required bundled media artifact missing: ${req}" >&2
        echo "Run packaging/linux/media-build/build.sh first." >&2
        exit 1
    fi
done

if [ "${CORE_ONLY}" -eq 0 ]; then
    for req in "${EXTRA_REQS[@]}"; do
        if [ ! -e "${req}" ]; then
            echo "ERROR: Required Swift-parity bundled artifact missing: ${req}" >&2
            echo "Run packaging/linux/media-build/build.sh (or pass --core-only)." >&2
            exit 1
        fi
    done
fi

if [ "${SKIP_CARGO}" -eq 0 ]; then
    cargo build --release --workspace --manifest-path "${ROOT_DIR}/Cargo.toml"
fi

rm -rf "${OUT_DIR}"
mkdir -p \
    "${OUT_DIR}/bin" \
    "${OUT_DIR}/lib" \
    "${OUT_DIR}/models" \
    "${OUT_DIR}/tessdata" \
    "${OUT_DIR}/licenses" \
    "${OUT_DIR}/share/applications" \
    "${OUT_DIR}/share/metainfo" \
    "${OUT_DIR}/share/icons/hicolor/scalable/apps"

install -m755 "${ROOT_DIR}/target/release/aagedal-media-converter" "${OUT_DIR}/aagedal-media-converter"
install -m755 "${ROOT_DIR}/target/release/aagedal-media-converter-mcp" "${OUT_DIR}/aagedal-media-converter-mcp"

for tool in ffmpeg ffprobe raw2bmx bmxtranswrap mxf2raw rclone avmenc avmdec ssimulacra2_rs tesseract mkvextract yt-dlp-rs; do
    if [ -x "${MEDIA_DIR}/bin/${tool}" ]; then
        install -m755 "${MEDIA_DIR}/bin/${tool}" "${OUT_DIR}/bin/${tool}"
    fi
done

install -m755 "${MEDIA_DIR}/lib/libmpv.so.2" "${OUT_DIR}/lib/libmpv.so.2"
ln -sf libmpv.so.2 "${OUT_DIR}/lib/libmpv.so"
install -m644 "${MEDIA_DIR}/models/ggml-silero-v6.2.0.bin" "${OUT_DIR}/models/ggml-silero-v6.2.0.bin"

if [ -d "${MEDIA_DIR}/tessdata" ]; then
    for td in "${MEDIA_DIR}/tessdata"/*.traineddata; do
        [ -f "${td}" ] || continue
        install -m644 "${td}" "${OUT_DIR}/tessdata/$(basename "${td}")"
    done
fi

if [ -f "${MEDIA_DIR}/README.md" ]; then
    install -m644 "${MEDIA_DIR}/README.md" "${OUT_DIR}/MEDIA_BUILD.md"
fi

install -m644 "${ROOT_DIR}/LICENSE" "${OUT_DIR}/LICENSE"
install -m644 "${ROOT_DIR}/THIRD_PARTY_LICENSES.md" "${OUT_DIR}/THIRD_PARTY_LICENSES.md"
for lic in "${ROOT_DIR}/LICENSES/"*.txt; do
    [ -f "${lic}" ] || continue
    install -m644 "${lic}" "${OUT_DIR}/licenses/$(basename "${lic}")"
done

install -m644 "${ROOT_DIR}/packaging/linux/aagedal-media-converter.desktop" \
    "${OUT_DIR}/share/applications/aagedal-media-converter.desktop"
install -m644 "${ROOT_DIR}/packaging/linux/com.aagedal.MediaConverter.metainfo.xml" \
    "${OUT_DIR}/share/metainfo/com.aagedal.MediaConverter.metainfo.xml"
install -m644 "${ROOT_DIR}/assets/icon.svg" \
    "${OUT_DIR}/share/icons/hicolor/scalable/apps/aagedal-media-converter.svg"

echo "Built self-contained Linux bundle at: ${OUT_DIR}"
ls -lh "${OUT_DIR}" "${OUT_DIR}/bin" "${OUT_DIR}/lib" "${OUT_DIR}/models" "${OUT_DIR}/tessdata"
