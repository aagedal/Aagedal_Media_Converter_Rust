#!/usr/bin/env bash
# Build static Leptonica + Tesseract OCR CLI and bundle English tessdata_fast model
# for self-contained Linux PGS/VOBSUB bitmap subtitle OCR.

source "$(dirname "$0")/../config.sh"

COMPONENT="tesseract-${TESSERACT_VERSION}-leptonica-${LEPTONICA_VERSION}-linux-${ARCH}"
DEST_BIN="${ARCH_DIST_DIR}/bin/tesseract"
DEST_TESSDATA="${ARCH_DIST_DIR}/tessdata/eng.traineddata"

if is_complete "${COMPONENT}" && [ -x "${DEST_BIN}" ] && [ -s "${DEST_TESSDATA}" ]; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building Leptonica ${LEPTONICA_VERSION} + Tesseract ${TESSERACT_VERSION} (static)..."
mkdir -p "${SOURCE_DIR}" "${BUILD_DIR}" "${ARCH_DIST_DIR}/bin" "${ARCH_DIST_DIR}/tessdata"
cd "${SOURCE_DIR}"

# 1. Static Leptonica (uses static libpng built in 11-extras.sh + system zlib; AMC feeds PNG frames)
LEPT_SRC="${SOURCE_DIR}/leptonica-${LEPTONICA_VERSION}"
if [ ! -d "${LEPT_SRC}" ]; then
    download_file \
        "https://github.com/DanBloomberg/leptonica/releases/download/${LEPTONICA_VERSION}/leptonica-${LEPTONICA_VERSION}.tar.gz" \
        "leptonica-${LEPTONICA_VERSION}.tar.gz"
    rm -rf "${LEPT_SRC}.tmp"
    mkdir -p "${LEPT_SRC}.tmp"
    tar xf "leptonica-${LEPTONICA_VERSION}.tar.gz" --strip-components=1 -C "${LEPT_SRC}.tmp"
    mv "${LEPT_SRC}.tmp" "${LEPT_SRC}"
fi

PNG_STATIC_LIB="${LIB_DIR}/libpng.a"
[ -f "${PNG_STATIC_LIB}" ] || PNG_STATIC_LIB="${LIB_DIR}/libpng16.a"

LEPT_BUILD="${BUILD_DIR}/leptonica-${LEPTONICA_VERSION}"
rm -rf "${LEPT_BUILD}"
mkdir -p "${LEPT_BUILD}"
cmake -S "${LEPT_SRC}" -B "${LEPT_BUILD}" \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_PREFIX_PATH="${INSTALL_DIR}" \
    -DCMAKE_FIND_LIBRARY_SUFFIXES=".a" \
    -DPNG_LIBRARY="${PNG_STATIC_LIB}" \
    -DPNG_PNG_INCLUDE_DIR="${INCLUDE_DIR}" \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_PROG=OFF \
    -DSW_BUILD=OFF \
    -DENABLE_ZLIB=ON \
    -DENABLE_PNG=ON \
    -DENABLE_GIF=OFF \
    -DENABLE_JPEG=OFF \
    -DENABLE_TIFF=OFF \
    -DENABLE_WEBP=OFF \
    -DENABLE_OPENJPEG=OFF
ninja -C "${LEPT_BUILD}" -j "${CPU_COUNT}"
ninja -C "${LEPT_BUILD}" install

# 2. Static Tesseract CLI
TESS_SRC="${SOURCE_DIR}/tesseract-${TESSERACT_VERSION}"
if [ ! -d "${TESS_SRC}" ]; then
    download_file \
        "https://github.com/tesseract-ocr/tesseract/archive/refs/tags/${TESSERACT_VERSION}.tar.gz" \
        "tesseract-${TESSERACT_VERSION}.tar.gz"
    tar xf "tesseract-${TESSERACT_VERSION}.tar.gz"
fi

TESS_BUILD="${BUILD_DIR}/tesseract-${TESSERACT_VERSION}"
rm -rf "${TESS_BUILD}"
mkdir -p "${TESS_BUILD}"
cmake -S "${TESS_SRC}" -B "${TESS_BUILD}" \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_PREFIX_PATH="${INSTALL_DIR}" \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_TRAINING_TOOLS=OFF \
    -DDISABLE_CURL=ON \
    -DDISABLE_ARCHIVE=ON \
    -DENABLE_LTO=OFF \
    -DGRAPHICS_DISABLED=ON \
    -DOPENMP_BUILD=OFF \
    -DSW_BUILD=OFF \
    -DCMAKE_EXE_LINKER_FLAGS="${LDFLAGS} -L${LIB_DIR}"
ninja -C "${TESS_BUILD}" -j "${CPU_COUNT}" tesseract

SRC_BIN="${TESS_BUILD}/bin/tesseract"
if [ ! -x "${SRC_BIN}" ]; then
    SRC_BIN="${TESS_BUILD}/tesseract"
fi
if [ ! -x "${SRC_BIN}" ]; then
    echo "ERROR: Built tesseract binary not found in ${TESS_BUILD}" >&2
    exit 1
fi

strip "${SRC_BIN}" || true
copy_dist_binary "${SRC_BIN}" "${DEST_BIN}"
verify_linux_elf_deps "${DEST_BIN}"

# 3. Bundle English tessdata_fast traineddata model so OCR works out of the box
SRC_ENG="${SOURCE_DIR}/eng.traineddata"
download_file \
    "https://github.com/tesseract-ocr/tessdata_fast/raw/main/eng.traineddata" \
    "${SRC_ENG}"
install -m644 "${SRC_ENG}" "${DEST_TESSDATA}"

TESS_VER_OUT="$(TESSDATA_PREFIX="${ARCH_DIST_DIR}/tessdata" "${DEST_BIN}" --version)"
printf '%s\n' "${TESS_VER_OUT}" | sed -n '1p'
TESSDATA_PREFIX="${ARCH_DIST_DIR}/tessdata" "${DEST_BIN}" --list-langs

echo "Tesseract + eng.traineddata installed to ${DEST_BIN} and ${DEST_TESSDATA}"
mark_complete "${COMPONENT}"
