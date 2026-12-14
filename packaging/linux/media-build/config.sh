#!/usr/bin/env bash

# Linux FFmpeg + libmpv Custom Build Configuration
# Adapted from https://github.com/aagedal/ffmpeg-apple-silicon for Linux (x86_64 / aarch64)

set -euo pipefail

if [ "$(uname -s)" != "Linux" ]; then
    echo "ERROR: This build system is for Linux hosts only (detected: $(uname -s))" >&2
    exit 1
fi

# Resolve workspace root to the directory containing this config.sh
CONFIG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export WORKSPACE="${WORKSPACE:-${CONFIG_DIR}}"
export BUILD_DIR="${WORKSPACE}/build"
export SOURCE_DIR="${WORKSPACE}/sources"
export INSTALL_DIR="${WORKSPACE}/compiled"
export BIN_DIR="${INSTALL_DIR}/bin"
export LIB_DIR="${INSTALL_DIR}/lib"
export INCLUDE_DIR="${INSTALL_DIR}/include"
export SYS_PKGCONFIG_DIR="${BUILD_DIR}/sys-pkgconfig"
export TOOLS_VENV="${WORKSPACE}/.tools-venv"

# Final distributable artifacts land in dist/<arch>/{bin,lib}/
# Avoid exporting DIST_DIR: libvpx uses DIST_DIR internally.
export OUTPUT_DIR="${WORKSPACE}/dist"

mkdir -p \
    "${BUILD_DIR}" \
    "${SOURCE_DIR}" \
    "${INSTALL_DIR}" \
    "${BIN_DIR}" \
    "${LIB_DIR}" \
    "${LIB_DIR}/pkgconfig" \
    "${INCLUDE_DIR}" \
    "${SYS_PKGCONFIG_DIR}"

# Architecture detection
HOST_ARCH="$(uname -m)"
case "${HOST_ARCH}" in
    x86_64|amd64)
        export ARCH="x86_64"
        export FFMPEG_ARCH="x86_64"
        export VPX_TARGET="x86_64-linux-gcc"
        ;;
    aarch64|arm64)
        export ARCH="aarch64"
        export FFMPEG_ARCH="aarch64"
        export VPX_TARGET="arm64-linux-gcc"
        ;;
    *)
        echo "ERROR: Unsupported Linux architecture: ${HOST_ARCH}" >&2
        exit 1
        ;;
esac

export ARCH_DIST_DIR="${OUTPUT_DIR}/${ARCH}"

# Parallelism
CPU_COUNT="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)"
export CPU_COUNT
export MAKEFLAGS="${MAKEFLAGS:--j${CPU_COUNT}}"

# Bootstrap cmake / meson / ninja / jinja2 in an isolated local venv if missing
ensure_build_tools() {
    local need_bootstrap=0
    local tool
    for tool in cmake meson ninja; do
        if ! command -v "${tool}" >/dev/null 2>&1 && [ ! -x "${TOOLS_VENV}/bin/${tool}" ]; then
            need_bootstrap=1
        fi
    done

    # libplacebo uses python jinja2 (or glad/python) during codegen
    local py_check="${TOOLS_VENV}/bin/python3"
    if [ ! -x "${py_check}" ]; then
        py_check="python3"
    fi
    if ! "${py_check}" -c "import jinja2" >/dev/null 2>&1; then
        need_bootstrap=1
    fi

    if [ "${need_bootstrap}" -eq 1 ]; then
        echo "Bootstrapping build tools (cmake, meson, ninja, jinja2) into ${TOOLS_VENV}..."
        if command -v uv >/dev/null 2>&1; then
            if [ ! -x "${TOOLS_VENV}/bin/python3" ]; then
                uv venv "${TOOLS_VENV}"
            fi
            uv pip install --python "${TOOLS_VENV}/bin/python3" cmake meson ninja jinja2
        else
            if [ ! -x "${TOOLS_VENV}/bin/python3" ]; then
                python3 -m venv "${TOOLS_VENV}"
            fi
            "${TOOLS_VENV}/bin/pip" install --upgrade cmake meson ninja jinja2
        fi
    fi

    if [ -d "${TOOLS_VENV}/bin" ]; then
        export PATH="${TOOLS_VENV}/bin:${PATH}"
    fi
}

ensure_build_tools
export PATH="${BIN_DIR}:${PATH}"

# Expose ONLY explicitly whitelisted host Linux OS/desktop pkg-config files
# so FFmpeg and libmpv never silently link host media/codec libraries.
refresh_sys_pkgconfig() {
    rm -f "${SYS_PKGCONFIG_DIR}"/*.pc 2>/dev/null || true
    local sys_dirs=(
        /usr/lib/pkgconfig
        /usr/lib64/pkgconfig
        /usr/share/pkgconfig
        /usr/lib/x86_64-linux-gnu/pkgconfig
        /usr/lib/aarch64-linux-gnu/pkgconfig
    )
    local allowlist=(
        zlib
        expat
        uuid
        fontconfig
        libva
        libva-drm
        libdrm
        alsa
        libpulse
        libpipewire-0.3
        libspa-0.2
    )
    local name dir candidate
    for name in "${allowlist[@]}"; do
        for dir in "${sys_dirs[@]}"; do
            candidate="${dir}/${name}.pc"
            if [ -f "${candidate}" ]; then
                ln -sf "${candidate}" "${SYS_PKGCONFIG_DIR}/${name}.pc"
                break
            fi
        done
    done
}

refresh_sys_pkgconfig

# Portable Linux compiler/linker flags (no -march=native so binaries run on all CPUs of the arch)
export CC="${CC:-gcc}"
export CXX="${CXX:-g++}"
export CFLAGS="-I${INCLUDE_DIR} -O3 -fPIC"
export CXXFLAGS="-I${INCLUDE_DIR} -O3 -fPIC"
export LDFLAGS="-L${LIB_DIR}"
export PKG_CONFIG_PATH="${LIB_DIR}/pkgconfig:${SYS_PKGCONFIG_DIR}"
export PKG_CONFIG_LIBDIR="${LIB_DIR}/pkgconfig:${SYS_PKGCONFIG_DIR}"
export CMAKE_PREFIX_PATH="${INSTALL_DIR}"

# Clean up libtool .la files and -uninstalled.pc files that can confuse static linking
find "${LIB_DIR}" -name "*.la" -delete 2>/dev/null || true
find "${LIB_DIR}/pkgconfig" -name "*-uninstalled.pc" -delete 2>/dev/null || true

# Feature toggles (override via environment if needed)
export ENABLE_VAAPI="${ENABLE_VAAPI:-1}"
export ENABLE_NVENC="${ENABLE_NVENC:-1}"
export ENABLE_MPV_CLI="${ENABLE_MPV_CLI:-0}"

# Pinned library versions (synced with aagedal/ffmpeg-apple-silicon + Linux media stack)
export NASM_VERSION="3.02"
export X264_VERSION="stable"
export X265_VERSION="4.2"
export LIBVPX_VERSION="1.17.0"
export LIBAOM_VERSION="3.15.3"
export SVT_AV1_VERSION="4.3.0"
export VVENC_VERSION="1.14.0"
export VVDEC_VERSION="3.2.1"
export LIBJXL_VERSION="0.13.0"
export OPUS_VERSION="1.6.1"
export VORBIS_VERSION="1.3.7"
export OGG_VERSION="1.3.6"
export LAME_VERSION="4.0"
export LIBASS_VERSION="0.17.5"
export FREETYPE_VERSION="2.15.0"
export FRIBIDI_VERSION="1.0.18"
export HARFBUZZ_VERSION="15.1.0"
export LIBPNG_VERSION="1.6.59"
export BROTLI_VERSION="1.2.1"
export HIGHWAY_VERSION="1.4.0"
export LIBWEBP_VERSION="1.6.0"
export FLAC_VERSION="1.5.0"
export THEORA_VERSION="1.2.0"
export WHISPER_VERSION="1.9.5"
export OPENJPEG_VERSION="2.5.4"
export VMAF_VERSION="3.2.1"
export NV_CODEC_HEADERS_VERSION="n13.1.15.0"
export FFMPEG_VERSION="9.1"
export LIBPLACEBO_VERSION="7.387.0"
export MPV_VERSION="0.42.0"
export BMX_VERSION="1.6"
export SILERO_VAD_VERSION="6.2.0"
export RCLONE_VERSION="1.76.1"
export AVM_VERSION="research-v15.0.0"
export SSIMULACRA2_VERSION="latest"
export LEPTONICA_VERSION="1.87.0"
export TESSERACT_VERSION="5.5.5"

# Progress tracking
export PROGRESS_FILE="${PROGRESS_FILE:-${WORKSPACE}/.build-progress}"
export BUILD_CONFIGURATION_ID="${ARCH}|${NASM_VERSION}|${X264_VERSION}|${X265_VERSION}|${LIBVPX_VERSION}|${LIBAOM_VERSION}|${SVT_AV1_VERSION}|${VVENC_VERSION}|${LIBJXL_VERSION}|${OPUS_VERSION}|${VORBIS_VERSION}|${OGG_VERSION}|${LAME_VERSION}|${LIBASS_VERSION}|${FREETYPE_VERSION}|${FRIBIDI_VERSION}|${HARFBUZZ_VERSION}|${LIBPNG_VERSION}|${BROTLI_VERSION}|${HIGHWAY_VERSION}|${LIBWEBP_VERSION}|${FLAC_VERSION}|${THEORA_VERSION}|${WHISPER_VERSION}|${OPENJPEG_VERSION}|${VMAF_VERSION}|${NV_CODEC_HEADERS_VERSION}|${FFMPEG_VERSION}|${LIBPLACEBO_VERSION}|${MPV_VERSION}|${BMX_VERSION}|${SILERO_VAD_VERSION}|${RCLONE_VERSION}|${AVM_VERSION}|${LEPTONICA_VERSION}|${TESSERACT_VERSION}|vaapi=${ENABLE_VAAPI}|nvenc=${ENABLE_NVENC}"
export BUILD_CONFIGURATION_HEADER="# versions: ${BUILD_CONFIGURATION_ID}"

progress_matches_configuration() {
    [ -f "${PROGRESS_FILE}" ] && grep -Fqx "${BUILD_CONFIGURATION_HEADER}" "${PROGRESS_FILE}"
}

download_file() {
    local url="$1"
    local output="$2"
    local partial="${output}.part"

    if [ -f "${output}" ] && [ -s "${output}" ]; then
        return 0
    fi

    echo "  Downloading ${url}..."
    if ! curl --fail --location --retry 3 --retry-all-errors \
        --connect-timeout 30 --output "${partial}" "${url}"; then
        rm -f "${partial}"
        return 1
    fi
    mv "${partial}" "${output}"
}

ffmpeg_component_name() {
    local common_id whisper_id
    common_id="$(cat \
        "${WORKSPACE}/scripts/ffmpeg/libopenjpegenc-max-size.patch" \
        "${WORKSPACE}/scripts/ffmpeg/libopenjpegenc-imf.patch" \
        "${WORKSPACE}/scripts/ffmpeg/movenc-h264-fiel.patch" \
        | sha256sum | cut -d ' ' -f1)"
    whisper_id="$(cat \
        "${WORKSPACE}/scripts/ffmpeg/af_whisper-canonical-json.patch" \
        "${WORKSPACE}/scripts/ffmpeg/af_whisper-word-details.patch" \
        | sha256sum | cut -d ' ' -f1)"
    echo "ffmpeg-linux-${ARCH}-${common_id}-${whisper_id}"
}

copy_dist_binary() {
    local source="$1"
    local target="$2"
    local temporary
    mkdir -p "$(dirname "${target}")"
    temporary="$(mktemp "${target}.XXXXXX")"
    cp "${source}" "${temporary}"
    chmod +x "${temporary}"
    mv -f "${temporary}" "${target}"
}

# Ensure a built ELF binary/shared-object only has whitelisted direct DT_NEEDED entries
# and NEVER links libraries from the build prefix or has unresolved symbols.
verify_linux_elf_deps() {
    local target="$1"
    local allowed_regex='^(ld-linux|libc\.so|libm\.so|libmvec\.so|libpthread\.so|libdl\.so|librt\.so|libstdc\+\+\.so|libgcc_s\.so|libz\.so|libfontconfig\.so|libexpat\.so|libuuid\.so|libva\.so|libva-drm\.so|libdrm\.so|libasound\.so|libpulse\.so|libpipewire-0\.3\.so|libatomic\.so)'
    local bad=()
    local line lib

    # 1. Check direct DT_NEEDED entries against the strict allowlist
    local has_dynamic=0
    while IFS= read -r lib; do
        [ -n "${lib}" ] || continue
        has_dynamic=1
        if ! [[ "${lib}" =~ ${allowed_regex} ]]; then
            bad+=("unexpected DT_NEEDED: ${lib}")
        fi
    done < <(readelf -d "${target}" 2>/dev/null | sed -n 's/.*(NEEDED).*Shared library: \[\(.*\)\]/\1/p')

    # 2. Check resolved ldd output for missing libraries or build-prefix leaks (skip for static ELF)
    if [ "${has_dynamic}" -eq 1 ]; then
        while IFS= read -r line; do
            if [[ "${line}" == *"not found"* ]]; then
                bad+=("unresolved: ${line}")
            elif [[ "${line}" == *"${INSTALL_DIR}"* ]]; then
                bad+=("build-prefix leak: ${line}")
            fi
        done < <(ldd "${target}" 2>&1 || true)
    fi

    if [ "${#bad[@]}" -gt 0 ]; then
        echo "ERROR: ${target} failed ELF portability check:" >&2
        printf '  %s\n' "${bad[@]}" >&2
        return 1
    fi
}

mark_complete() {
    local component="$1"
    if ! progress_matches_configuration; then
        echo "${BUILD_CONFIGURATION_HEADER}" > "${PROGRESS_FILE}"
    fi
    if ! grep -Fqx "${component}" "${PROGRESS_FILE}"; then
        echo "${component}" >> "${PROGRESS_FILE}"
    fi
    echo "[✓] ${component} completed"
}

is_complete() {
    local component="$1"
    if progress_matches_configuration; then
        grep -Fqx "${component}" "${PROGRESS_FILE}" 2>/dev/null
        return $?
    fi
    return 1
}

write_dist_readme() {
    local out_dir="$1"
    local bin="${out_dir}/bin/ffmpeg"
    local probe="${out_dir}/bin/ffprobe"
    local mpv_lib="${out_dir}/lib/libmpv.so.2"
    local bmx_transwrap="${out_dir}/bin/bmxtranswrap"
    local silero_vad="${out_dir}/models/ggml-silero-v${SILERO_VAD_VERSION}.bin"
    local conf

    [ -x "${bin}" ] || return 0
    conf="$("${bin}" -buildconf 2>/dev/null || true)"

    {
        echo "# Aagedal Media Converter — Linux (${ARCH}) Media Bundle"
        echo ""
        echo "- Built: $(date '+%Y-%m-%d %H:%M %Z') on $(uname -srm)"
        echo "- FFmpeg: ${FFMPEG_VERSION} (static codec stack + Aagedal patches)"
        echo "- libmpv: ${MPV_VERSION} (linked statically against FFmpeg ${FFMPEG_VERSION}, libplacebo ${LIBPLACEBO_VERSION}, libass ${LIBASS_VERSION})"
        echo "- bmxtools: ${BMX_VERSION} (\`raw2bmx\`, \`bmxtranswrap\`, \`mxf2raw\` — static libMXF / libMXF++ / uriparser / expat)"
        echo "- Silero VAD: v${SILERO_VAD_VERSION} (\`models/ggml-silero-v${SILERO_VAD_VERSION}.bin\`)"
        echo "- rclone: v${RCLONE_VERSION} (static Go binary for SFTP/FTP/SMB/S3/WebDAV delivery)"
        echo "- AOM AVM: ${AVM_VERSION} (\`avmenc\`, \`avmdec\` for experimental AV2 encoding)"
        echo "- ssimulacra2_rs: ${SSIMULACRA2_VERSION} (perceptual quality analytics)"
        echo "- Tesseract OCR: ${TESSERACT_VERSION} + Leptonica ${LEPTONICA_VERSION} + \`tessdata/eng.traineddata\`"
        echo "- Auto-downloaded at runtime: \`yt-dlp\` & \`deno\` (stored in user data dir so updates work in AppImage/Flatpak)"
        echo "- License: GPL version 3 or later (no nonfree components)"
        echo ""
        echo "## Artifacts"
        echo ""
        echo "- \`bin/ffmpeg\`"
        echo "- \`bin/ffprobe\`"
        if [ -x "${bmx_transwrap}" ]; then
            echo "- \`bin/raw2bmx\`"
            echo "- \`bin/bmxtranswrap\`"
            echo "- \`bin/mxf2raw\`"
        fi
        for extra_tool in rclone avmenc avmdec ssimulacra2_rs tesseract; do
            if [ -x "${out_dir}/bin/${extra_tool}" ]; then
                echo "- \`bin/${extra_tool}\`"
            fi
        done
        if [ -f "${mpv_lib}" ]; then
            echo "- \`lib/libmpv.so.2\`"
        fi
        if [ -f "${silero_vad}" ]; then
            echo "- \`models/ggml-silero-v${SILERO_VAD_VERSION}.bin\`"
        fi
        if [ -f "${out_dir}/tessdata/eng.traineddata" ]; then
            echo "- \`tessdata/eng.traineddata\`"
        fi
        echo ""
        echo "## External libraries"
        echo ""
        echo "- x264 (${X264_VERSION}), x265 (${X265_VERSION}, 8/10/12-bit), libvpx (${LIBVPX_VERSION})"
        echo "- libaom (${LIBAOM_VERSION}), SVT-AV1 (${SVT_AV1_VERSION}), VVenC (${VVENC_VERSION})"
        echo "- libjxl (${LIBJXL_VERSION}), libwebp (${LIBWEBP_VERSION}), OpenJPEG (${OPENJPEG_VERSION})"
        echo "- Opus (${OPUS_VERSION}), Vorbis (${VORBIS_VERSION}), Ogg (${OGG_VERSION}), LAME (${LAME_VERSION}), FLAC (${FLAC_VERSION}), Theora (${THEORA_VERSION})"
        echo "- libass (${LIBASS_VERSION}), FreeType (${FREETYPE_VERSION}), HarfBuzz (${HARFBUZZ_VERSION}), FriBidi (${FRIBIDI_VERSION})"
        echo "- whisper.cpp (${WHISPER_VERSION}), libvmaf (${VMAF_VERSION}), nv-codec-headers (${NV_CODEC_HEADERS_VERSION})"
        echo "- libplacebo (${LIBPLACEBO_VERSION}), mpv (${MPV_VERSION}), bmx (${BMX_VERSION})"
        echo ""
        echo "## Dynamic library dependencies (\`ldd\`)"
        echo ""
        echo '```'
        echo "=== bin/ffmpeg ==="
        ldd "${bin}"
        if [ -f "${mpv_lib}" ]; then
            echo ""
            echo "=== lib/libmpv.so.2 ==="
            ldd "${mpv_lib}"
        fi
        if [ -x "${bmx_transwrap}" ]; then
            echo ""
            echo "=== bin/bmxtranswrap ==="
            ldd "${bmx_transwrap}"
        fi
        echo '```'
        echo ""
        echo "## FFmpeg configure flags"
        echo ""
        echo '```'
        echo "${conf}"
        echo '```'
    } > "${out_dir}/README.md"
}
