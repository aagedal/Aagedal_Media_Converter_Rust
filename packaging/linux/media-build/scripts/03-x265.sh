#!/usr/bin/env bash
# Build x265 (HEVC/H.265 encoder — combined 8-bit + 10-bit + 12-bit static library)

source "$(dirname "$0")/../config.sh"

COMPONENT="x265"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building x265 ${X265_VERSION} (8/10/12-bit static)..."
cd "${SOURCE_DIR}"

if [ ! -d "x265-${X265_VERSION}" ]; then
    git clone --depth 1 --branch "${X265_VERSION}" https://bitbucket.org/multicoreware/x265_git.git "x265-${X265_VERSION}"
fi

# GCC 15+ no longer transitively includes <cstdint> in json11.cpp
JSON11_CPP="${SOURCE_DIR}/x265-${X265_VERSION}/source/dynamicHDR10/json11/json11.cpp"
if [ -f "${JSON11_CPP}" ] && ! grep -q '#include <cstdint>' "${JSON11_CPP}"; then
    sed -i '1i #include <cstdint>' "${JSON11_CPP}"
fi

X265_SRC="${SOURCE_DIR}/x265-${X265_VERSION}/source"
X265_BUILD="${BUILD_DIR}/x265-${X265_VERSION}"
rm -rf "${X265_BUILD}"
mkdir -p "${X265_BUILD}/12bit" "${X265_BUILD}/10bit" "${X265_BUILD}/8bit"

# 12-bit library
cd "${X265_BUILD}/12bit"
cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DHIGH_BIT_DEPTH=ON \
    -DEXPORT_C_API=OFF \
    -DENABLE_SHARED=OFF \
    -DENABLE_CLI=OFF \
    -DENABLE_LIBNUMA=OFF \
    -DMAIN12=ON \
    -DENABLE_ASSEMBLY=ON \
    "${X265_SRC}"
ninja -j "${CPU_COUNT}"

# 10-bit library
cd "${X265_BUILD}/10bit"
cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DHIGH_BIT_DEPTH=ON \
    -DEXPORT_C_API=OFF \
    -DENABLE_SHARED=OFF \
    -DENABLE_CLI=OFF \
    -DENABLE_LIBNUMA=OFF \
    -DENABLE_HDR10_PLUS=ON \
    -DENABLE_ASSEMBLY=ON \
    "${X265_SRC}"
ninja -j "${CPU_COUNT}"

# 8-bit main library linked with 10-bit and 12-bit
cd "${X265_BUILD}/8bit"
ln -sf "${X265_BUILD}/10bit/libx265.a" libx265_main10.a
ln -sf "${X265_BUILD}/12bit/libx265.a" libx265_main12.a
cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DEXTRA_LIB="x265_main10.a;x265_main12.a" \
    -DEXTRA_LINK_FLAGS="-L." \
    -DLINKED_10BIT=ON \
    -DLINKED_12BIT=ON \
    -DENABLE_SHARED=OFF \
    -DENABLE_CLI=OFF \
    -DENABLE_LIBNUMA=OFF \
    -DENABLE_ASSEMBLY=ON \
    "${X265_SRC}"
ninja -j "${CPU_COUNT}"

# Merge 8-bit, 10-bit, and 12-bit archives into a single static libx265.a
mv libx265.a libx265_main.a
ar -M << 'EOF'
CREATE libx265.a
ADDLIB libx265_main.a
ADDLIB libx265_main10.a
ADDLIB libx265_main12.a
SAVE
END
EOF

ninja install
cp -f libx265.a "${LIB_DIR}/libx265.a"

mkdir -p "${LIB_DIR}/pkgconfig"
cat > "${LIB_DIR}/pkgconfig/x265.pc" << EOF
prefix=${INSTALL_DIR}
exec_prefix=\${prefix}
libdir=\${exec_prefix}/lib
includedir=\${prefix}/include

Name: x265
Description: H.265/HEVC video encoder (8/10/12-bit)
Version: ${X265_VERSION}
Libs: -L\${libdir} -lx265
Libs.private: -lstdc++ -lm -ldl -lpthread
Cflags: -I\${includedir}
EOF

mark_complete "${COMPONENT}"
