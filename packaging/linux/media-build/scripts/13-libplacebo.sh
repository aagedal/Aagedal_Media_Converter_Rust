#!/usr/bin/env bash
# Build libplacebo (static library required by libmpv >= 0.37)

source "$(dirname "$0")/../config.sh"

COMPONENT="libplacebo"
if is_complete "${COMPONENT}"; then
    echo "[SKIP] ${COMPONENT} already built"
    exit 0
fi

echo "Building libplacebo ${LIBPLACEBO_VERSION} (static)..."
cd "${SOURCE_DIR}"

LP_SRC="${SOURCE_DIR}/libplacebo-${LIBPLACEBO_VERSION}"
if [ ! -d "${LP_SRC}" ]; then
    git clone --depth 1 --branch "v${LIBPLACEBO_VERSION}" \
        https://github.com/haasn/libplacebo.git "${LP_SRC}"
fi
git -C "${LP_SRC}" submodule update --init --depth 1 3rdparty/fast_float 3rdparty/Vulkan-Headers

LP_BUILD="${BUILD_DIR}/libplacebo-${LIBPLACEBO_VERSION}"
rm -rf "${LP_BUILD}"

meson setup "${LP_BUILD}" "${LP_SRC}" \
    --prefix="${INSTALL_DIR}" \
    --libdir=lib \
    --buildtype=release \
    --default-library=static \
    -Dc_args="${CFLAGS} -I${LP_SRC}/3rdparty/Vulkan-Headers/include" \
    -Ddemos=false \
    -Dtests=false \
    -Dbench=false \
    -Dfuzz=false \
    -Dvulkan=disabled \
    -Dopengl=disabled \
    -Dd3d11=disabled \
    -Dglslang=disabled \
    -Dshaderc=disabled \
    -Dlcms=disabled \
    -Dlibdovi=disabled \
    -Dunwind=disabled \
    -Dxxhash=disabled

ninja -C "${LP_BUILD}" -j "${CPU_COUNT}"
ninja -C "${LP_BUILD}" install

mark_complete "${COMPONENT}"
