#!/usr/bin/env bash
# Build BBC bmxtools (raw2bmx, bmxtranswrap, mxf2raw) with statically linked
# libbmx, libMXF, libMXF++, uriparser, and expat for portable Linux bundling.

source "$(dirname "$0")/../config.sh"

COMPONENT="bmx-${BMX_VERSION}-linux-${ARCH}"
if is_complete "${COMPONENT}" \
    && [ -x "${ARCH_DIST_DIR}/bin/raw2bmx" ] \
    && [ -x "${ARCH_DIST_DIR}/bin/bmxtranswrap" ] \
    && [ -x "${ARCH_DIST_DIR}/bin/mxf2raw" ]; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building BBC bmxtools ${BMX_VERSION} (raw2bmx, bmxtranswrap, mxf2raw)..."
cd "${SOURCE_DIR}"

BMX_SRC="${SOURCE_DIR}/bmx-${BMX_VERSION}"
if [ ! -d "${BMX_SRC}" ]; then
    git clone --depth 1 --branch "v${BMX_VERSION}" --recurse-submodules --shallow-submodules \
        https://github.com/bbc/bmx.git "${BMX_SRC}"
fi

BMX_BUILD="${BUILD_DIR}/bmx-${BMX_VERSION}"
rm -rf "${BMX_BUILD}"
mkdir -p "${BMX_BUILD}"
cd "${BMX_BUILD}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DBMX_BUILD_LIB_ONLY=OFF \
    -DBMX_BUILD_APPS=ON \
    -DBMX_BUILD_TOOLS=OFF \
    -DBMX_BUILD_TESTING=OFF \
    -DBMX_BUILD_WITH_LIBCURL=OFF \
    -DBMX_BUILD_URIPARSER_SOURCE=ON \
    -DBMX_BUILD_EXPAT_SOURCE=ON \
    "${BMX_SRC}"

ninja -j "${CPU_COUNT}" raw2bmx bmxtranswrap mxf2raw

mkdir -p "${ARCH_DIST_DIR}/bin"
for tool in raw2bmx bmxtranswrap mxf2raw; do
    src_bin=""
    for candidate in \
        "${BMX_BUILD}/apps/${tool}/${tool}" \
        "${BMX_BUILD}/apps/${tool}" \
        "${BMX_BUILD}/${tool}"; do
        if [ -f "${candidate}" ] && [ -x "${candidate}" ]; then
            src_bin="${candidate}"
            break
        fi
    done
    if [ -z "${src_bin}" ]; then
        echo "ERROR: Built bmxtool binary not found: ${tool}" >&2
        exit 1
    fi
    strip "${src_bin}" || true
    copy_dist_binary "${src_bin}" "${ARCH_DIST_DIR}/bin/${tool}"
    verify_linux_elf_deps "${ARCH_DIST_DIR}/bin/${tool}"
    "${ARCH_DIST_DIR}/bin/${tool}" --version || true
done

mark_complete "${COMPONENT}"
