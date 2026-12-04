#!/usr/bin/env bash
# Build libjxl (JPEG XL encoder/decoder) + Brotli + Highway

source "$(dirname "$0")/../config.sh"

COMPONENT="libjxl"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building libjxl ${LIBJXL_VERSION} (with Brotli ${BROTLI_VERSION} and Highway ${HIGHWAY_VERSION})..."
cd "${SOURCE_DIR}"

# 1. Brotli
if ! pkg-config --exists libbrotlienc; then
    echo "  Building brotli ${BROTLI_VERSION}..."
    if [ ! -d "brotli-${BROTLI_VERSION}" ]; then
        download_file "https://github.com/google/brotli/archive/v${BROTLI_VERSION}.tar.gz" \
            "brotli-${BROTLI_VERSION}.tar.gz"
        tar xf "brotli-${BROTLI_VERSION}.tar.gz"
    fi
    mkdir -p "${BUILD_DIR}/brotli-${BROTLI_VERSION}"
    cd "${BUILD_DIR}/brotli-${BROTLI_VERSION}"
    cmake \
        -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
        -DCMAKE_INSTALL_LIBDIR=lib \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DBUILD_SHARED_LIBS=OFF \
        -DBROTLI_DISABLE_TESTS=ON \
        "${SOURCE_DIR}/brotli-${BROTLI_VERSION}"
    ninja -j "${CPU_COUNT}"
    ninja install
    cd "${SOURCE_DIR}"
fi

# 2. Highway
if ! pkg-config --exists libhwy; then
    echo "  Building highway ${HIGHWAY_VERSION}..."
    if [ ! -d "highway-${HIGHWAY_VERSION}" ]; then
        download_file "https://github.com/google/highway/archive/${HIGHWAY_VERSION}.tar.gz" \
            "highway-${HIGHWAY_VERSION}.tar.gz"
        tar xf "highway-${HIGHWAY_VERSION}.tar.gz"
    fi
    mkdir -p "${BUILD_DIR}/highway-${HIGHWAY_VERSION}"
    cd "${BUILD_DIR}/highway-${HIGHWAY_VERSION}"
    cmake \
        -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
        -DCMAKE_INSTALL_LIBDIR=lib \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DBUILD_SHARED_LIBS=OFF \
        -DHWY_ENABLE_TESTS=OFF \
        -DHWY_ENABLE_EXAMPLES=OFF \
        -DHWY_ENABLE_CONTRIB=OFF \
        "${SOURCE_DIR}/highway-${HIGHWAY_VERSION}"
    ninja -j "${CPU_COUNT}"
    ninja install
    cd "${SOURCE_DIR}"
fi

# 3. libjxl
if [ ! -d "libjxl-${LIBJXL_VERSION}" ]; then
    download_file "https://github.com/libjxl/libjxl/archive/v${LIBJXL_VERSION}.tar.gz" \
        "libjxl-${LIBJXL_VERSION}.tar.gz"
    tar xf "libjxl-${LIBJXL_VERSION}.tar.gz"
fi

cd "libjxl-${LIBJXL_VERSION}"
./deps.sh
cd "${SOURCE_DIR}"

mkdir -p "${BUILD_DIR}/libjxl-${LIBJXL_VERSION}"
cd "${BUILD_DIR}/libjxl-${LIBJXL_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_PREFIX_PATH="${INSTALL_DIR}" \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_TESTING=OFF \
    -DJPEGXL_ENABLE_TOOLS=OFF \
    -DJPEGXL_ENABLE_DEVTOOLS=OFF \
    -DJPEGXL_ENABLE_BENCHMARK=OFF \
    -DJPEGXL_ENABLE_EXAMPLES=OFF \
    -DJPEGXL_ENABLE_MANPAGES=OFF \
    -DJPEGXL_ENABLE_JNI=OFF \
    -DJPEGXL_ENABLE_SJPEG=OFF \
    -DJPEGXL_ENABLE_OPENEXR=OFF \
    -DJPEGXL_ENABLE_SKCMS=ON \
    -DJPEGXL_FORCE_SYSTEM_BROTLI=ON \
    -DJPEGXL_FORCE_SYSTEM_HWY=ON \
    -DJPEGXL_FORCE_SYSTEM_LCMS2=OFF \
    -DCMAKE_DISABLE_FIND_PACKAGE_LCMS2=ON \
    "${SOURCE_DIR}/libjxl-${LIBJXL_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

# Ensure libjxl_threads.pc links libstdc++ when statically linked on Linux
if [ -f "${LIB_DIR}/pkgconfig/libjxl_threads.pc" ]; then
    if ! grep -q -- "-lstdc++" "${LIB_DIR}/pkgconfig/libjxl_threads.pc"; then
        sed -i 's/^Libs\.private: \(.*\)$/Libs.private: \1 -lstdc++/' "${LIB_DIR}/pkgconfig/libjxl_threads.pc"
    fi
fi
if [ -f "${LIB_DIR}/pkgconfig/libjxl.pc" ]; then
    if ! grep -q -- "-lstdc++" "${LIB_DIR}/pkgconfig/libjxl.pc"; then
        sed -i 's/^Libs\.private: \(.*\)$/Libs.private: \1 -lstdc++/' "${LIB_DIR}/pkgconfig/libjxl.pc"
    fi
fi

mark_complete "${COMPONENT}"
