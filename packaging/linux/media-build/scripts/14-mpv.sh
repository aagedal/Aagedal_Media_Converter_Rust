#!/usr/bin/env bash
# Build self-contained libmpv.so.2 for Linux linked statically against our FFmpeg 9.1,
# libplacebo, and libass (zero runtime dependency on host distro FFmpeg/codec packages)

source "$(dirname "$0")/../config.sh"

COMPONENT="mpv-${MPV_VERSION}-linux-${ARCH}"
OUT_LIB_DIR="${ARCH_DIST_DIR}/lib"
OUT_BIN_DIR="${ARCH_DIST_DIR}/bin"

if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    if [ -f "${OUT_LIB_DIR}/libmpv.so.2" ]; then
        exit 0
    fi
    echo "libmpv.so.2 missing in dist; rebuilding..."
fi

echo "Building libmpv ${MPV_VERSION} for Linux (${ARCH})..."
cd "${SOURCE_DIR}"

MPV_SRC="${SOURCE_DIR}/mpv-${MPV_VERSION}"
if [ ! -d "${MPV_SRC}" ]; then
    download_file "https://github.com/mpv-player/mpv/archive/refs/tags/v${MPV_VERSION}.tar.gz" \
        "mpv-${MPV_VERSION}.tar.gz"
    tar xf "mpv-${MPV_VERSION}.tar.gz"
fi

MPV_BUILD="${BUILD_DIR}/mpv-${MPV_VERSION}"
rm -rf "${MPV_BUILD}"

CPLAYER_OPT="false"
if [ "${ENABLE_MPV_CLI}" = "1" ]; then
    CPLAYER_OPT="true"
fi

# Note: -Wl,-Bsymbolic resolves internal references to our statically linked FFmpeg/codec libs
# and -Wl,--exclude-libs,ALL keeps all static archive symbols private so libmpv.so.2 only
# exports the clean libmpv C API.
meson setup "${MPV_BUILD}" "${MPV_SRC}" \
    --prefix="${INSTALL_DIR}" \
    --libdir=lib \
    --buildtype=release \
    --prefer-static \
    -Dgpl=true \
    -Dlibmpv=true \
    -Dcplayer="${CPLAYER_OPT}" \
    -Dtests=false \
    -Dmanpage-build=disabled \
    -Dhtml-build=disabled \
    -Dpdf-build=disabled \
    -Dcplugins=disabled \
    -Dlua=disabled \
    -Djavascript=disabled \
    -Duchardet=disabled \
    -Drubberband=disabled \
    -Dlcms2=disabled \
    -Dlibarchive=disabled \
    -Dlibbluray=disabled \
    -Dlibcurl=disabled \
    -Ddvdnav=disabled \
    -Dcdda=disabled \
    -Ddvbin=disabled \
    -Ddvda=disabled \
    -Dzimg=disabled \
    -Dvapoursynth=disabled \
    -Dsubrandr=disabled \
    -Djpeg=disabled \
    -Dlibavdevice=disabled \
    -Dx11=disabled \
    -Dwayland=disabled \
    -Dgl=disabled \
    -Dvulkan=disabled \
    -Degl=disabled \
    -Dgbm=disabled \
    -Dvdpau=disabled \
    -Dshaderc=disabled \
    -Dspirv-cross=disabled \
    -Dsixel=disabled \
    -Dxv=disabled \
    -Ddmabuf-wayland=disabled \
    -Dvaapi=disabled \
    -Ddrm=disabled \
    -Dcuda-hwaccel=disabled \
    -Dcuda-interop=disabled \
    -Djack=disabled \
    -Dopenal=disabled \
    -Dsdl2-audio=disabled \
    -Dsdl2-gamepad=disabled \
    -Dsdl2-video=disabled \
    -Dsndio=disabled \
    -Dalsa=auto \
    -Dpulse=auto \
    -Dpipewire=auto \
    -Dc_args="${CFLAGS}" \
    -Dc_link_args="${LDFLAGS} -Wl,-Bsymbolic -Wl,--exclude-libs,ALL"

ninja -C "${MPV_BUILD}" -j "${CPU_COUNT}"
ninja -C "${MPV_BUILD}" install

# Find the concrete SONAME binary and install as libmpv.so.2 + libmpv.so symlink
REAL_LIBMPV="$(readlink -f "${LIB_DIR}/libmpv.so.2")"
if [ ! -f "${REAL_LIBMPV}" ]; then
    echo "ERROR: Expected libmpv.so.2 in ${LIB_DIR}" >&2
    exit 1
fi

mkdir -p "${OUT_LIB_DIR}"
copy_dist_binary "${REAL_LIBMPV}" "${OUT_LIB_DIR}/libmpv.so.2"
strip --strip-unneeded "${OUT_LIBMPV:-${OUT_LIB_DIR}/libmpv.so.2}"
ln -sf libmpv.so.2 "${OUT_LIB_DIR}/libmpv.so"

if [ "${ENABLE_MPV_CLI}" = "1" ] && [ -x "${BIN_DIR}/mpv" ]; then
    mkdir -p "${OUT_BIN_DIR}"
    copy_dist_binary "${BIN_DIR}/mpv" "${OUT_BIN_DIR}/mpv"
    verify_linux_elf_deps "${OUT_BIN_DIR}/mpv"
fi

# Verify exported API symbols and portable ELF dependencies
verify_linux_elf_deps "${OUT_LIB_DIR}/libmpv.so.2"
for sym in mpv_create mpv_initialize mpv_render_context_create mpv_render_context_render; do
    if ! nm -D --defined-only "${OUT_LIB_DIR}/libmpv.so.2" | awk '{print $3}' | grep -Fxq "${sym}"; then
        echo "ERROR: libmpv.so.2 is missing exported symbol: ${sym}" >&2
        exit 1
    fi
done

echo "libmpv.so.2 installed to ${OUT_LIB_DIR}/libmpv.so.2"
mark_complete "${COMPONENT}"
