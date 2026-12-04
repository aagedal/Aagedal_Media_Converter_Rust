#!/usr/bin/env bash
# Build VVdeC (VVC / H.266 decoder)

source "$(dirname "$0")/../config.sh"

COMPONENT="vvdec"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building VVdeC ${VVDEC_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "vvdec-${VVDEC_VERSION}" ]; then
    download_file "https://github.com/fraunhoferhhi/vvdec/archive/refs/tags/v${VVDEC_VERSION}.tar.gz" \
        "vvdec-${VVDEC_VERSION}.tar.gz"
    tar xf "vvdec-${VVDEC_VERSION}.tar.gz"
fi

mkdir -p "${BUILD_DIR}/vvdec-${VVDEC_VERSION}"
cd "${BUILD_DIR}/vvdec-${VVDEC_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DVVDEC_ENABLE_LINK_TIME_OPT=OFF \
    -DVVDEC_INSTALL_VVDECAPP=OFF \
    -DVVDEC_ENABLE_WERROR=OFF \
    "${SOURCE_DIR}/vvdec-${VVDEC_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

mark_complete "${COMPONENT}"
