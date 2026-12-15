#!/usr/bin/env bash
# Assemble a self-contained Linux AppImage (FHS AppDir + AppRun) containing:
#   - usr/bin/aagedal-media-converter & aagedal-media-converter-mcp
#   - usr/bin/{ffmpeg,ffprobe,raw2bmx,bmxtranswrap,mxf2raw,rclone,avmenc,avmdec,ssimulacra2_rs,tesseract}
#   - usr/lib/libmpv.so.2
#   - usr/share/aagedal-media-converter/models/ggml-silero-v6.2.0.bin
#   - usr/share/aagedal-media-converter/tessdata/eng.traineddata
#
# yt-dlp and deno are auto-downloaded at runtime into ~/.local/share/AagedalMediaConverter/bin.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ARCH="$(uname -m)"
BUNDLE_DIR="${ROOT_DIR}/dist/aagedal-media-converter-linux-${ARCH}"
APPDIR="${ROOT_DIR}/dist/Aagedal_Media_Converter-${ARCH}.AppDir"
APPDIR_ONLY=0
SKIP_BUNDLE=0
CORE_ONLY=0

usage() {
    cat << 'EOF'
Usage: packaging/linux/build-appimage.sh [OPTIONS]

Options:
  --bundle-dir <path>  Prebuilt Linux bundle dir (default: dist/aagedal-media-converter-linux-<arch>)
  --skip-bundle        Skip running packaging/linux/bundle-linux.sh first
  --core-only          Pass --core-only to bundle-linux.sh
  --appdir-only        Assemble AppDir without invoking appimagetool
  -h, --help           Show this help message
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --bundle-dir)
            if [ $# -lt 2 ]; then echo "ERROR: --bundle-dir requires a path argument" >&2; exit 1; fi
            BUNDLE_DIR="$2"; SKIP_BUNDLE=1; shift
            ;;
        --skip-bundle) SKIP_BUNDLE=1 ;;
        --core-only) CORE_ONLY=1 ;;
        --appdir-only) APPDIR_ONLY=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
    esac
    shift
done

if [ "${SKIP_BUNDLE}" -eq 0 ]; then
    BUNDLE_ARGS=()
    if [ "${CORE_ONLY}" -eq 1 ]; then
        BUNDLE_ARGS+=(--core-only)
    fi
    bash "${ROOT_DIR}/packaging/linux/bundle-linux.sh" ${BUNDLE_ARGS[@]+"${BUNDLE_ARGS[@]}"}
fi

if [ ! -x "${BUNDLE_DIR}/aagedal-media-converter" ]; then
    echo "ERROR: Linux bundle not found at ${BUNDLE_DIR}" >&2
    exit 1
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "${ROOT_DIR}/Cargo.toml" | head -n 1)"
VERSION="${VERSION:-5.0.0}"

rm -rf "${APPDIR}"
mkdir -p \
    "${APPDIR}/usr/bin" \
    "${APPDIR}/usr/lib" \
    "${APPDIR}/usr/share/aagedal-media-converter/models" \
    "${APPDIR}/usr/share/aagedal-media-converter/tessdata" \
    "${APPDIR}/usr/share/licenses/aagedal-media-converter" \
    "${APPDIR}/usr/share/applications" \
    "${APPDIR}/usr/share/metainfo" \
    "${APPDIR}/usr/share/icons/hicolor/scalable/apps"

install -m755 "${BUNDLE_DIR}/aagedal-media-converter" "${APPDIR}/usr/bin/aagedal-media-converter"
install -m755 "${BUNDLE_DIR}/aagedal-media-converter-mcp" "${APPDIR}/usr/bin/aagedal-media-converter-mcp"

for bin_file in "${BUNDLE_DIR}/bin/"*; do
    [ -x "${bin_file}" ] || continue
    install -m755 "${bin_file}" "${APPDIR}/usr/bin/$(basename "${bin_file}")"
done

install -m755 "${BUNDLE_DIR}/lib/libmpv.so.2" "${APPDIR}/usr/lib/libmpv.so.2"
ln -sf libmpv.so.2 "${APPDIR}/usr/lib/libmpv.so"

if [ -d "${BUNDLE_DIR}/models" ]; then
    for model in "${BUNDLE_DIR}/models/"*; do
        [ -f "${model}" ] || continue
        install -m644 "${model}" "${APPDIR}/usr/share/aagedal-media-converter/models/$(basename "${model}")"
    done
fi

if [ -d "${BUNDLE_DIR}/tessdata" ]; then
    for td in "${BUNDLE_DIR}/tessdata/"*.traineddata; do
        [ -f "${td}" ] || continue
        install -m644 "${td}" "${APPDIR}/usr/share/aagedal-media-converter/tessdata/$(basename "${td}")"
    done
fi

install -m644 "${ROOT_DIR}/LICENSE" \
    "${APPDIR}/usr/share/licenses/aagedal-media-converter/LICENSE"
install -m644 "${ROOT_DIR}/THIRD_PARTY_LICENSES.md" \
    "${APPDIR}/usr/share/licenses/aagedal-media-converter/THIRD_PARTY_LICENSES.md"
for lic in "${ROOT_DIR}/LICENSES/"*.txt; do
    [ -f "${lic}" ] || continue
    install -m644 "${lic}" \
        "${APPDIR}/usr/share/licenses/aagedal-media-converter/$(basename "${lic}")"
done

install -m644 "${ROOT_DIR}/packaging/linux/aagedal-media-converter.desktop" \
    "${APPDIR}/usr/share/applications/aagedal-media-converter.desktop"
install -m644 "${ROOT_DIR}/packaging/linux/aagedal-media-converter.desktop" \
    "${APPDIR}/aagedal-media-converter.desktop"
install -m644 "${ROOT_DIR}/packaging/linux/com.aagedal.MediaConverter.metainfo.xml" \
    "${APPDIR}/usr/share/metainfo/com.aagedal.MediaConverter.metainfo.xml"
install -m644 "${ROOT_DIR}/assets/icon.svg" \
    "${APPDIR}/usr/share/icons/hicolor/scalable/apps/aagedal-media-converter.svg"
install -m644 "${ROOT_DIR}/assets/icon.svg" \
    "${APPDIR}/aagedal-media-converter.svg"
ln -sf aagedal-media-converter.svg "${APPDIR}/.DirIcon"

cat > "${APPDIR}/AppRun" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="${HERE}/usr/bin:${PATH}"
export LD_LIBRARY_PATH="${HERE}/usr/lib${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
if [ -d "${HERE}/usr/share/aagedal-media-converter/tessdata" ] && [ -z "${TESSDATA_PREFIX:-}" ]; then
    export TESSDATA_PREFIX="${HERE}/usr/share/aagedal-media-converter/tessdata"
fi
ARGV0_BASE="$(basename "${ARGV0:-$0}")"
if [ "${AMC_APPIMAGE_MCP:-0}" = "1" ] || [[ "${ARGV0_BASE}" == *-mcp ]]; then
    exec "${HERE}/usr/bin/aagedal-media-converter-mcp" "$@"
fi
if [ "${1:-}" = "--mcp" ]; then
    shift
    exec "${HERE}/usr/bin/aagedal-media-converter-mcp" "$@"
fi
exec "${HERE}/usr/bin/aagedal-media-converter" "$@"
EOF
chmod +x "${APPDIR}/AppRun"

echo "Assembled AppDir at: ${APPDIR}"

if [ "${APPDIR_ONLY}" -eq 1 ]; then
    exit 0
fi

APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || command -v appimagetool-${ARCH}.AppImage || true)}"
if [ -z "${APPIMAGETOOL}" ]; then
    echo "ERROR: appimagetool not found in PATH (pass --appdir-only to stop after assembling AppDir)." >&2
    echo "Install appimagetool and run:" >&2
    echo "  ARCH=${ARCH} appimagetool \"${APPDIR}\" \"${ROOT_DIR}/dist/Aagedal_Media_Converter-${VERSION}-${ARCH}.AppImage\"" >&2
    exit 1
fi

OUT_APPIMAGE="${ROOT_DIR}/dist/Aagedal_Media_Converter-${VERSION}-${ARCH}.AppImage"
ARCH="${ARCH}" "${APPIMAGETOOL}" "${APPDIR}" "${OUT_APPIMAGE}"
chmod +x "${OUT_APPIMAGE}"
echo "Built AppImage: ${OUT_APPIMAGE}"
ls -lh "${OUT_APPIMAGE}"
