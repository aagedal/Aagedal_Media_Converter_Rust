#!/usr/bin/env bash
# Build audio codecs (libogg, libvorbis, Opus, LAME MP3)

source "$(dirname "$0")/../config.sh"

COMPONENT="audio-codecs"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building audio codecs..."
cd "${SOURCE_DIR}"

# 1. libogg
if ! pkg-config --exists ogg; then
    echo "  Building libogg ${OGG_VERSION}..."
    if [ ! -d "libogg-${OGG_VERSION}" ]; then
        download_file "https://downloads.xiph.org/releases/ogg/libogg-${OGG_VERSION}.tar.gz" \
            "libogg-${OGG_VERSION}.tar.gz"
        tar xf "libogg-${OGG_VERSION}.tar.gz"
    fi
    cd "libogg-${OGG_VERSION}"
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

# 2. libvorbis
if ! pkg-config --exists vorbis; then
    echo "  Building libvorbis ${VORBIS_VERSION}..."
    if [ ! -d "libvorbis-${VORBIS_VERSION}" ]; then
        download_file "https://downloads.xiph.org/releases/vorbis/libvorbis-${VORBIS_VERSION}.tar.gz" \
            "libvorbis-${VORBIS_VERSION}.tar.gz"
        tar xf "libvorbis-${VORBIS_VERSION}.tar.gz"
    fi
    cd "libvorbis-${VORBIS_VERSION}"
    ./configure \
        --prefix="${INSTALL_DIR}" \
        --libdir="${LIB_DIR}" \
        --disable-shared \
        --enable-static \
        --with-pic \
        --disable-oggtest \
        --disable-dependency-tracking
    make ${MAKEFLAGS}
    make install
    cd "${SOURCE_DIR}"
fi

# 3. Opus
if ! pkg-config --exists opus; then
    echo "  Building opus ${OPUS_VERSION}..."
    if [ ! -d "opus-${OPUS_VERSION}" ]; then
        download_file "https://downloads.xiph.org/releases/opus/opus-${OPUS_VERSION}.tar.gz" \
            "opus-${OPUS_VERSION}.tar.gz"
        tar xf "opus-${OPUS_VERSION}.tar.gz"
    fi
    cd "opus-${OPUS_VERSION}"
    ./configure \
        --prefix="${INSTALL_DIR}" \
        --libdir="${LIB_DIR}" \
        --disable-shared \
        --enable-static \
        --with-pic \
        --disable-doc \
        --disable-extra-programs
    make ${MAKEFLAGS}
    make install
    cd "${SOURCE_DIR}"
fi

# 4. LAME MP3
if [ ! -f "${LIB_DIR}/libmp3lame.a" ]; then
    echo "  Building LAME ${LAME_VERSION}..."
    if [ ! -d "lame-${LAME_VERSION}" ]; then
        download_file "https://downloads.sourceforge.net/project/lame/lame/${LAME_VERSION}/lame-${LAME_VERSION}.tar.gz" \
            "lame-${LAME_VERSION}.tar.gz"
        tar xf "lame-${LAME_VERSION}.tar.gz"
    fi
    cd "lame-${LAME_VERSION}"
    CFLAGS="${CFLAGS} -std=gnu17" ./configure \
        --prefix="${INSTALL_DIR}" \
        --libdir="${LIB_DIR}" \
        --disable-shared \
        --enable-static \
        --with-pic \
        --disable-decoder \
        --disable-frontend
    make ${MAKEFLAGS}
    make install
    cd "${SOURCE_DIR}"
fi

mark_complete "${COMPONENT}"
