#!/usr/bin/env bash
# Build libaom (AV1 encoder/decoder)

source "$(dirname "$0")/../config.sh"

COMPONENT="libaom"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building libaom ${LIBAOM_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "libaom-${LIBAOM_VERSION}" ]; then
    download_file "https://storage.googleapis.com/aom-releases/libaom-${LIBAOM_VERSION}.tar.gz" \
        "libaom-${LIBAOM_VERSION}.tar.gz"
    tar xf "libaom-${LIBAOM_VERSION}.tar.gz"
fi

mkdir -p "${BUILD_DIR}/libaom-${LIBAOM_VERSION}"
cd "${BUILD_DIR}/libaom-${LIBAOM_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DENABLE_TESTS=OFF \
    -DENABLE_EXAMPLES=OFF \
    -DENABLE_DOCS=OFF \
    -DENABLE_TOOLS=OFF \
    "${SOURCE_DIR}/libaom-${LIBAOM_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

mark_complete "${COMPONENT}"
