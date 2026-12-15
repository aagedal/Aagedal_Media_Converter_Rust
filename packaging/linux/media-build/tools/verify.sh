#!/usr/bin/env bash
# Verify built Linux FFmpeg, ffprobe, and libmpv.so.2 artifacts

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/../config.sh"

FFMPEG="${ARCH_DIST_DIR}/bin/ffmpeg"
FFPROBE="${ARCH_DIST_DIR}/bin/ffprobe"
RAW2BMX="${ARCH_DIST_DIR}/bin/raw2bmx"
BMXTRANSWRAP="${ARCH_DIST_DIR}/bin/bmxtranswrap"
MXF2RAW="${ARCH_DIST_DIR}/bin/mxf2raw"
LIBMPV="${ARCH_DIST_DIR}/lib/libmpv.so.2"
SILERO_VAD="${ARCH_DIST_DIR}/models/ggml-silero-v${SILERO_VAD_VERSION}.bin"
RCLONE="${ARCH_DIST_DIR}/bin/rclone"
AVMENC="${ARCH_DIST_DIR}/bin/avmenc"
AVMDEC="${ARCH_DIST_DIR}/bin/avmdec"
SSIMULACRA2="${ARCH_DIST_DIR}/bin/ssimulacra2_rs"
TESSERACT="${ARCH_DIST_DIR}/bin/tesseract"
TESSDATA_ENG="${ARCH_DIST_DIR}/tessdata/eng.traineddata"

echo "=== Verifying Linux (${ARCH}) Media Bundle ==="

for bin in "${FFMPEG}" "${FFPROBE}"; do
    if [ ! -x "${bin}" ]; then
        echo "FAIL: Missing executable ${bin}" >&2
        exit 1
    fi
    echo "Checking $(basename "${bin}"):"
    VER_OUT="$("${bin}" -version)"
    printf '%s\n' "${VER_OUT}" | sed -n '1p'
    verify_linux_elf_deps "${bin}"
    echo "  ldd OK"
done

ENCODERS="$("${FFMPEG}" -hide_banner -encoders)"
FILTERS="$("${FFMPEG}" -hide_banner -filters)"

for enc in \
    libx264 libx265 libvpx-vp9 libaom-av1 libsvtav1 libvvenc \
    prores_ks dnxhd cfhd ffv1 mpeg2video \
    libjxl libwebp libwebp_anim libopenjpeg \
    aac libopus libvorbis libmp3lame flac libtheora; do
    if ! echo "${ENCODERS}" | grep -qE "[[:space:]]${enc}[[:space:]]"; then
        echo "FAIL: Missing expected FFmpeg encoder: ${enc}" >&2
        exit 1
    fi
done
echo "All required software encoders present."

if [ "${ENABLE_NVENC}" = "1" ]; then
    for enc in h264_nvenc hevc_nvenc; do
        if ! echo "${ENCODERS}" | grep -qE "[[:space:]]${enc}[[:space:]]"; then
            echo "FAIL: Missing expected NVENC encoder: ${enc}" >&2
            exit 1
        fi
    done
    echo "NVENC encoders present (h264_nvenc, hevc_nvenc)."
fi

if [ "${ENABLE_VAAPI}" = "1" ] && pkg-config --exists libva libva-drm libdrm; then
    for enc in h264_vaapi hevc_vaapi; do
        if ! echo "${ENCODERS}" | grep -qE "[[:space:]]${enc}[[:space:]]"; then
            echo "FAIL: Missing expected VA-API encoder: ${enc}" >&2
            exit 1
        fi
    done
    echo "VA-API encoders present (h264_vaapi, hevc_vaapi)."
fi

for flt in libvmaf whisper ass loudnorm ebur128 ssim psnr xpsnr lut3d showwavespic silencedetect blackdetect scdet; do
    if ! echo "${FILTERS}" | grep -qE "[[:space:]]${flt}[[:space:]]"; then
        echo "FAIL: Missing expected FFmpeg filter: ${flt}" >&2
        exit 1
    fi
done
echo "All required FFmpeg filters present (libvmaf, whisper, ass, loudnorm, ebur128, ssim, psnr, xpsnr, lut3d, showwavespic, silencedetect, blackdetect, scdet)."

if [ ! -f "${LIBMPV}" ]; then
    echo "FAIL: Missing ${LIBMPV}" >&2
    exit 1
fi
echo "Checking libmpv.so.2:"
verify_linux_elf_deps "${LIBMPV}"
echo "  ldd OK"
for sym in mpv_create mpv_initialize mpv_terminate_destroy mpv_render_context_create mpv_render_context_render mpv_render_context_update mpv_render_context_free; do
    if ! nm -D --defined-only "${LIBMPV}" | awk '{print $3}' | grep -Fxq "${sym}"; then
        echo "FAIL: libmpv.so.2 missing symbol ${sym}" >&2
        exit 1
    fi
done
echo "All required libmpv symbols exported."

for bmx_bin in "${RAW2BMX}" "${BMXTRANSWRAP}" "${MXF2RAW}"; do
    if [ ! -x "${bmx_bin}" ]; then
        echo "FAIL: Missing bmxtools executable ${bmx_bin}" >&2
        exit 1
    fi
    echo "Checking $(basename "${bmx_bin}"):"
    "${bmx_bin}" --version | head -n 1 || true
    verify_linux_elf_deps "${bmx_bin}"
    echo "  ldd OK"
done
echo "All required bmxtools binaries verified (raw2bmx, bmxtranswrap, mxf2raw)."

if [ ! -s "${SILERO_VAD}" ]; then
    echo "FAIL: Missing Silero VAD model ${SILERO_VAD}" >&2
    exit 1
fi
echo "Silero VAD model present: ${SILERO_VAD} ($(stat -c%s "${SILERO_VAD}") bytes)"

for extra_bin in "${RCLONE}" "${AVMENC}" "${AVMDEC}" "${SSIMULACRA2}" "${TESSERACT}"; do
    if [ ! -x "${extra_bin}" ]; then
        echo "FAIL: Missing bundled tool executable ${extra_bin}" >&2
        exit 1
    fi
    echo "Checking $(basename "${extra_bin}"):"
    verify_linux_elf_deps "${extra_bin}"
    echo "  ELF portability OK"
done

if [ ! -s "${TESSDATA_ENG}" ]; then
    echo "FAIL: Missing bundled Tesseract language data ${TESSDATA_ENG}" >&2
    exit 1
fi
TESSDATA_PREFIX="${ARCH_DIST_DIR}/tessdata" "${TESSERACT}" --list-langs | grep -Fxq "eng" || {
    echo "FAIL: Bundled tesseract did not detect bundled eng.traineddata" >&2
    exit 1
}
echo "All Swift-parity helper binaries verified (rclone, avmenc, avmdec, ssimulacra2_rs, tesseract + eng.traineddata)."

echo ""
echo "=== Dynamic Dependencies ==="
echo "--- ffmpeg ---"
ldd "${FFMPEG}"
echo "--- libmpv.so.2 ---"
ldd "${LIBMPV}"
echo "--- bmxtranswrap ---"
ldd "${BMXTRANSWRAP}"
echo ""
echo "PASS: Linux media bundle verified!"
