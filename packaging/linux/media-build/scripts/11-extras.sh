#!/usr/bin/env bash
# Build subtitle & text rendering stack (libpng, FreeType, FriBidi, HarfBuzz, libass)

source "$(dirname "$0")/../config.sh"

COMPONENT="extras"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building subtitle & text rendering libraries..."
cd "${SOURCE_DIR}"

# 1. libpng
if ! pkg-config --exists libpng; then
    echo "  Building libpng ${LIBPNG_VERSION}..."
    if [ ! -d "libpng-${LIBPNG_VERSION}" ]; then
        download_file "https://downloads.sourceforge.net/project/libpng/libpng16/${LIBPNG_VERSION}/libpng-${LIBPNG_VERSION}.tar.xz" \
            "libpng-${LIBPNG_VERSION}.tar.xz"
        tar xf "libpng-${LIBPNG_VERSION}.tar.xz"
    fi
    cd "libpng-${LIBPNG_VERSION}"
    ./configure \
        --prefix="${INSTALL_DIR}" \
        --libdir="${LIB_DIR}" \
        --disable-shared \
        --enable-static \
        --with-pic
    make ${MAKEFLAGS}
    make install
    cd "${SOURCE_DIR}"
fi

# 2. FreeType
if ! pkg-config --exists freetype2; then
    echo "  Building freetype ${FREETYPE_VERSION}..."
    if [ ! -d "freetype-${FREETYPE_VERSION}" ]; then
        download_file "https://download.savannah.gnu.org/releases/freetype/freetype-${FREETYPE_VERSION}.tar.xz" \
            "freetype-${FREETYPE_VERSION}.tar.xz"
        tar xf "freetype-${FREETYPE_VERSION}.tar.xz"
    fi
    cd "freetype-${FREETYPE_VERSION}"
    ./configure \
        --prefix="${INSTALL_DIR}" \
        --libdir="${LIB_DIR}" \
        --disable-shared \
        --enable-static \
        --with-pic \
        --without-harfbuzz \
        --without-bzip2 \
        --without-brotli
    make ${MAKEFLAGS}
    make install
    cd "${SOURCE_DIR}"
fi

# 3. FriBidi
if ! pkg-config --exists "fribidi = ${FRIBIDI_VERSION}"; then
    echo "  Building fribidi ${FRIBIDI_VERSION}..."
    if [ ! -d "fribidi-${FRIBIDI_VERSION}" ]; then
        download_file "https://github.com/fribidi/fribidi/releases/download/v${FRIBIDI_VERSION}/fribidi-${FRIBIDI_VERSION}.tar.xz" \
            "fribidi-${FRIBIDI_VERSION}.tar.xz"
        tar xf "fribidi-${FRIBIDI_VERSION}.tar.xz"
    fi
    rm -rf "${BUILD_DIR}/fribidi-${FRIBIDI_VERSION}"
    meson setup "${BUILD_DIR}/fribidi-${FRIBIDI_VERSION}" "${SOURCE_DIR}/fribidi-${FRIBIDI_VERSION}" \
        --prefix="${INSTALL_DIR}" \
        --libdir=lib \
        --buildtype=release \
        --default-library=static \
        -Ddocs=false \
        -Dbin=false \
        -Dtests=false
    ninja -C "${BUILD_DIR}/fribidi-${FRIBIDI_VERSION}" -j "${CPU_COUNT}"
    ninja -C "${BUILD_DIR}/fribidi-${FRIBIDI_VERSION}" install
fi

# 4. HarfBuzz
if ! pkg-config --exists harfbuzz; then
    echo "  Building harfbuzz ${HARFBUZZ_VERSION}..."
    if [ ! -d "harfbuzz-${HARFBUZZ_VERSION}" ]; then
        download_file "https://github.com/harfbuzz/harfbuzz/releases/download/${HARFBUZZ_VERSION}/harfbuzz-${HARFBUZZ_VERSION}.tar.xz" \
            "harfbuzz-${HARFBUZZ_VERSION}.tar.xz"
        tar xf "harfbuzz-${HARFBUZZ_VERSION}.tar.xz"
    fi
    rm -rf "${BUILD_DIR}/harfbuzz-${HARFBUZZ_VERSION}"
    meson setup "${BUILD_DIR}/harfbuzz-${HARFBUZZ_VERSION}" "${SOURCE_DIR}/harfbuzz-${HARFBUZZ_VERSION}" \
        --prefix="${INSTALL_DIR}" \
        --libdir=lib \
        --buildtype=release \
        --default-library=static \
        -Dglib=disabled \
        -Dgobject=disabled \
        -Dcairo=disabled \
        -Dchafa=disabled \
        -Dpng=disabled \
        -Dicu=disabled \
        -Dgraphite2=disabled \
        -Dfreetype=enabled \
        -Dtests=disabled \
        -Ddocs=disabled \
        -Dutilities=disabled \
        -Dintrospection=disabled \
        -Dsubset=disabled \
        -Draster=disabled \
        -Dvector=disabled \
        -Dgpu=disabled
    ninja -C "${BUILD_DIR}/harfbuzz-${HARFBUZZ_VERSION}" -j "${CPU_COUNT}"
    ninja -C "${BUILD_DIR}/harfbuzz-${HARFBUZZ_VERSION}" install
fi

# 5. libass (enable system fontconfig on Linux so subtitles discover desktop fonts)
if ! pkg-config --exists libass; then
    echo "  Building libass ${LIBASS_VERSION}..."
    if [ ! -d "libass-${LIBASS_VERSION}" ]; then
        download_file "https://github.com/libass/libass/releases/download/${LIBASS_VERSION}/libass-${LIBASS_VERSION}.tar.xz" \
            "libass-${LIBASS_VERSION}.tar.xz"
        tar xf "libass-${LIBASS_VERSION}.tar.xz"
    fi
    FONTCONFIG_OPT="--disable-fontconfig"
    if pkg-config --exists fontconfig; then
        FONTCONFIG_OPT="--enable-fontconfig"
    fi
    cd "libass-${LIBASS_VERSION}"
    ./configure \
        --prefix="${INSTALL_DIR}" \
        --libdir="${LIB_DIR}" \
        --disable-shared \
        --enable-static \
        --with-pic \
        "${FONTCONFIG_OPT}" \
        --disable-libunibreak
    make ${MAKEFLAGS}
    make install
    cd "${SOURCE_DIR}"
fi

mark_complete "${COMPONENT}"
