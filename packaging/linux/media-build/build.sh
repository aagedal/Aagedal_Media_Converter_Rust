#!/usr/bin/env bash

# Master Linux FFmpeg + libmpv Build Script
# Adapted from https://github.com/aagedal/ffmpeg-apple-silicon

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

MODE="resume"
TARGET="all"

usage() {
    cat << 'EOF'
Usage: ./build.sh [OPTIONS]

Options:
  --clean            Remove sources, build, compiled, dist, and progress before building
  --resume           Continue from last completed component (default)
  --core-only        Build FFmpeg/ffprobe + libmpv + bmxtools + Silero VAD only
  --ffmpeg-only      Build codecs + FFmpeg/ffprobe only
  --mpv-only         Build libplacebo + libmpv (requires FFmpeg already built)
  --bmx-only         Build BBC bmxtools (raw2bmx, bmxtranswrap, mxf2raw) only
  --vad-only         Download and bundle Silero VAD GGML model only
  --rclone-only      Fetch and verify static rclone binary only
  --avm-only         Build AOM AVM (avmenc, avmdec) for experimental AV2 only
  --ssimulacra2-only Build ssimulacra2_rs perceptual quality tool only
  --tesseract-only   Build static Leptonica + Tesseract OCR + eng.traineddata only
  -h, --help         Show this help message
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --clean) MODE="clean" ;;
        --resume) MODE="resume" ;;
        --core-only) TARGET="core" ;;
        --ffmpeg-only) TARGET="ffmpeg" ;;
        --mpv-only) TARGET="mpv" ;;
        --bmx-only) TARGET="bmx" ;;
        --vad-only) TARGET="vad" ;;
        --rclone-only) TARGET="rclone" ;;
        --avm-only) TARGET="avm" ;;
        --ssimulacra2-only) TARGET="ssimulacra2" ;;
        --tesseract-only) TARGET="tesseract" ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
    esac
    shift
done

source "${SCRIPT_DIR}/config.sh"

echo "=========================================="
echo "Aagedal Media Converter — Linux Media Build"
echo "Architecture: ${ARCH} | CPUs: ${CPU_COUNT}"
echo "FFmpeg ${FFMPEG_VERSION} + libmpv ${MPV_VERSION} + bmxtools ${BMX_VERSION} + rclone ${RCLONE_VERSION} + AVM ${AVM_VERSION} + ssimulacra2_rs + Tesseract ${TESSERACT_VERSION}"
echo "=========================================="

if [ "${MODE}" = "clean" ]; then
    echo "Cleaning previous build artifacts and progress..."
    rm -rf "${BUILD_DIR}" "${SOURCE_DIR}" "${INSTALL_DIR}" "${OUTPUT_DIR}" "${PROGRESS_FILE}"
    mkdir -p "${BUILD_DIR}" "${SOURCE_DIR}" "${INSTALL_DIR}" "${BIN_DIR}" "${LIB_DIR}" "${LIB_DIR}/pkgconfig" "${INCLUDE_DIR}" "${SYS_PKGCONFIG_DIR}"
    refresh_sys_pkgconfig
fi

FFMPEG_SCRIPTS=(
    "01-nasm.sh"
    "02-x264.sh"
    "03-x265.sh"
    "04-libvpx.sh"
    "05-libaom.sh"
    "06-svt-av1.sh"
    "07-vvenc.sh"
    "09-libjxl.sh"
    "10-audio.sh"
    "10a-libwebp.sh"
    "10b-flac.sh"
    "10c-theora.sh"
    "10e-openjpeg.sh"
    "10f-nv-codec-headers.sh"
    "11-extras.sh"
    "11a-whisper.sh"
    "11b-vmaf.sh"
    "12-ffmpeg.sh"
)

MPV_SCRIPTS=(
    "13-libplacebo.sh"
    "14-mpv.sh"
)

BMX_SCRIPTS=(
    "15-bmx.sh"
)

VAD_SCRIPTS=(
    "16-silero-vad.sh"
)

RCLONE_SCRIPTS=(
    "17-rclone.sh"
)

AVM_SCRIPTS=(
    "18-avm.sh"
)

SSIMULACRA2_SCRIPTS=(
    "19-ssimulacra2.sh"
)

TESSERACT_SCRIPTS=(
    "11-extras.sh"
    "20-tesseract.sh"
)

case "${TARGET}" in
    all) BUILD_SCRIPTS=("${FFMPEG_SCRIPTS[@]}" "${MPV_SCRIPTS[@]}" "${BMX_SCRIPTS[@]}" "${VAD_SCRIPTS[@]}" "${RCLONE_SCRIPTS[@]}" "${AVM_SCRIPTS[@]}" "${SSIMULACRA2_SCRIPTS[@]}" "${TESSERACT_SCRIPTS[@]}") ;;
    core) BUILD_SCRIPTS=("${FFMPEG_SCRIPTS[@]}" "${MPV_SCRIPTS[@]}" "${BMX_SCRIPTS[@]}" "${VAD_SCRIPTS[@]}") ;;
    ffmpeg) BUILD_SCRIPTS=("${FFMPEG_SCRIPTS[@]}") ;;
    mpv) BUILD_SCRIPTS=("${MPV_SCRIPTS[@]}") ;;
    bmx) BUILD_SCRIPTS=("${BMX_SCRIPTS[@]}") ;;
    vad) BUILD_SCRIPTS=("${VAD_SCRIPTS[@]}") ;;
    rclone) BUILD_SCRIPTS=("${RCLONE_SCRIPTS[@]}") ;;
    avm) BUILD_SCRIPTS=("${AVM_SCRIPTS[@]}") ;;
    ssimulacra2) BUILD_SCRIPTS=("${SSIMULACRA2_SCRIPTS[@]}") ;;
    tesseract) BUILD_SCRIPTS=("${TESSERACT_SCRIPTS[@]}") ;;
esac

for script in "${BUILD_SCRIPTS[@]}"; do
    script_path="${WORKSPACE}/scripts/${script}"
    if [ ! -f "${script_path}" ]; then
        echo "ERROR: Missing build script: ${script_path}" >&2
        exit 1
    fi
    echo ""
    echo "=========================================="
    echo "Running: ${script}"
    echo "=========================================="
    bash "${script_path}"
done

write_dist_readme "${ARCH_DIST_DIR}"

echo ""
echo "=========================================="
echo "Linux Media Build Complete!"
echo "=========================================="
echo "Artifacts in ${ARCH_DIST_DIR}:"
ls -lh "${ARCH_DIST_DIR}/bin/" 2>/dev/null || true
ls -lh "${ARCH_DIST_DIR}/lib/" 2>/dev/null || true
