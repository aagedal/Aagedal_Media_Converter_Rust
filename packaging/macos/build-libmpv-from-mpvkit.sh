#!/usr/bin/env bash
# Build a self-contained macOS libmpv.2.dylib from Truls Aagedal's custom MPVKit-GPL
# release (https://github.com/aagedal/MPVKit, tag aagedal-1.1.0-n9.0.2-mpv0.42.1).
#
# Links the prebuilt macOS arm64 static xcframework archives into a single dynamic
# library exporting only the public libmpv C API (`_mpv_*`), with zero Homebrew
# dependencies (links only macOS system frameworks and /usr/lib).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CACHE_DIR="${AMC_MPVKIT_CACHE_DIR:-${SCRIPT_DIR}/mpvkit-cache}"
EXTRACT_DIR="${CACHE_DIR}/extracted"
OUT_DIR="${AMC_LIBMPV_OUT_DIR:-${SCRIPT_DIR}/dist/lib}"
OUT_DYLIB="${OUT_DIR}/libmpv.2.dylib"

mkdir -p "${CACHE_DIR}/zips" "${EXTRACT_DIR}" "${OUT_DIR}"

# Pinned MPVKit-GPL binaryTargets from https://github.com/aagedal/MPVKit/blob/main/Package.swift
# Format: "name|sha256|url"
TARGETS=(
  "Libmpv-GPL|3c419acb0f864122a06d03fcd80fe3213742045fb3c3f17ce3cc6e8fa7539d08|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libmpv-GPL.xcframework.zip"
  "Libavcodec-GPL|d3a3037ae8d9ab624340a932a5f28f213bd2d3c3a4919ea2d1afd6a4f6e3e4f7|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libavcodec-GPL.xcframework.zip"
  "Libavdevice-GPL|00e6450f7ff8e70e8c725840285263ccaf606b95b8a2210c984e6ebb853747e8|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libavdevice-GPL.xcframework.zip"
  "Libavformat-GPL|e4d5a14d4f4210a3f1ee520141b93a4ddc09a6c7bbd0b2b815e4d2a28f318ecd|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libavformat-GPL.xcframework.zip"
  "Libavfilter-GPL|a14f8ad346bab78eb5f890de8b4696395fb317a02a850136aa5a6823a5347c56|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libavfilter-GPL.xcframework.zip"
  "Libavutil-GPL|87b497f404659fb1d6780cf50272f139618e23418347bbaf7241f4ddb5bdf7b1|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libavutil-GPL.xcframework.zip"
  "Libswresample-GPL|7ec5419b5c7f09e734656e372534b7fabdd50cfa1087c8c11def2d07fc68688b|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libswresample-GPL.xcframework.zip"
  "Libswscale-GPL|51337382b142e58bf4ef104e13adc5cc73f3e77963c8f3f16dadbb8fae2509a5|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libswscale-GPL.xcframework.zip"
  "Libx264-GPL|a031320df0afc6f3d3a59911996930b2ac3aa3532d03e775c1fbb97f93ddf3d9|https://github.com/aagedal/MPVKit/releases/download/aagedal-1.1.0-n9.0.2-mpv0.42.1/Libx264-GPL.xcframework.zip"
  "Libplacebo|d643739f1097107265b14f1964b9c8058e73bc360ced0660bdadce5f0e4d6433|https://github.com/aagedal/libplacebo-build/releases/download/7.387.0/Libplacebo.xcframework.zip"
  "Libcrypto|593283be2a90f7fd66f6e6ed331b2f099cf403e0926fe3b4ac09a7062b793965|https://github.com/mpvkit/openssl-build/releases/download/3.3.5/Libcrypto.xcframework.zip"
  "Libssl|ff5ffd43d015d7285fd37e4a3145b25cbd8d2842740bd629a711c299a20e226a|https://github.com/mpvkit/openssl-build/releases/download/3.3.5/Libssl.xcframework.zip"
  "gmp|ad33c7a08f4cdcb9924c8f0e6d9a054dad33d7794b97667bf8b6fb2b236ae585|https://github.com/mpvkit/gnutls-build/releases/download/3.8.11/gmp.xcframework.zip"
  "nettle|0fdf3ebf8bd7b8bc8eee837cf27261cb4c52ae520b6576a2f468656aa1691e02|https://github.com/mpvkit/gnutls-build/releases/download/3.8.11/nettle.xcframework.zip"
  "hogweed|25727c9fa67287fa0a4f4722f88bb8be669b23cd7e837e2d00870eb8a25d3f27|https://github.com/mpvkit/gnutls-build/releases/download/3.8.11/hogweed.xcframework.zip"
  "gnutls|3dbec5809339189bf9679e218c6cff387ebf8fb72745927835afc2678f5c9f4d|https://github.com/mpvkit/gnutls-build/releases/download/3.8.11/gnutls.xcframework.zip"
  "Libunibreak|940d9833cf4477d0a260d9f2b4066125bc0ff7bbc111ac3c90e774765b77a559|https://github.com/mpvkit/libass-build/releases/download/0.17.5/Libunibreak.xcframework.zip"
  "Libfreetype|496ca62488530e14b1e4624d20ee2b237c0bd675cd70c19da578a5768302d02d|https://github.com/mpvkit/libass-build/releases/download/0.17.5/Libfreetype.xcframework.zip"
  "Libfribidi|bc15e097b892f2f90424e4a27ba287070cc2f98a74a4da10e6d2481d15cf5ff9|https://github.com/mpvkit/libass-build/releases/download/0.17.5/Libfribidi.xcframework.zip"
  "Libharfbuzz|aa8e0b9ca0387dac74e3e93c86e34d11982bb013b28022d0e6966a8427a35b2e|https://github.com/mpvkit/libass-build/releases/download/0.17.5/Libharfbuzz.xcframework.zip"
  "Libass|3f4c576d2818ceb4544aa2a20e1f55846511c5e706fd19adc3ea9fd842270498|https://github.com/mpvkit/libass-build/releases/download/0.17.5/Libass.xcframework.zip"
  "Libsmbclient|3a53375fab11bc888cc553664ea5dd902208d04f0cc21ec746302bf356246b6f|https://github.com/mpvkit/libsmbclient-build/releases/download/4.15.13-2512/Libsmbclient.xcframework.zip"
  "Libbluray|bc037d34e2b0b5ab7f202fb371f5fb298136cc66fdf406c2172185d06f53f18d|https://github.com/mpvkit/libbluray-build/releases/download/1.4.0/Libbluray.xcframework.zip"
  "Libuavs3d|bd5256081486d16c51c868d755bf70266c424b54c895269580de44ec6707f789|https://github.com/mpvkit/libuavs3d-build/releases/download/1.2.1-fix/Libuavs3d.xcframework.zip"
  "Libdovi|e693e239808350868e79c5448ef9f02e2716bc822dd8632a41a368a1eae5ca7d|https://github.com/mpvkit/libdovi-build/releases/download/3.3.2/Libdovi.xcframework.zip"
  "MoltenVK|aee189c54ad7c62bf734a3dc51eb4cfad5685d1d63b0ec519ecd1b437c332418|https://github.com/mpvkit/moltenvk-build/releases/download/1.4.2/MoltenVK.xcframework.zip"
  "Libshaderc_combined|758047b615708575b580eb960a2d083f760a29dc462d6eaa360416c946ce433b|https://github.com/mpvkit/libshaderc-build/releases/download/2025.5.0/Libshaderc_combined.xcframework.zip"
  "lcms2|dc0dce0606f6ab6841a8ec5a6bd4448e2f3ef00661a050460f806c9393dc6982|https://github.com/mpvkit/lcms2-build/releases/download/2.17.0/lcms2.xcframework.zip"
  "Libdav1d|d1a32ae6a1f0193e9f05c44c9176844af7f6d2a58cb33843f6f1b8dfd9224083|https://github.com/mpvkit/libdav1d-build/releases/download/1.5.3/Libdav1d.xcframework.zip"
  "Libuchardet|ea4f548a230a755e059144657cc9e2ff563c1cdeae03974c38f8b6e1a40303fb|https://github.com/mpvkit/libuchardet-build/releases/download/0.0.8/Libuchardet.xcframework.zip"
)

ARCHIVES=()
LIBMPV_ARCHIVE=""

for entry in "${TARGETS[@]}"; do
  IFS='|' read -r name sha url <<< "${entry}"
  zip_path="${CACHE_DIR}/zips/${name}.xcframework.zip"
  target_extract="${EXTRACT_DIR}/${name}"

  if [ ! -f "${zip_path}" ]; then
    echo "Downloading ${name}..."
    curl -fsSL --retry 3 "${url}" -o "${zip_path}.tmp"
    mv "${zip_path}.tmp" "${zip_path}"
  fi

  actual_sha="$(shasum -a 256 "${zip_path}" | awk '{print $1}')"
  if [ "${actual_sha}" != "${sha}" ]; then
    echo "ERROR: SHA256 mismatch for ${name}: expected ${sha}, got ${actual_sha}" >&2
    rm -f "${zip_path}"
    exit 1
  fi

  if [ ! -d "${target_extract}" ]; then
    rm -rf "${target_extract}.tmp"
    mkdir -p "${target_extract}.tmp"
    unzip -qo "${zip_path}" -d "${target_extract}.tmp"
    mv "${target_extract}.tmp" "${target_extract}"
  fi

  # Locate the macOS arm64 static library binary inside the xcframework
  bin_path="$(find "${target_extract}" -path "*/macos-arm64*/*.framework/Versions/A/*" -type f ! -name "*.plist" ! -name "*.h" ! -name "*.modulemap" -print -quit)"
  if [ -z "${bin_path}" ]; then
    bin_path="$(find "${target_extract}" -path "*/macos-arm64*/*.framework/*" -maxdepth 4 -type f ! -name "*.plist" ! -name "*.h" ! -name "*.modulemap" ! -name "*.tbd" -print -quit)"
  fi
  if [ -z "${bin_path}" ]; then
    bin_path="$(find "${target_extract}" -path "*/macos-arm64*/*.a" -type f -print -quit)"
  fi
  if [ -z "${bin_path}" ]; then
    echo "ERROR: Could not locate macOS arm64 binary inside ${name}.xcframework" >&2
    exit 1
  fi

  if [ "${name}" = "Libmpv-GPL" ]; then
    LIBMPV_ARCHIVE="${bin_path}"
  else
    ARCHIVES+=("${bin_path}")
  fi
done

# Generate export list containing only public `_mpv_*` symbols from Libmpv
EXPORTS_FILE="${CACHE_DIR}/libmpv.exports"
nm -gU --defined-only "${LIBMPV_ARCHIVE}" 2>/dev/null \
  | awk '{print $3}' \
  | grep '^_mpv_' \
  | sort -u > "${EXPORTS_FILE}"

if [ ! -s "${EXPORTS_FILE}" ]; then
  echo "ERROR: Failed to extract _mpv_* exports from ${LIBMPV_ARCHIVE}" >&2
  exit 1
fi

echo "Linking self-contained ${OUT_DYLIB} ($(wc -l < "${EXPORTS_FILE}" | tr -d ' ') exported mpv symbols)..."

SWIFT_LIB_ARGS=()
XCODE_DEV_DIR="$(xcode-select -p 2>/dev/null || true)"
XCODE_SWIFT_DIR="${XCODE_DEV_DIR}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"
if [ -n "${XCODE_DEV_DIR}" ] && [ -d "${XCODE_SWIFT_DIR}" ]; then
  SWIFT_LIB_ARGS+=("-L${XCODE_SWIFT_DIR}")
fi
if [ -d "/usr/lib/swift" ]; then
  SWIFT_LIB_ARGS+=("-L/usr/lib/swift")
fi

clang -arch arm64 -dynamiclib \
  -mmacosx-version-min=12.0 \
  -install_name "@rpath/libmpv.2.dylib" \
  -compatibility_version 2.0.0 \
  -current_version 2.5.0 \
  ${SWIFT_LIB_ARGS[@]+"${SWIFT_LIB_ARGS[@]}"} \
  -Wl,-exported_symbols_list,"${EXPORTS_FILE}" \
  -Wl,-dead_strip \
  -Wl,-force_load,"${LIBMPV_ARCHIVE}" \
  "${ARCHIVES[@]}" \
  -framework AVFoundation \
  -framework CoreAudio \
  -framework AudioToolbox \
  -framework CoreVideo \
  -framework CoreFoundation \
  -framework CoreMedia \
  -framework Metal \
  -framework VideoToolbox \
  -framework Foundation \
  -framework CoreServices \
  -framework CoreGraphics \
  -framework Security \
  -framework IOKit \
  -framework IOSurface \
  -framework QuartzCore \
  -framework AppKit \
  -framework OpenGL \
  -framework CoreText \
  -framework Cocoa \
  -framework Accelerate \
  -lbz2 -liconv -lexpat -lresolv -lxml2 -lz -lc++ \
  -o "${OUT_DYLIB}"

ln -sf libmpv.2.dylib "${OUT_DIR}/libmpv.dylib"

# Verify exported symbols & zero non-system dylib dependencies
echo "Verifying ${OUT_DYLIB}..."
for sym in _mpv_create _mpv_initialize _mpv_terminate_destroy _mpv_render_context_create _mpv_render_context_render _mpv_render_context_update _mpv_render_context_free; do
  if ! nm -gU "${OUT_DYLIB}" | awk '{print $3}' | grep -Fxq "${sym}"; then
    echo "ERROR: ${OUT_DYLIB} missing required symbol ${sym}" >&2
    exit 1
  fi
done

BAD_DEPS="$(otool -L "${OUT_DYLIB}" | tail -n +3 | awk '{print $1}' | grep -Ev '^(/usr/lib/|/System/Library/)' || true)"
if [ -n "${BAD_DEPS}" ]; then
  echo "ERROR: Non-system dynamic dependencies detected in ${OUT_DYLIB}:" >&2
  echo "${BAD_DEPS}" >&2
  exit 1
fi

echo "Success! Built self-contained libmpv.2.dylib ($(du -h "${OUT_DYLIB}" | awk '{print $1}')):"
OTOOL_OUT="$(otool -L "${OUT_DYLIB}")"
printf '%s\n' "${OTOOL_OUT}" | sed -n '1,30p'

if [ "${1:-}" = "--install-user" ]; then
  USER_LIB_DIR="${HOME}/Library/Application Support/com.aagedal.AagedalMediaConverter/lib"
  mkdir -p "${USER_LIB_DIR}"
  if [ "${OUT_DYLIB}" != "${USER_LIB_DIR}/libmpv.2.dylib" ]; then
    cp "${OUT_DYLIB}" "${USER_LIB_DIR}/libmpv.2.dylib"
  fi
  ln -sf libmpv.2.dylib "${USER_LIB_DIR}/libmpv.dylib"
  echo "Installed user-level libmpv.2.dylib to: ${USER_LIB_DIR}/libmpv.2.dylib"
fi
