#!/usr/bin/env bash
# Build libvmaf (Netflix perceptual video quality assessment library)

source "$(dirname "$0")/../config.sh"

COMPONENT="vmaf"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building libvmaf ${VMAF_VERSION}..."
cd "${SOURCE_DIR}"

if [ ! -d "vmaf-${VMAF_VERSION}" ]; then
    download_file "https://github.com/Netflix/vmaf/archive/v${VMAF_VERSION}.tar.gz" \
        "vmaf-${VMAF_VERSION}.tar.gz"
    tar xf "vmaf-${VMAF_VERSION}.tar.gz"
fi

rm -rf "${BUILD_DIR}/vmaf-${VMAF_VERSION}"
meson setup "${BUILD_DIR}/vmaf-${VMAF_VERSION}" "${SOURCE_DIR}/vmaf-${VMAF_VERSION}/libvmaf" \
    --prefix="${INSTALL_DIR}" \
    --libdir=lib \
    --buildtype=release \
    --default-library=static \
    -Denable_tests=false \
    -Denable_docs=false \
    -Dbuilt_in_models=true \
    -Denable_float=true

ninja -C "${BUILD_DIR}/vmaf-${VMAF_VERSION}" -j "${CPU_COUNT}"
ninja -C "${BUILD_DIR}/vmaf-${VMAF_VERSION}" install

# Ensure libvmaf.pc pulls in libstdc++ for static linking on Linux
if [ -f "${LIB_DIR}/pkgconfig/libvmaf.pc" ]; then
    if ! grep -q -- "-lstdc++" "${LIB_DIR}/pkgconfig/libvmaf.pc"; then
        sed -i 's/^Libs: \(.*\)$/Libs: \1 -lstdc++/' "${LIB_DIR}/pkgconfig/libvmaf.pc"
    fi
fi

mark_complete "${COMPONENT}"
