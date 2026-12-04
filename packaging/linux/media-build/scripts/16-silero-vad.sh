#!/usr/bin/env bash
# Download and bundle the Silero VAD GGML model for FFmpeg af_whisper and whisper-cli.

source "$(dirname "$0")/../config.sh"

COMPONENT="silero-vad-${SILERO_VAD_VERSION}"
MODEL_FILE="ggml-silero-v${SILERO_VAD_VERSION}.bin"
DEST_FILE="${ARCH_DIST_DIR}/models/${MODEL_FILE}"

if is_complete "${COMPONENT}" && [ -s "${DEST_FILE}" ]; then
    echo "[SKIP] ${COMPONENT} already bundled"
    exit 0
fi

echo "Bundling Silero VAD model ${MODEL_FILE}..."
mkdir -p "${SOURCE_DIR}" "${ARCH_DIST_DIR}/models"

SRC_MODEL="${SOURCE_DIR}/${MODEL_FILE}"
download_file \
    "https://huggingface.co/ggml-org/whisper-vad/resolve/main/${MODEL_FILE}" \
    "${SRC_MODEL}"

# Sanity-check file size (> 100 KB) and GGML magic header
FILE_SIZE="$(stat -c%s "${SRC_MODEL}")"
if [ "${FILE_SIZE}" -lt 100000 ]; then
    echo "ERROR: Downloaded Silero VAD model looks too small (${FILE_SIZE} bytes)" >&2
    rm -f "${SRC_MODEL}"
    exit 1
fi

install -m644 "${SRC_MODEL}" "${DEST_FILE}"
echo "Installed Silero VAD model: ${DEST_FILE} (${FILE_SIZE} bytes)"
mark_complete "${COMPONENT}"
