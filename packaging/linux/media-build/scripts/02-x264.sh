#!/usr/bin/env bash
# Build x264 (H.264/AVC encoder)

source "$(dirname "$0")/../config.sh"

COMPONENT="x264"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building x264 (${X264_VERSION})..."
cd "${SOURCE_DIR}"

if [ ! -d "x264" ]; then
    git clone --depth 1 -b "${X264_VERSION}" https://code.videolan.org/videolan/x264.git
fi

cd x264
./configure \
    --prefix="${INSTALL_DIR}" \
    --libdir="${LIB_DIR}" \
    --enable-static \
    --enable-pic \
    --disable-cli \
    --disable-opencl

make ${MAKEFLAGS}
make install

mark_complete "${COMPONENT}"
