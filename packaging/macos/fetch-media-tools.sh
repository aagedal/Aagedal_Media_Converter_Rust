#!/usr/bin/env bash
# Fetch and build portable macOS binaries into packaging/macos/dist/{bin,models,tessdata}
# so packaging/macos/bundle-macos.sh can assemble a self-contained .app bundle.
#
# Covers:
#   - Silero VAD GGML model (ggml-silero-v6.2.0.bin)
#   - rclone (official portable macOS release binary)
#   - BBC bmxtools 1.6 (raw2bmx, bmxtranswrap, mxf2raw — built statically from source)
#   - AOM AVM (avmenc, avmdec — built statically from source)
#   - ssimulacra2_rs (built via cargo)
#   - eng.traineddata (for bundled Tesseract OCR)
#   - Copies ffmpeg & ffprobe from AMC_FFMPEG_DIST_DIR (from aagedal/ffmpeg-apple-silicon) if provided

set -euo pipefail

if [ "$(uname -s)" != "Darwin" ]; then
    echo "ERROR: This script is for macOS hosts only." >&2
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK_DIR="${SCRIPT_DIR}/media-work"
DIST_DIR="${SCRIPT_DIR}/dist"
BIN_DIR="${DIST_DIR}/bin"
MODELS_DIR="${DIST_DIR}/models"
TESSDATA_DIR="${DIST_DIR}/tessdata"

ARCH="$(uname -m)"
case "${ARCH}" in
    arm64) RCLONE_ARCH="arm64" ;;
    x86_64) RCLONE_ARCH="amd64" ;;
    *) echo "ERROR: Unsupported macOS architecture: ${ARCH}" >&2; exit 1 ;;
esac

CPU_COUNT="$(sysctl -n hw.ncpu 2>/dev/null || echo 4)"
SILERO_VAD_VERSION="${SILERO_VAD_VERSION:-6.2.0}"
RCLONE_VERSION="${RCLONE_VERSION:-1.76.1}"
BMX_VERSION="${BMX_VERSION:-1.6}"
AVM_VERSION="${AVM_VERSION:-research-v15.0.0}"

mkdir -p "${WORK_DIR}" "${BIN_DIR}" "${MODELS_DIR}" "${TESSDATA_DIR}"

# 1. Silero VAD model
SILERO_FILE="${MODELS_DIR}/ggml-silero-v${SILERO_VAD_VERSION}.bin"
if [ ! -s "${SILERO_FILE}" ]; then
    echo "Downloading Silero VAD v${SILERO_VAD_VERSION}..."
    curl -fsSL --retry 3 \
        "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v${SILERO_VAD_VERSION}.bin" \
        -o "${SILERO_FILE}.part"
    mv "${SILERO_FILE}.part" "${SILERO_FILE}"
fi

# 2. rclone (portable static Go binary)
if [ ! -x "${BIN_DIR}/rclone" ]; then
    echo "Downloading rclone v${RCLONE_VERSION} (macOS ${RCLONE_ARCH})..."
    RCLONE_ZIP="${WORK_DIR}/rclone-v${RCLONE_VERSION}-osx-${RCLONE_ARCH}.zip"
    curl -fsSL --retry 3 \
        "https://downloads.rclone.org/v${RCLONE_VERSION}/rclone-v${RCLONE_VERSION}-osx-${RCLONE_ARCH}.zip" \
        -o "${RCLONE_ZIP}"
    rm -rf "${WORK_DIR}/rclone-extract"
    unzip -qo "${RCLONE_ZIP}" -d "${WORK_DIR}/rclone-extract"
    RCLONE_BIN="$(find "${WORK_DIR}/rclone-extract" -maxdepth 2 -type f -name rclone -print -quit)"
    if [ -z "${RCLONE_BIN}" ] || [ ! -f "${RCLONE_BIN}" ]; then
        echo "ERROR: Could not locate rclone binary inside ${RCLONE_ZIP}" >&2
        exit 1
    fi
    install -m755 "${RCLONE_BIN}" "${BIN_DIR}/rclone"
fi

# 3. BBC bmxtools 1.6 (static libbmx / libMXF / libMXF++ / uriparser / expat)
if [ ! -x "${BIN_DIR}/raw2bmx" ] || [ ! -x "${BIN_DIR}/bmxtranswrap" ] || [ ! -x "${BIN_DIR}/mxf2raw" ]; then
    echo "Building static BBC bmxtools v${BMX_VERSION}..."
    BMX_SRC="${WORK_DIR}/bmx-${BMX_VERSION}"
    if [ ! -d "${BMX_SRC}" ]; then
        git clone --depth 1 --branch "v${BMX_VERSION}" --recurse-submodules --shallow-submodules \
            https://github.com/bbc/bmx.git "${BMX_SRC}"
    fi
    BMX_BUILD="${WORK_DIR}/bmx-build"
    rm -rf "${BMX_BUILD}"
    cmake -S "${BMX_SRC}" -B "${BMX_BUILD}" \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0 \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DBUILD_SHARED_LIBS=OFF \
        -DBMX_BUILD_LIB_ONLY=OFF \
        -DBMX_BUILD_APPS=ON \
        -DBMX_BUILD_TOOLS=OFF \
        -DBMX_BUILD_TESTING=OFF \
        -DBMX_BUILD_WITH_LIBCURL=OFF \
        -DBMX_BUILD_URIPARSER_SOURCE=ON \
        -DBMX_BUILD_EXPAT_SOURCE=ON
    cmake --build "${BMX_BUILD}" -j "${CPU_COUNT}" --target raw2bmx bmxtranswrap mxf2raw
    for tool in raw2bmx bmxtranswrap mxf2raw; do
        src_bin="$(find "${BMX_BUILD}" -type f -name "${tool}" -perm +111 -print -quit)"
        if [ -z "${src_bin}" ] || [ ! -x "${src_bin}" ]; then
            echo "ERROR: Could not locate built ${tool} binary under ${BMX_BUILD}" >&2
            exit 1
        fi
        install -m755 "${src_bin}" "${BIN_DIR}/${tool}"
    done
fi

# 4. AOM AVM (avmenc & avmdec)
if [ ! -x "${BIN_DIR}/avmenc" ] || [ ! -x "${BIN_DIR}/avmdec" ]; then
    echo "Building static AOM AVM ${AVM_VERSION}..."
    AVM_SRC="${WORK_DIR}/avm-${AVM_VERSION}"
    if [ ! -d "${AVM_SRC}" ]; then
        git clone --depth 1 --branch "${AVM_VERSION}" \
            https://github.com/AOMediaCodec/avm.git "${AVM_SRC}"
    fi
    AVM_BUILD="${WORK_DIR}/avm-build"
    rm -rf "${AVM_BUILD}"
    cmake -S "${AVM_SRC}" -B "${AVM_BUILD}" \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0 \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DBUILD_SHARED_LIBS=OFF \
        -DENABLE_DOCS=0 \
        -DENABLE_TESTS=0 \
        -DENABLE_TESTDATA=0 \
        -DENABLE_EXAMPLES=1 \
        -DENABLE_TOOLS=0 \
        -DCONFIG_AV2_DECODER=1
    # Build default targets (tests/docs/tools are disabled) so both `avmenc`/`avmdec` and `aomenc`/`aomdec` target names work.
    cmake --build "${AVM_BUILD}" -j "${CPU_COUNT}"
    for pair in "avmenc:aomenc" "avmdec:aomdec"; do
        dest_name="${pair%%:*}"
        fallback_name="${pair##*:}"
        src_bin="${AVM_BUILD}/${dest_name}"
        [ -f "${src_bin}" ] && [ -x "${src_bin}" ] || src_bin="${AVM_BUILD}/${fallback_name}"
        install -m755 "${src_bin}" "${BIN_DIR}/${dest_name}"
    done
fi

# 5. ssimulacra2_rs
if [ ! -x "${BIN_DIR}/ssimulacra2_rs" ] && command -v cargo >/dev/null 2>&1; then
    echo "Building ssimulacra2_rs..."
    SSIM_ROOT="${WORK_DIR}/ssimulacra2-root"
    rm -rf "${SSIM_ROOT}"
    MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}" \
        cargo install --locked --root "${SSIM_ROOT}" ssimulacra2_rs
    install -m755 "${SSIM_ROOT}/bin/ssimulacra2_rs" "${BIN_DIR}/ssimulacra2_rs"
fi

# 6. Tesseract English tessdata_fast model
if [ ! -s "${TESSDATA_DIR}/eng.traineddata" ]; then
    echo "Downloading eng.traineddata..."
    curl -fsSL --retry 3 \
        "https://github.com/tesseract-ocr/tessdata_fast/raw/main/eng.traineddata" \
        -o "${TESSDATA_DIR}/eng.traineddata.part"
    mv "${TESSDATA_DIR}/eng.traineddata.part" "${TESSDATA_DIR}/eng.traineddata"
fi

# 7. Copy static ffmpeg & ffprobe from aagedal/ffmpeg-apple-silicon build if supplied
if [ -n "${AMC_FFMPEG_DIST_DIR:-}" ]; then
    for tool in ffmpeg ffprobe; do
        if [ -x "${AMC_FFMPEG_DIST_DIR}/${tool}" ]; then
            install -m755 "${AMC_FFMPEG_DIST_DIR}/${tool}" "${BIN_DIR}/${tool}"
        fi
    done
fi

echo ""
echo "Prepared macOS media dist in: ${DIST_DIR}"
ls -lh "${BIN_DIR}" "${MODELS_DIR}" "${TESSDATA_DIR}"
if [ ! -x "${BIN_DIR}/ffmpeg" ] || [ ! -x "${BIN_DIR}/ffprobe" ]; then
    echo ""
    echo "NOTE: Place static macOS ffmpeg & ffprobe (from https://github.com/aagedal/ffmpeg-apple-silicon)"
    echo "      into ${BIN_DIR}/ (or re-run with AMC_FFMPEG_DIST_DIR=/path/to/dist)."
fi
if [ ! -x "${BIN_DIR}/tesseract" ]; then
    echo "NOTE: Place a static macOS tesseract binary into ${BIN_DIR}/tesseract for bundled bitmap subtitle OCR."
fi
