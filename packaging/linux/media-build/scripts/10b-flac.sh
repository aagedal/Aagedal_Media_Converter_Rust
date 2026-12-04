#!/usr/bin/env bash
# Build FLAC (Free Lossless Audio Codec)

source "$(dirname "$0")/../config.sh"

COMPONENT="flac"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building FLAC ${FLAC_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "flac-${FLAC_VERSION}" ]; then
    download_file "https://github.com/xiph/flac/releases/download/${FLAC_VERSION}/flac-${FLAC_VERSION}.tar.xz" \
        "flac-${FLAC_VERSION}.tar.xz"
    tar xf "flac-${FLAC_VERSION}.tar.xz"
fi

mkdir -p "${BUILD_DIR}/flac-${FLAC_VERSION}"
cd "${BUILD_DIR}/flac-${FLAC_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_PROGRAMS=OFF \
    -DBUILD_EXAMPLES=OFF \
    -DBUILD_TESTING=OFF \
    -DBUILD_DOCS=OFF \
    -DINSTALL_MANPAGES=OFF \
    -DWITH_OGG=ON \
    -DOGG_INCLUDE_DIR="${INCLUDE_DIR}" \
    -DOGG_LIBRARY="${LIB_DIR}/libogg.a" \
    "${SOURCE_DIR}/flac-${FLAC_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

mark_complete "${COMPONENT}"
