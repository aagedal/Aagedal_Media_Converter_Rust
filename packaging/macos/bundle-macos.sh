#!/usr/bin/env bash
# Assemble a self-contained macOS .app bundle matching the SwiftUI version's bundled toolset:
#   - Contents/MacOS/aagedal-media-converter & aagedal-media-converter-mcp
#   - Contents/MacOS/bin/{ffmpeg,ffprobe,raw2bmx,bmxtranswrap,mxf2raw,rclone,avmenc,avmdec,ssimulacra2_rs,tesseract}
#   - Contents/Frameworks/libmpv.2.dylib (built via packaging/macos/build-libmpv-from-mpvkit.sh)
#   - Contents/Resources/models/ggml-silero-v6.2.0.bin
#   - Contents/Resources/tessdata/eng.traineddata
#
# yt-dlp and deno are auto-downloaded at runtime into
# ~/Library/Application Support/com.aagedal.AagedalMediaConverter/bin.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
APP_NAME="Aagedal Media Converter.app"
OUT_DIR="${ROOT_DIR}/dist/${APP_NAME}"
MEDIA_DIR="${AMC_BUNDLE_MEDIA_DIR:-${ROOT_DIR}/packaging/macos/dist}"
BIN_SRC_DIR="${AMC_BUNDLE_BIN_DIR:-${MEDIA_DIR}/bin}"
SKIP_CARGO=0
ALLOW_SYSTEM_BINARIES=0
CORE_ONLY=0

usage() {
    cat << 'EOF'
Usage: packaging/macos/bundle-macos.sh [OPTIONS]

Options:
  --media-dir <path>       Directory containing bin/, lib/libmpv.2.dylib, models/, tessdata/
                           (default: packaging/macos/dist)
  --skip-cargo             Skip running cargo build --release --workspace
  --core-only              Only require core artifacts (ffmpeg, ffprobe, bmxtools, libmpv, Silero VAD)
  --allow-system-binaries  Allow copying binaries from PATH even if they link Homebrew dylibs (dev only)
  -h, --help               Show this help message
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --media-dir)
            if [ $# -lt 2 ]; then echo "ERROR: --media-dir requires a path argument" >&2; exit 1; fi
            MEDIA_DIR="$2"; BIN_SRC_DIR="${MEDIA_DIR}/bin"; shift
            ;;
        --skip-cargo) SKIP_CARGO=1 ;;
        --core-only) CORE_ONLY=1 ;;
        --allow-system-binaries) ALLOW_SYSTEM_BINARIES=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
    esac
    shift
done

verify_macos_macho_portable() {
    local bin="$1"
    if ! command -v otool >/dev/null 2>&1; then
        return 0
    fi
    local bad_deps
    bad_deps="$(otool -L "${bin}" | tail -n +2 | awk '{print $1}' \
        | grep -Ev '^(/usr/lib/|/System/Library/|@rpath/|@loader_path/|@executable_path/)' || true)"
    if [ -n "${bad_deps}" ]; then
        echo "ERROR: ${bin} links non-system dynamic libraries (not portable across Macs):" >&2
        echo "${bad_deps}" >&2
        if [ "${ALLOW_SYSTEM_BINARIES}" -eq 0 ]; then
            echo "Build/fetch portable binaries via packaging/macos/fetch-media-tools.sh or pass --allow-system-binaries for local dev." >&2
            return 1
        fi
    fi
}

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"

if [ "${SKIP_CARGO}" -eq 0 ]; then
    cargo build --release --workspace --manifest-path "${ROOT_DIR}/Cargo.toml"
fi

rm -rf "${OUT_DIR}"
mkdir -p \
    "${OUT_DIR}/Contents/MacOS/bin" \
    "${OUT_DIR}/Contents/Resources/models" \
    "${OUT_DIR}/Contents/Resources/tessdata" \
    "${OUT_DIR}/Contents/Resources/licenses" \
    "${OUT_DIR}/Contents/Frameworks"

cp "${ROOT_DIR}/packaging/macos/Info.plist" "${OUT_DIR}/Contents/Info.plist"
cp "${ROOT_DIR}/target/release/aagedal-media-converter" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter"
cp "${ROOT_DIR}/target/release/aagedal-media-converter-mcp" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter-mcp"
verify_macos_macho_portable "${OUT_DIR}/Contents/MacOS/aagedal-media-converter"
verify_macos_macho_portable "${OUT_DIR}/Contents/MacOS/aagedal-media-converter-mcp"
cp "${ROOT_DIR}/assets/AppIcon.icns" "${OUT_DIR}/Contents/Resources/AppIcon.icns"
cp "${ROOT_DIR}/assets/icon.png" "${OUT_DIR}/Contents/Resources/icon.png"
cp "${ROOT_DIR}/assets/icon.svg" "${OUT_DIR}/Contents/Resources/icon.svg"
cp "${ROOT_DIR}/LICENSE" "${OUT_DIR}/Contents/Resources/licenses/LICENSE"
cp "${ROOT_DIR}/THIRD_PARTY_LICENSES.md" "${OUT_DIR}/Contents/Resources/licenses/THIRD_PARTY_LICENSES.md"
for lic in "${ROOT_DIR}/LICENSES/"*.txt; do
    [ -f "${lic}" ] || continue
    cp "${lic}" "${OUT_DIR}/Contents/Resources/licenses/$(basename "${lic}")"
done

# 1. Bundle self-contained libmpv.2.dylib
LIBMPV_SRC="${AMC_LIBMPV_PATH:-${MEDIA_DIR}/lib/libmpv.2.dylib}"
if [ -f "${LIBMPV_SRC}" ]; then
    cp "${LIBMPV_SRC}" "${OUT_DIR}/Contents/Frameworks/libmpv.2.dylib"
    ln -sf libmpv.2.dylib "${OUT_DIR}/Contents/Frameworks/libmpv.dylib"
    verify_macos_macho_portable "${OUT_DIR}/Contents/Frameworks/libmpv.2.dylib"
    echo "Bundled libmpv.2.dylib into Contents/Frameworks/"
else
    echo "ERROR: libmpv.2.dylib not found at ${LIBMPV_SRC}." >&2
    echo "Run packaging/macos/build-libmpv-from-mpvkit.sh first." >&2
    exit 1
fi

# 2. Bundle Silero VAD GGML model
SILERO_SRC="${AMC_SILERO_VAD_PATH:-${MEDIA_DIR}/models/ggml-silero-v6.2.0.bin}"
if [ -f "${SILERO_SRC}" ]; then
    cp "${SILERO_SRC}" "${OUT_DIR}/Contents/Resources/models/ggml-silero-v6.2.0.bin"
    echo "Bundled Silero VAD model into Contents/Resources/models/"
else
    echo "ERROR: Silero VAD model missing at ${SILERO_SRC}." >&2
    echo "Run packaging/macos/fetch-media-tools.sh first." >&2
    exit 1
fi

# 3. Bundle media & helper binaries
CORE_TOOLS=(ffmpeg ffprobe raw2bmx bmxtranswrap mxf2raw)
EXTRA_TOOLS=(rclone avmenc avmdec ssimulacra2_rs)
OPTIONAL_TOOLS=(tesseract mkvextract yt-dlp-rs)

bundle_tool() {
    local tool="$1"
    local required="$2"
    local src=""
    if [ -x "${BIN_SRC_DIR}/${tool}" ]; then
        src="${BIN_SRC_DIR}/${tool}"
    elif [ "${ALLOW_SYSTEM_BINARIES}" -eq 1 ] && command -v "${tool}" >/dev/null 2>&1; then
        src="$(command -v "${tool}")"
    fi

    if [ -z "${src}" ]; then
        if [ "${required}" -eq 1 ]; then
            echo "ERROR: Required bundled macOS tool missing: ${tool} (expected in ${BIN_SRC_DIR})" >&2
            echo "Run packaging/macos/fetch-media-tools.sh or pass --allow-system-binaries for local dev." >&2
            exit 1
        fi
        return 0
    fi

    cp "${src}" "${OUT_DIR}/Contents/MacOS/bin/${tool}"
    chmod +x "${OUT_DIR}/Contents/MacOS/bin/${tool}"
    verify_macos_macho_portable "${OUT_DIR}/Contents/MacOS/bin/${tool}"
    echo "Bundled ${tool}"
}

for tool in "${CORE_TOOLS[@]}"; do
    bundle_tool "${tool}" 1
done

EXTRA_REQUIRED=1
if [ "${CORE_ONLY}" -eq 1 ]; then
    EXTRA_REQUIRED=0
fi
for tool in "${EXTRA_TOOLS[@]}"; do
    bundle_tool "${tool}" "${EXTRA_REQUIRED}"
done
for tool in "${OPTIONAL_TOOLS[@]}"; do
    bundle_tool "${tool}" 0
done

# 4. Bundle Tesseract traineddata (when present or when tesseract was bundled)
if [ -d "${MEDIA_DIR}/tessdata" ]; then
    for td in "${MEDIA_DIR}/tessdata"/*.traineddata; do
        [ -f "${td}" ] || continue
        cp "${td}" "${OUT_DIR}/Contents/Resources/tessdata/$(basename "${td}")"
    done
elif [ -x "${OUT_DIR}/Contents/MacOS/bin/tesseract" ]; then
    echo "WARNING: tesseract was bundled but ${MEDIA_DIR}/tessdata is missing." >&2
fi

# 5. Sign the assembled .app bundle inside-out (ad-hoc by default; set AMC_CODESIGN_IDENTITY for Developer ID)
if command -v codesign >/dev/null 2>&1; then
    SIGN_ID="${AMC_CODESIGN_IDENTITY:--}"
    SIGN_OPTS=(--force --sign "${SIGN_ID}")
    APP_SIGN_OPTS=(--force --sign "${SIGN_ID}")
    if [ "${SIGN_ID}" != "-" ]; then
        SIGN_OPTS+=(--options runtime --timestamp)
        APP_SIGN_OPTS+=(--options runtime --timestamp)
        if [ -f "${ROOT_DIR}/packaging/macos/entitlements.plist" ]; then
            APP_SIGN_OPTS+=(--entitlements "${ROOT_DIR}/packaging/macos/entitlements.plist")
        fi
    fi
    echo "Signing ${OUT_DIR} inside-out with identity '${SIGN_ID}'..."
    for f in "${OUT_DIR}/Contents/Frameworks/"*.dylib "${OUT_DIR}/Contents/MacOS/bin/"*; do
        [ -f "${f}" ] && [ ! -L "${f}" ] || continue
        codesign "${SIGN_OPTS[@]}" "${f}"
    done
    codesign "${SIGN_OPTS[@]}" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter-mcp"
    codesign "${APP_SIGN_OPTS[@]}" "${OUT_DIR}/Contents/MacOS/aagedal-media-converter"
    codesign "${APP_SIGN_OPTS[@]}" "${OUT_DIR}"
fi

echo "Built self-contained macOS bundle at: ${OUT_DIR}"
ls -lh "${OUT_DIR}/Contents/MacOS/bin" "${OUT_DIR}/Contents/Frameworks" "${OUT_DIR}/Contents/Resources/models"
