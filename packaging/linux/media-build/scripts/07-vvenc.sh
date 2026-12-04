#!/usr/bin/env bash
# Build VVenC (VVC / H.266 encoder)

source "$(dirname "$0")/../config.sh"

COMPONENT="vvenc"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building VVenC ${VVENC_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "vvenc-${VVENC_VERSION}" ]; then
    download_file "https://github.com/fraunhoferhhi/vvenc/archive/refs/tags/v${VVENC_VERSION}.tar.gz" \
        "vvenc-${VVENC_VERSION}.tar.gz"
    tar xf "vvenc-${VVENC_VERSION}.tar.gz"
fi

mkdir -p "${BUILD_DIR}/vvenc-${VVENC_VERSION}"
cd "${BUILD_DIR}/vvenc-${VVENC_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DVVENC_ENABLE_LINK_TIME_OPT=OFF \
    -DVVENC_INSTALL_FULLFEATURE_APP=OFF \
    -DVVENC_INSTALL_SIMPLE_APP=OFF \
    -DVVENC_ENABLE_WERROR=OFF \
    "${SOURCE_DIR}/vvenc-${VVENC_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

mark_complete "${COMPONENT}"
