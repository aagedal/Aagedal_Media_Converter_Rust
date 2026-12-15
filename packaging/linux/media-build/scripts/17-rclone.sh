#!/usr/bin/env bash
# Fetch and verify the official static Linux rclone binary for self-contained bundling.

source "$(dirname "$0")/../config.sh"

COMPONENT="rclone-${RCLONE_VERSION}-linux-${ARCH}"
DEST_BIN="${ARCH_DIST_DIR}/bin/rclone"

if is_complete "${COMPONENT}" && [ -x "${DEST_BIN}" ]; then
    echo "[SKIP] ${COMPONENT} already bundled"
    exit 0
fi

case "${ARCH}" in
    x86_64) RCLONE_ARCH="amd64" ;;
    aarch64) RCLONE_ARCH="arm64" ;;
    *)
        echo "ERROR: Unsupported architecture for rclone: ${ARCH}" >&2
        exit 1
        ;;
esac

echo "Bundling rclone v${RCLONE_VERSION} (Linux ${RCLONE_ARCH})..."
mkdir -p "${SOURCE_DIR}" "${BUILD_DIR}" "${ARCH_DIST_DIR}/bin"

ZIP_NAME="rclone-v${RCLONE_VERSION}-linux-${RCLONE_ARCH}.zip"
ZIP_PATH="${SOURCE_DIR}/${ZIP_NAME}"
download_file \
    "https://downloads.rclone.org/v${RCLONE_VERSION}/${ZIP_NAME}" \
    "${ZIP_PATH}"

EXTRACT_DIR="${BUILD_DIR}/rclone-${RCLONE_VERSION}-${RCLONE_ARCH}"
rm -rf "${EXTRACT_DIR}"
mkdir -p "${EXTRACT_DIR}"

if command -v unzip >/dev/null 2>&1; then
    unzip -qo "${ZIP_PATH}" -d "${EXTRACT_DIR}"
else
    python3 -m zipfile -e "${ZIP_PATH}" "${EXTRACT_DIR}"
fi

SRC_BIN="$(find "${EXTRACT_DIR}" -maxdepth 2 -type f -name rclone -print -quit)"
if [ -z "${SRC_BIN}" ] || [ ! -f "${SRC_BIN}" ]; then
    echo "ERROR: Could not find rclone binary inside ${ZIP_PATH}" >&2
    exit 1
fi

copy_dist_binary "${SRC_BIN}" "${DEST_BIN}"
# rclone is a statically linked Go binary; verify no unexpected DT_NEEDED entries exist.
verify_linux_elf_deps "${DEST_BIN}"
RCLONE_VER_OUT="$("${DEST_BIN}" --version)"
printf '%s\n' "${RCLONE_VER_OUT}" | sed -n '1p'

echo "rclone installed to ${DEST_BIN}"
mark_complete "${COMPONENT}"
