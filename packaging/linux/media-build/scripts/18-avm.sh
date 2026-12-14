#!/usr/bin/env bash
# Build Alliance for Open Media AVM (AV2 reference encoder/decoder: avmenc & avmdec)
# statically for self-contained Linux bundling.

source "$(dirname "$0")/../config.sh"

COMPONENT="avm-${AVM_VERSION}-linux-${ARCH}"
DEST_ENC="${ARCH_DIST_DIR}/bin/avmenc"
DEST_DEC="${ARCH_DIST_DIR}/bin/avmdec"

if is_complete "${COMPONENT}" && [ -x "${DEST_ENC}" ] && [ -x "${DEST_DEC}" ]; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building AOM AVM ${AVM_VERSION} (avmenc & avmdec) for Linux (${ARCH})..."
mkdir -p "${SOURCE_DIR}" "${BUILD_DIR}" "${ARCH_DIST_DIR}/bin"

AVM_SRC="${SOURCE_DIR}/avm-${AVM_VERSION}"
if [ ! -d "${AVM_SRC}" ]; then
    git clone --depth 1 --branch "${AVM_VERSION}" \
        https://github.com/AOMediaCodec/avm.git "${AVM_SRC}"
fi

AVM_BUILD="${BUILD_DIR}/avm-${AVM_VERSION}"
rm -rf "${AVM_BUILD}"
mkdir -p "${AVM_BUILD}"
cd "${AVM_BUILD}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DENABLE_DOCS=0 \
    -DENABLE_TESTS=0 \
    -DENABLE_TESTDATA=0 \
    -DENABLE_EXAMPLES=1 \
    -DENABLE_TOOLS=0 \
    -DCONFIG_AV2_DECODER=1 \
    "${AVM_SRC}"

# AVM executable targets are named `avmenc`/`avmdec` or `aomenc`/`aomdec` depending on release.
TARGETS="$(ninja -t targets all 2>/dev/null | cut -d: -f1 || true)"
if printf '%s\n' "${TARGETS}" | grep -qx "avmenc" && printf '%s\n' "${TARGETS}" | grep -qx "avmdec"; then
    ninja -j "${CPU_COUNT}" avmenc avmdec
elif printf '%s\n' "${TARGETS}" | grep -qx "aomenc" && printf '%s\n' "${TARGETS}" | grep -qx "aomdec"; then
    ninja -j "${CPU_COUNT}" aomenc aomdec
else
    ninja -j "${CPU_COUNT}"
fi

# AVM builds binaries named `aomenc`/`aomdec` or `avmenc`/`avmdec` depending on release.
find_built_tool() {
    local primary="$1"
    local fallback="$2"
    for cand in "${AVM_BUILD}/${primary}" "${AVM_BUILD}/${fallback}"; do
        if [ -f "${cand}" ] && [ -x "${cand}" ]; then
            echo "${cand}"
            return 0
        fi
    done
    return 1
}

ENC_BIN="$(find_built_tool avmenc aomenc || true)"
DEC_BIN="$(find_built_tool avmdec aomdec || true)"

if [ -z "${ENC_BIN}" ] || [ -z "${DEC_BIN}" ]; then
    echo "ERROR: Built AVM binaries not found in ${AVM_BUILD}" >&2
    exit 1
fi

strip "${ENC_BIN}" || true
strip "${DEC_BIN}" || true
copy_dist_binary "${ENC_BIN}" "${DEST_ENC}"
copy_dist_binary "${DEC_BIN}" "${DEST_DEC}"

verify_linux_elf_deps "${DEST_ENC}"
verify_linux_elf_deps "${DEST_DEC}"

echo "AVM binaries installed to ${DEST_ENC} and ${DEST_DEC}"
mark_complete "${COMPONENT}"
