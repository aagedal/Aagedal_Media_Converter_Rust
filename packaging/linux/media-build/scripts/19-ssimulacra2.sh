#!/usr/bin/env bash
# Build ssimulacra2_rs (perceptual video quality metric CLI) for self-contained Linux bundling.

source "$(dirname "$0")/../config.sh"

COMPONENT="ssimulacra2_rs-${SSIMULACRA2_VERSION}-linux-${ARCH}"
DEST_BIN="${ARCH_DIST_DIR}/bin/ssimulacra2_rs"

if is_complete "${COMPONENT}" && [ -x "${DEST_BIN}" ]; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: cargo is required to build ssimulacra2_rs" >&2
    exit 1
fi

echo "Building ssimulacra2_rs (${SSIMULACRA2_VERSION}) for Linux (${ARCH})..."
mkdir -p "${BUILD_DIR}" "${ARCH_DIST_DIR}/bin"

INSTALL_ROOT="${BUILD_DIR}/ssimulacra2_rs-root"
rm -rf "${INSTALL_ROOT}"

if [ "${SSIMULACRA2_VERSION}" = "latest" ]; then
    cargo install --locked --root "${INSTALL_ROOT}" ssimulacra2_rs
else
    cargo install --locked --version "${SSIMULACRA2_VERSION}" --root "${INSTALL_ROOT}" ssimulacra2_rs
fi

SRC_BIN="${INSTALL_ROOT}/bin/ssimulacra2_rs"
if [ ! -x "${SRC_BIN}" ]; then
    echo "ERROR: Built ssimulacra2_rs binary not found at ${SRC_BIN}" >&2
    exit 1
fi

strip "${SRC_BIN}" || true
copy_dist_binary "${SRC_BIN}" "${DEST_BIN}"
verify_linux_elf_deps "${DEST_BIN}"
"${DEST_BIN}" --version || true

echo "ssimulacra2_rs installed to ${DEST_BIN}"
mark_complete "${COMPONENT}"
