#!/usr/bin/env bash
# Build whisper.cpp (OpenAI Whisper speech recognition library for FFmpeg af_whisper)

source "$(dirname "$0")/../config.sh"

COMPONENT="whisper"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building whisper.cpp ${WHISPER_VERSION} (portable static CPU)..."
cd "${SOURCE_DIR}"

if [ ! -d "whisper.cpp-${WHISPER_VERSION}" ]; then
    download_file "https://github.com/ggml-org/whisper.cpp/archive/refs/tags/v${WHISPER_VERSION}.tar.gz" \
        "whisper.cpp-${WHISPER_VERSION}.tar.gz"
    tar xf "whisper.cpp-${WHISPER_VERSION}.tar.gz"
fi

mkdir -p "${BUILD_DIR}/whisper.cpp-${WHISPER_VERSION}"
cd "${BUILD_DIR}/whisper.cpp-${WHISPER_VERSION}"

cmake \
    -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="${INSTALL_DIR}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DBUILD_SHARED_LIBS=OFF \
    -DWHISPER_BUILD_TESTS=OFF \
    -DWHISPER_BUILD_EXAMPLES=OFF \
    -DGGML_NATIVE=OFF \
    -DGGML_OPENMP=OFF \
    -DGGML_BLAS=OFF \
    -DGGML_CUDA=OFF \
    -DGGML_VULKAN=OFF \
    "${SOURCE_DIR}/whisper.cpp-${WHISPER_VERSION}"

ninja -j "${CPU_COUNT}"
ninja install

mkdir -p "${LIB_DIR}/pkgconfig"
cat > "${LIB_DIR}/pkgconfig/whisper.pc" << EOF
prefix=${INSTALL_DIR}
exec_prefix=\${prefix}
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: whisper
Description: OpenAI Whisper speech recognition library (whisper.cpp)
Version: ${WHISPER_VERSION}
Libs: -L\${libdir} -lwhisper -lggml -lggml-base -lggml-cpu
Libs.private: -lstdc++ -lm -lpthread
Cflags: -I\${includedir}
EOF

mark_complete "${COMPONENT}"
