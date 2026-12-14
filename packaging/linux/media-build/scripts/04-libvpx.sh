#!/usr/bin/env bash
# Build libvpx (VP8/VP9 encoder/decoder)

source "$(dirname "$0")/../config.sh"

COMPONENT="libvpx"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building libvpx ${LIBVPX_VERSION} (${VPX_TARGET})..."
cd "${SOURCE_DIR}"

if [ ! -d "libvpx-${LIBVPX_VERSION}" ]; then
    download_file "https://github.com/webmproject/libvpx/archive/v${LIBVPX_VERSION}.tar.gz" \
        "v${LIBVPX_VERSION}.tar.gz"
    tar xf "v${LIBVPX_VERSION}.tar.gz"
fi

mkdir -p "${BUILD_DIR}/libvpx-${LIBVPX_VERSION}"
cd "${BUILD_DIR}/libvpx-${LIBVPX_VERSION}"

VPX_EXTRA_FLAGS=()
if [ "${ARCH}" = "x86_64" ]; then
    VPX_EXTRA_FLAGS+=(--as=nasm)
fi

"${SOURCE_DIR}/libvpx-${LIBVPX_VERSION}/configure" \
    --prefix="${INSTALL_DIR}" \
    --libdir="${LIB_DIR}" \
    --target="${VPX_TARGET}" \
    --disable-shared \
    --enable-static \
    --enable-pic \
    --disable-examples \
    --disable-unit-tests \
    --disable-docs \
    --enable-vp8 \
    --enable-vp9 \
    --enable-vp9-highbitdepth \
    "${VPX_EXTRA_FLAGS[@]}"

make ${MAKEFLAGS}
make install

mark_complete "${COMPONENT}"
