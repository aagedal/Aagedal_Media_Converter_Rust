#!/usr/bin/env bash
# Build OpenJPEG (JPEG 2000 encoder/decoder for DCP & IMF)

source "$(dirname "$0")/../config.sh"

COMPONENT="openjpeg"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building OpenJPEG ${OPENJPEG_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "openjpeg-${OPENJPEG_VERSION}" ]; then
    download_file "https://github.com/uclouvain/openjpeg/archive/refs/tags/v${OPENJPEG_VERSION}.tar.gz" \
        "openjpeg-${OPENJPEG_VERSION}.tar.gz"
    tar xf "openjpeg-${OPENJPEG_VERSION}.tar.gz"
fi

mkdir -p "${BUILD_DIR}/openjpeg-${OPENJPEG_VERSION}"
cd "${BUILD_DIR}/openjpeg-${OPENJPEG_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DCMAKE_C_FLAGS="${CFLAGS}" \
    -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_STATIC_LIBS=ON \
    -DBUILD_CODEC=OFF \
    -DBUILD_THIRDPARTY=OFF \
    -DBUILD_TESTING=OFF \
    "${SOURCE_DIR}/openjpeg-${OPENJPEG_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

mark_complete "${COMPONENT}"
