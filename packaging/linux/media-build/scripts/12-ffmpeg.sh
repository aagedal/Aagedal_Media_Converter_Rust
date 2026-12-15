#!/usr/bin/env bash
# Build FFmpeg 9.1 for Linux with static codec stack, Aagedal patches, NVENC, and VA-API

source "$(dirname "$0")/../config.sh"

RECIPE_DIR="$(cd "$(dirname "$0")" && pwd)"
COMPONENT="$(ffmpeg_component_name)"
OUT_BIN_DIR="${ARCH_DIST_DIR}/bin"

if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    if [ -x "${OUT_BIN_DIR}/ffmpeg" ] && [ -x "${OUT_BIN_DIR}/ffprobe" ] && [ -f "${LIB_DIR}/pkgconfig/libavcodec.pc" ]; then
        exit 0
    fi
    echo "Completed binaries or static libs missing; rebuilding FFmpeg..."
fi

echo "Building FFmpeg ${FFMPEG_VERSION} for Linux (${ARCH})..."
cd "${SOURCE_DIR}"

TREE="${SOURCE_DIR}/ffmpeg-${FFMPEG_VERSION}"
if [ ! -d "${TREE}" ]; then
    ARCHIVE="${SOURCE_DIR}/ffmpeg-${FFMPEG_VERSION}.tar.xz"
    download_file "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz" "${ARCHIVE}"
    rm -rf "${TREE}.tmp"
    mkdir -p "${TREE}.tmp"
    tar xf "${ARCHIVE}" --strip-components=1 -C "${TREE}.tmp"
    mv "${TREE}.tmp" "${TREE}"
fi

cd "${TREE}"

# 1. MOV muxer H.264 fiel atom patch (for interlaced H.264 / AVC-Intra in .mov)
MOVENC_HASH="$(sha256sum libavformat/movenc.c | cut -d ' ' -f1)"
case "${MOVENC_HASH}" in
    a7d7237ed825a011ceaa31accfdef5331e105c975167700c0ba9e407731c6dbe)
        patch --batch --fuzz=0 -p1 -i "${RECIPE_DIR}/ffmpeg/movenc-h264-fiel.patch"
        ;;
    ec5aae9d045a9c6581f09015a20c7abdf6ec9c28b9bad1db6cccdfbe9c209d2c) ;;
    *) echo "ERROR: Unrecognized libavformat/movenc.c hash: ${MOVENC_HASH}" >&2; exit 1 ;;
esac
if [ "$(sha256sum libavformat/movenc.c | cut -d ' ' -f1)" != \
     "ec5aae9d045a9c6581f09015a20c7abdf6ec9c28b9bad1db6cccdfbe9c209d2c" ]; then
    echo "ERROR: movenc fiel patch produced unexpected bytes" >&2
    exit 1
fi

# 2. OpenJPEG DCI max_cs_size + IMF profiles patches
OPENJPEG_ENC_HASH="$(sha256sum libavcodec/libopenjpegenc.c | cut -d ' ' -f1)"
case "${OPENJPEG_ENC_HASH}" in
    6b6bf1241f3606f83929920d08d576e33f88ddb76fa682d98c3cb0ae3d41bef7)
        patch --batch --fuzz=0 -p1 -i "${RECIPE_DIR}/ffmpeg/libopenjpegenc-max-size.patch"
        patch --batch --fuzz=0 -p1 -i "${RECIPE_DIR}/ffmpeg/libopenjpegenc-imf.patch"
        ;;
    9c5e75a7941888a2cf4972c21a9481a0f5d7c3791dcb210e1512d8e014a19c39)
        patch --batch --fuzz=0 -p1 -i "${RECIPE_DIR}/ffmpeg/libopenjpegenc-imf.patch"
        ;;
    740027d284ec225b67220fa7bd970f1cf6be953953d558a223e2c7c96fdcbb12) ;;
    *) echo "ERROR: Unrecognized libavcodec/libopenjpegenc.c hash: ${OPENJPEG_ENC_HASH}" >&2; exit 1 ;;
esac
if [ "$(sha256sum libavcodec/libopenjpegenc.c | cut -d ' ' -f1)" != \
     "740027d284ec225b67220fa7bd970f1cf6be953953d558a223e2c7c96fdcbb12" ]; then
    echo "ERROR: libopenjpegenc patches produced unexpected bytes" >&2
    exit 1
fi

# 3. Canonical Whisper JSON + word details + initial_prompt patches + ASan/UBSan harness
python3 "${RECIPE_DIR}/ci/test_ffmpeg_whisper_patch.py"
PATCHED_HASH="426d77efd5678d610d095b9f7552a097a39c7798367b4bbfdb0dcb2fe6d15ee4"
FILTER_HASH="$(sha256sum libavfilter/af_whisper.c | cut -d ' ' -f1)"
if [ "${FILTER_HASH}" != "${PATCHED_HASH}" ]; then
    rm -f libavfilter/af_whisper.c.patched
    python3 "${RECIPE_DIR}/ffmpeg/prepare_whisper_source.py" libavfilter/af_whisper.c \
        --output libavfilter/af_whisper.c.patched
    mv libavfilter/af_whisper.c.patched libavfilter/af_whisper.c
fi
if [ "$(sha256sum libavfilter/af_whisper.c | cut -d ' ' -f1)" != "${PATCHED_HASH}" ]; then
    echo "ERROR: af_whisper patches produced unexpected bytes" >&2
    exit 1
fi

SRC_FF_VER=""
if [ -f VERSION ]; then
    SRC_FF_VER="$(tr -d '\r\n' < VERSION)"
elif [ -f RELEASE ]; then
    SRC_FF_VER="$(tr -d '\r\n' < RELEASE)"
fi
if [ -z "${SRC_FF_VER}" ] || { [ "${SRC_FF_VER}" != "${FFMPEG_VERSION}" ] && [ "${SRC_FF_VER%.git}" != "${FFMPEG_VERSION}" ]; }; then
    echo "ERROR: FFmpeg source tree version '${SRC_FF_VER:-missing}' does not match ${FFMPEG_VERSION}" >&2
    exit 1
fi

make distclean 2>/dev/null || true

EXTRA_HW_FLAGS=()
if [ "${ENABLE_NVENC}" = "1" ] && pkg-config --exists ffnvcodec; then
    EXTRA_HW_FLAGS+=(--enable-ffnvcodec --enable-nvenc --enable-nvdec --enable-cuvid)
else
    EXTRA_HW_FLAGS+=(--disable-ffnvcodec --disable-nvenc --disable-nvdec --disable-cuvid)
fi

if [ "${ENABLE_VAAPI}" = "1" ] && pkg-config --exists libva libva-drm libdrm; then
    EXTRA_HW_FLAGS+=(--enable-vaapi --enable-libdrm)
else
    EXTRA_HW_FLAGS+=(--disable-vaapi --disable-libdrm)
fi

FONTCONFIG_FFMPEG_OPT="--disable-libfontconfig"
if pkg-config --exists fontconfig; then
    FONTCONFIG_FFMPEG_OPT="--enable-libfontconfig"
fi

./configure \
    --prefix="${INSTALL_DIR}" \
    --libdir="${LIB_DIR}" \
    --arch="${FFMPEG_ARCH}" \
    --target-os=linux \
    --pkg-config-flags="--static" \
    --extra-cflags="${CFLAGS}" \
    --extra-cxxflags="${CXXFLAGS}" \
    --extra-ldflags="${LDFLAGS}" \
    --extra-libs="-lpthread -lm -ldl -lz -lstdc++" \
    --enable-static \
    --disable-shared \
    --enable-pic \
    --enable-gpl \
    --enable-version3 \
    --disable-debug \
    --disable-doc \
    --enable-pthreads \
    --enable-runtime-cpudetect \
    \
    --disable-libxcb \
    --disable-libxcb-shm \
    --disable-libxcb-xfixes \
    --disable-libxcb-shape \
    --disable-sdl2 \
    --disable-xlib \
    --disable-vulkan \
    --disable-cuda-llvm \
    --disable-vdpau \
    --disable-alsa \
    --disable-sndio \
    --disable-lzma \
    --disable-bzlib \
    "${FONTCONFIG_FFMPEG_OPT}" \
    "${EXTRA_HW_FLAGS[@]}" \
    \
    --enable-libass \
    --enable-libharfbuzz \
    --enable-libfreetype \
    --enable-libfribidi \
    --enable-libx264 \
    --enable-libx265 \
    --enable-libvpx \
    --enable-libaom \
    --enable-libsvtav1 \
    --enable-libvvenc \
    --enable-libjxl \
    --enable-libwebp \
    --enable-libopus \
    --enable-libvorbis \
    --enable-libmp3lame \
    --enable-libtheora \
    --enable-libopenjpeg \
    --enable-libvmaf \
    --enable-whisper

make ${MAKEFLAGS}
make install

FF_VER_OUT="$(./ffmpeg -version)"
if ! printf '%s\n' "${FF_VER_OUT}" | sed -n '1p' | grep -Fq "ffmpeg version ${FFMPEG_VERSION}"; then
    echo "ERROR: Built FFmpeg binary does not report version ${FFMPEG_VERSION}" >&2
    exit 1
fi

python3 "${RECIPE_DIR}/ci/test_movenc_fiel.py" --ffmpeg ./ffmpeg --ffprobe ./ffprobe

mkdir -p "${OUT_BIN_DIR}"
copy_dist_binary ./ffmpeg "${OUT_BIN_DIR}/ffmpeg"
copy_dist_binary ./ffprobe "${OUT_BIN_DIR}/ffprobe"

verify_linux_elf_deps "${OUT_BIN_DIR}/ffmpeg"
verify_linux_elf_deps "${OUT_BIN_DIR}/ffprobe"

echo "FFmpeg + ffprobe installed to ${OUT_BIN_DIR}"
mark_complete "${COMPONENT}"
