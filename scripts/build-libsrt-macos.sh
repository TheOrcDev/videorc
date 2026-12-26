#!/usr/bin/env bash
# Plan 255: builds libsrt (Haivision SRT, MPL-2.0) for the SRT Camera and
# stages it at vendor/libsrt/current/, the way build-ffmpeg-macos.sh stages
# FFmpeg. OpenSSL 3 is linked statically, so the packaged app never needs
# Homebrew. The backend loads the dylib at run time (srt_camera/libsrt.rs).
# Both libsrt and its OpenSSL compile for the app's LSMinimumSystemVersion
# (scripts/lib/macos-minos.mjs): Homebrew's libcrypto.a carries the Homebrew
# host's macOS as minos (26.0), which printed 838 linker warnings and put
# code built for macOS 26 inside a dylib that claimed 13.0.
set -euo pipefail

SRT_VERSION="${SRT_VERSION:-1.5.7}"
SRT_SOURCE_SHA256="${SRT_SOURCE_SHA256:-017cd1e437ef2073a4dd10ddf7b55e86bc3d6ebac0393d13bd22f6a57055d32b}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ARCH="$(uname -m)"
SOURCE_URL="https://github.com/Haivision/srt/archive/refs/tags/v${SRT_VERSION}.tar.gz"
SOURCE_DIR="${REPO_ROOT}/vendor/libsrt/_src"
BUILD_DIR="${REPO_ROOT}/vendor/libsrt/_build/macos-${ARCH}"
CURRENT_DIR="${REPO_ROOT}/vendor/libsrt/current"
TARBALL="${SOURCE_DIR}/srt-${SRT_VERSION}.tar.gz"
EXTRACTED_DIR="${SOURCE_DIR}/srt-${SRT_VERSION}"
JOBS="${JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 4)}"
MACOS_TARGET="$(node "${REPO_ROOT}/scripts/check-macos-minos.mjs" --print-target)"
export MACOSX_DEPLOYMENT_TARGET="${MACOS_TARGET}"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "The libsrt bundle build must run on macOS." >&2
  exit 1
fi

LICENSE_FILES=(LICENSE-libsrt-MPL-2.0.txt LICENSE-UDT-BSD.txt LICENSE-OpenSSL-Apache-2.0.txt)
staged_copy_is_current() {
  grep -q "SRT version: ${SRT_VERSION}$" "${CURRENT_DIR}/SOURCE.txt" || return 1
  # A copy built in another shell (Rosetta, say) is for another machine.
  [[ "$(lipo -archs "${CURRENT_DIR}/lib/libsrt.dylib")" == "${ARCH}" ]] || return 1
  # A copy built for a newer macOS than the app's floor (before plan 262's
  # minos fix, 13.0 with OpenSSL objects for 26.0) is rebuilt.
  grep -q "^Deployment target: ${MACOS_TARGET}$" "${CURRENT_DIR}/SOURCE.txt" || return 1
  node "${REPO_ROOT}/scripts/check-macos-minos.mjs" "${CURRENT_DIR}/lib/libsrt.dylib" >/dev/null 2>&1 || return 1
  local license
  for license in "${LICENSE_FILES[@]}"; do
    [[ -f "${CURRENT_DIR}/licenses/${license}" ]] || return 1
  done
}

if [[ -f "${CURRENT_DIR}/lib/libsrt.dylib" && -f "${CURRENT_DIR}/SOURCE.txt" && "${LIBSRT_REBUILD:-0}" != "1" ]]; then
  if staged_copy_is_current; then
    echo "Using existing libsrt ${SRT_VERSION} (${ARCH}) at ${CURRENT_DIR}/lib/libsrt.dylib"
    exit 0
  fi
  echo "Rebuilding libsrt: the staged copy is not ${SRT_VERSION} for ${ARCH} and macOS ${MACOS_TARGET} with its licences." >&2
fi

if ! command -v cmake >/dev/null 2>&1; then
  echo "cmake is required (brew install cmake)." >&2
  exit 1
fi

# Static OpenSSL built from source for MACOS_TARGET (no dylibs in the prefix,
# so the linker cannot pick one).
OPENSSL_PREFIX="$(bash "${REPO_ROOT}/scripts/build-openssl-macos.sh" | tail -1)"
if [[ ! -f "${OPENSSL_PREFIX}/lib/libcrypto.a" ]]; then
  echo "OpenSSL static libraries were not staged at ${OPENSSL_PREFIX}." >&2
  exit 1
fi
if [[ ! -f "${OPENSSL_PREFIX}/LICENSE.txt" ]]; then
  echo "OpenSSL's LICENSE.txt is missing at ${OPENSSL_PREFIX}; the bundle must ship it." >&2
  exit 1
fi

mkdir -p "${SOURCE_DIR}"
if [[ ! -f "${TARBALL}" ]]; then
  echo "Downloading ${SOURCE_URL}"
  # Into a .part file, moved into place only once it matches the pinned
  # checksum, so an interrupted download never leaves a truncated tarball.
  rm -f "${TARBALL}.part"
  curl -fL "${SOURCE_URL}" -o "${TARBALL}.part"
  PART_SHA256="$(shasum -a 256 "${TARBALL}.part" | awk '{print $1}')"
  if [[ "${PART_SHA256}" != "${SRT_SOURCE_SHA256}" ]]; then
    echo "libsrt download does not match its checksum (expected ${SRT_SOURCE_SHA256}, got ${PART_SHA256})." >&2
    rm -f "${TARBALL}.part"
    exit 1
  fi
  mv "${TARBALL}.part" "${TARBALL}"
fi
ACTUAL_SHA256="$(shasum -a 256 "${TARBALL}" | awk '{print $1}')"
if [[ "${ACTUAL_SHA256}" != "${SRT_SOURCE_SHA256}" ]]; then
  echo "libsrt source checksum mismatch." >&2
  echo "Expected: ${SRT_SOURCE_SHA256}" >&2
  echo "Actual:   ${ACTUAL_SHA256}" >&2
  exit 1
fi

rm -rf "${EXTRACTED_DIR}" "${BUILD_DIR}" "${CURRENT_DIR}"
tar -xzf "${TARBALL}" -C "${SOURCE_DIR}"

CMAKE_FLAGS=(
  "-DCMAKE_BUILD_TYPE=Release"
  "-DCMAKE_INSTALL_PREFIX=${BUILD_DIR}/install"
  "-DCMAKE_OSX_ARCHITECTURES=${ARCH}"
  "-DCMAKE_OSX_DEPLOYMENT_TARGET=${MACOS_TARGET}"
  "-DCMAKE_INSTALL_NAME_DIR=@rpath"
  "-DENABLE_SHARED=ON"
  "-DENABLE_STATIC=OFF"
  "-DENABLE_APPS=OFF"
  "-DENABLE_ENCRYPTION=ON"
  "-DUSE_ENCLIB=openssl-evp"
  "-DUSE_OPENSSL_PC=OFF"
  "-DOPENSSL_USE_STATIC_LIBS=ON"
  "-DOPENSSL_ROOT_DIR=${OPENSSL_PREFIX}"
  "-DOPENSSL_CRYPTO_LIBRARY=${OPENSSL_PREFIX}/lib/libcrypto.a"
  "-DOPENSSL_INCLUDE_DIR=${OPENSSL_PREFIX}/include"
  "-DENABLE_BONDING=OFF"
  "-DENABLE_CXX_DEPS=OFF"
)

cmake -S "${EXTRACTED_DIR}" -B "${BUILD_DIR}/cmake" "${CMAKE_FLAGS[@]}"
cmake --build "${BUILD_DIR}/cmake" --parallel "${JOBS}"
cmake --install "${BUILD_DIR}/cmake"

DYLIB="$(find "${BUILD_DIR}/install/lib" -name 'libsrt.*.dylib' -type f | head -1)"
if [[ -z "${DYLIB}" ]]; then
  echo "The libsrt build produced no dylib." >&2
  exit 1
fi

# Fail closed: the packaged app must not depend on Homebrew. Read first: inside
# the `if`, a failing otool would count as "no such link".
LINKED="$(otool -L "${DYLIB}" | tail -n +2)"
if grep -Eq '/(opt/homebrew|usr/local)/' <<<"${LINKED}"; then
  echo "Refusing to stage libsrt linked against Homebrew or /usr/local dylibs:" >&2
  echo "${LINKED}" >&2
  exit 1
fi
# Fail closed on the minos class: the dylib must load on MACOS_TARGET.
node "${REPO_ROOT}/scripts/check-macos-minos.mjs" "${DYLIB}"
if ! nm -gU "${DYLIB}" | grep -q ' _srt_listen_callback$'; then
  echo "Refusing to stage libsrt without srt_listen_callback." >&2
  exit 1
fi

mkdir -p "${CURRENT_DIR}/lib" "${CURRENT_DIR}/licenses"
cp "${DYLIB}" "${CURRENT_DIR}/lib/libsrt.dylib"
install_name_tool -id "@rpath/libsrt.dylib" "${CURRENT_DIR}/lib/libsrt.dylib"
codesign --force --sign - "${CURRENT_DIR}/lib/libsrt.dylib"
cp "${EXTRACTED_DIR}/LICENSE" "${CURRENT_DIR}/licenses/LICENSE-libsrt-MPL-2.0.txt"
# libsrt keeps UDT's code, whose BSD licence asks binaries to carry its notice.
sed -n '/Copyright (c) 2001 - 2011, The Board of Trustees of the University of Illinois/,/POSSIBILITY OF SUCH DAMAGE/p' \
  "${EXTRACTED_DIR}/srtcore/api.cpp" > "${CURRENT_DIR}/licenses/LICENSE-UDT-BSD.txt"
if ! grep -q 'POSSIBILITY OF SUCH DAMAGE' "${CURRENT_DIR}/licenses/LICENSE-UDT-BSD.txt"; then
  echo "The UDT licence notice was not found in srtcore/api.cpp." >&2
  exit 1
fi
cp "${OPENSSL_PREFIX}/LICENSE.txt" "${CURRENT_DIR}/licenses/LICENSE-OpenSSL-Apache-2.0.txt"

cat > "${CURRENT_DIR}/NOTICE.txt" <<NOTICE
This product includes libsrt, the Secure Reliable Transport library by
Haivision Systems Inc., licensed under the Mozilla Public License 2.0
(licenses/LICENSE-libsrt-MPL-2.0.txt). Its source files are unmodified; the
exact source archive is named in SOURCE.txt. libsrt includes code from UDT,
Copyright (c) 2001 - 2011, The Board of Trustees of the University of
Illinois, under the BSD licence in licenses/LICENSE-UDT-BSD.txt.

This build statically links OpenSSL (https://www.openssl.org/), licensed
under the Apache License 2.0 (licenses/LICENSE-OpenSSL-Apache-2.0.txt), for
SRT encryption.

SRT project: https://github.com/Haivision/srt
NOTICE

cat > "${CURRENT_DIR}/SOURCE.txt" <<SOURCE
SRT source archive: ${SOURCE_URL}
SRT version: ${SRT_VERSION}
Source SHA-256: ${SRT_SOURCE_SHA256}
Deployment target: ${MACOS_TARGET}

Exact CMake configuration:
cmake ${CMAKE_FLAGS[*]}

OpenSSL (static, built by scripts/build-openssl-macos.sh):
$(cat "${OPENSSL_PREFIX}/SOURCE.txt")
SOURCE

echo "Staged libsrt ${SRT_VERSION} at ${CURRENT_DIR}/lib/libsrt.dylib"
otool -L "${CURRENT_DIR}/lib/libsrt.dylib"
