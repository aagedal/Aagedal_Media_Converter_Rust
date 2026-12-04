#!/usr/bin/env bash
# Install nv-codec-headers (ffnvcodec) for runtime-dlopen NVIDIA NVENC/NVDEC support on Linux

source "$(dirname "$0")/../config.sh"

COMPONENT="nv-codec-headers"
if [ "${ENABLE_NVENC}" != "1" ]; then
    echo "[SKIP] ${COMPONENT} disabled (ENABLE_NVENC=${ENABLE_NVENC})"
    exit 0
fi

if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Installing nv-codec-headers ${NV_CODEC_HEADERS_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "nv-codec-headers-${NV_CODEC_HEADERS_VERSION}" ]; then
    download_file "https://github.com/FFmpeg/nv-codec-headers/archive/refs/tags/${NV_CODEC_HEADERS_VERSION}.tar.gz" \
        "nv-codec-headers-${NV_CODEC_HEADERS_VERSION}.tar.gz"
    tar xf "nv-codec-headers-${NV_CODEC_HEADERS_VERSION}.tar.gz"
fi

cd "nv-codec-headers-${NV_CODEC_HEADERS_VERSION}"
make PREFIX="${INSTALL_DIR}" LIBDIR="lib" install

mark_complete "${COMPONENT}"
