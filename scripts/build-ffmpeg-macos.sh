#!/usr/bin/env bash
set -euo pipefail

FFMPEG_VERSION="${FFMPEG_VERSION:-8.1.1}"
# Official SHA-256 of ffmpeg-8.1.1.tar.xz from ffmpeg.org/releases/.
if [[ -z "${FFMPEG_SOURCE_SHA256:-}" && "${FFMPEG_VERSION}" == "8.1.1" ]]; then
  FFMPEG_SOURCE_SHA256="b6863adde98898f42602017462871b5f6333e65aec803fdd7a6308639c52edf3"
fi
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ARCH="$(uname -m)"
SOURCE_URL="https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz"
SOURCE_DIR="${REPO_ROOT}/vendor/ffmpeg/_src"
BUILD_DIR="${REPO_ROOT}/vendor/ffmpeg/_build/macos-${ARCH}"
INSTALL_DIR="${REPO_ROOT}/vendor/ffmpeg/macos-${ARCH}"
CURRENT_DIR="${REPO_ROOT}/vendor/ffmpeg/current"
TARBALL="${SOURCE_DIR}/ffmpeg-${FFMPEG_VERSION}.tar.xz"
EXTRACTED_DIR="${SOURCE_DIR}/ffmpeg-${FFMPEG_VERSION}"
CLOCK_PATCH="${REPO_ROOT}/scripts/patches/avfoundation-capture-clock.patch"
CLOCK_PATCH_SHA256="$(shasum -a 256 "${CLOCK_PATCH}" | awk '{print $1}')"
JOBS="${JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 4)}"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "FFmpeg macOS bundle build must run on macOS." >&2
  exit 1
fi

# The oldest macOS the app says it runs on (LSMinimumSystemVersion). Without
# an explicit target clang stamps the build host's macOS as minos, and dyld
# refuses the binary on every older system: 0.38.4 shipped an ffmpeg with
# minos 26.0 inside an app that claims 12.0.
MACOS_TARGET="$(node "${REPO_ROOT}/scripts/check-macos-minos.mjs" --print-target)"
export MACOSX_DEPLOYMENT_TARGET="${MACOS_TARGET}"

if [[ -x "${CURRENT_DIR}/bin/ffmpeg" && -x "${CURRENT_DIR}/bin/ffprobe" && "${FFMPEG_REBUILD:-0}" != "1" ]]; then
  if ! node "${REPO_ROOT}/scripts/check-macos-minos.mjs" "${CURRENT_DIR}/bin/ffmpeg" "${CURRENT_DIR}/bin/ffprobe" >/dev/null 2>&1; then
    echo "Rebuilding FFmpeg: the current bundle needs a newer macOS than ${MACOS_TARGET}." >&2
  elif [[ ! -f "${CURRENT_DIR}/licenses/LICENSE-OpenSSL-Apache-2.0.txt" ]]; then
    echo "Rebuilding FFmpeg: the current bundle lacks OpenSSL's licence." >&2
  elif node "${REPO_ROOT}/scripts/ffmpeg-capture-clock.mjs" "${CURRENT_DIR}"; then
    "${CURRENT_DIR}/bin/ffmpeg" -version | head -1
    echo "Using existing bundled FFmpeg at ${CURRENT_DIR}/bin/ffmpeg"
    exit 0
  else
    echo "Rebuilding FFmpeg: current bundle lacks the required capture clock patch." >&2
  fi
fi

# RTMPS needs a real TLS stack. Without OpenSSL, ffmpeg falls back to Apple
# SecureTransport, whose rtmps writes stall on video-sized payloads to X's
# ingest (measured 2026-07-08: video arrived at 0.0 fps via SecureTransport
# vs 29.998 fps via OpenSSL, same file/source/network). OpenSSL is linked
# STATICALLY so packaged apps never depend on Homebrew being installed, and
# built from source for MACOS_TARGET: Homebrew's archives carry the Homebrew
# host's macOS as minos.
OPENSSL_PREFIX="$(bash "${REPO_ROOT}/scripts/build-openssl-macos.sh" | tail -1)"
if [[ ! -f "${OPENSSL_PREFIX}/lib/libssl.a" || ! -f "${OPENSSL_PREFIX}/lib/libcrypto.a" ]]; then
  echo "OpenSSL static libraries were not staged at ${OPENSSL_PREFIX}." >&2
  exit 1
fi

mkdir -p "${SOURCE_DIR}" "${BUILD_DIR}"

if [[ ! -f "${TARBALL}" ]]; then
  echo "Downloading ${SOURCE_URL}"
  # Into a .part file, moved into place only once whole (and matching the
  # pinned checksum when one is set), so an interrupted download never leaves
  # a truncated tarball behind for the next run.
  rm -f "${TARBALL}.part"
  curl -fL "${SOURCE_URL}" -o "${TARBALL}.part"
  PART_SHA256="$(shasum -a 256 "${TARBALL}.part" | awk '{print $1}')"
  if [[ -n "${FFMPEG_SOURCE_SHA256:-}" && "${PART_SHA256}" != "${FFMPEG_SOURCE_SHA256}" ]] ||
    ! tar -tJf "${TARBALL}.part" >/dev/null; then
    echo "FFmpeg download is incomplete or does not match FFMPEG_SOURCE_SHA256 (${PART_SHA256})." >&2
    rm -f "${TARBALL}.part"
    exit 1
  fi
  mv "${TARBALL}.part" "${TARBALL}"
fi

SOURCE_SHA256="$(shasum -a 256 "${TARBALL}" | awk '{print $1}')"
if [[ -n "${FFMPEG_SOURCE_SHA256:-}" && "${SOURCE_SHA256}" != "${FFMPEG_SOURCE_SHA256}" ]]; then
  echo "FFmpeg source checksum mismatch." >&2
  echo "Expected: ${FFMPEG_SOURCE_SHA256}" >&2
  echo "Actual:   ${SOURCE_SHA256}" >&2
  exit 1
fi

rm -rf "${EXTRACTED_DIR}" "${BUILD_DIR}" "${INSTALL_DIR}" "${CURRENT_DIR}"
mkdir -p "${BUILD_DIR}" "${INSTALL_DIR}"
tar -xJf "${TARBALL}" -C "${SOURCE_DIR}"
patch --batch --forward -d "${EXTRACTED_DIR}" -p1 < "${CLOCK_PATCH}"

# The OpenSSL prefix holds only static archives (no-shared), so the linker
# cannot pick a dylib.

CONFIGURE_FLAGS=(
  "--prefix=${INSTALL_DIR}"
  "--disable-debug"
  "--disable-doc"
  "--disable-ffplay"
  "--disable-gpl"
  "--disable-nonfree"
  # OpenSSL 3 is Apache-2.0: ffmpeg requires the (L)GPL v3 relicense to
  # combine with it. Still LGPL — the gpl/nonfree gate below stays intact.
  "--enable-version3"
  "--enable-openssl"
  "--extra-cflags=-mmacosx-version-min=${MACOS_TARGET} -I${OPENSSL_PREFIX}/include"
  "--extra-objcflags=-mmacosx-version-min=${MACOS_TARGET}"
  "--extra-ldflags=-mmacosx-version-min=${MACOS_TARGET} -L${OPENSSL_PREFIX}/lib"
  # configure auto-detects Homebrew desktop libs when present on the build
  # host; the resulting binary then hard-links /opt/homebrew dylibs and
  # cannot launch on user machines without Homebrew (the shipped 0.9.22
  # bundle carried libX11/libxcb this way). Pin them off.
  "--disable-xlib"
  "--disable-libxcb"
  "--disable-sdl2"
  "--enable-avfoundation"
  "--enable-audiotoolbox"
  "--enable-videotoolbox"
)

(
  cd "${BUILD_DIR}"
  # configure asks pkg-config for openssl before it tries the flags above; a
  # host PKG_CONFIG_PATH naming Homebrew's openssl@3 would win and pull its
  # headers and 26.0 archives back in. Only the source build's .pc files exist.
  export PKG_CONFIG_LIBDIR="${OPENSSL_PREFIX}/lib/pkgconfig"
  export PKG_CONFIG_PATH=""
  "${EXTRACTED_DIR}/configure" "${CONFIGURE_FLAGS[@]}"
  make -j "${JOBS}"
  make install
)

VERSION_OUTPUT="$("${INSTALL_DIR}/bin/ffmpeg" -version)"
CONFIGURATION_LINE="$(printf '%s\n' "${VERSION_OUTPUT}" | grep '^configuration:' || true)"
if printf '%s\n' "${CONFIGURATION_LINE}" | grep -Eq -- '--enable-(gpl|nonfree)'; then
  echo "Refusing to stage FFmpeg build with GPL or nonfree configuration:" >&2
  echo "${CONFIGURATION_LINE}" >&2
  exit 1
fi

# Fail closed on the 2026-07-08 X trickle regression class: the bundle must
# carry OpenSSL-backed TLS and must not depend on Homebrew dylibs.
if ! printf '%s\n' "${CONFIGURATION_LINE}" | grep -q -- '--enable-openssl'; then
  echo "Refusing to stage FFmpeg build without OpenSSL TLS (rtmps would fall back to SecureTransport and stall):" >&2
  echo "${CONFIGURATION_LINE}" >&2
  exit 1
fi
if ! "${INSTALL_DIR}/bin/ffmpeg" -hide_banner -protocols 2>/dev/null | grep -qw tls; then
  echo "Refusing to stage FFmpeg build: tls protocol is missing." >&2
  exit 1
fi
# Fail closed on the 0.38.4 class: both tools must start on MACOS_TARGET.
node "${REPO_ROOT}/scripts/check-macos-minos.mjs" "${INSTALL_DIR}/bin/ffmpeg" "${INSTALL_DIR}/bin/ffprobe"
for tool in ffmpeg ffprobe; do
  # Read first: inside the `if`, a failing otool would count as "no such link".
  LINKED="$(otool -L "${INSTALL_DIR}/bin/${tool}")"
  if grep -Eq '/(opt/homebrew|usr/local)/' <<<"${LINKED}"; then
    echo "Refusing to stage FFmpeg build: ${tool} is linked against Homebrew/local dylibs:" >&2
    echo "${LINKED}" >&2
    exit 1
  fi
done

mkdir -p "${INSTALL_DIR}/licenses"
cp "${EXTRACTED_DIR}/COPYING.LGPLv2.1" "${INSTALL_DIR}/licenses/"
cp "${EXTRACTED_DIR}/COPYING.LGPLv3" "${INSTALL_DIR}/licenses/"
cp "${EXTRACTED_DIR}/LICENSE.md" "${INSTALL_DIR}/licenses/"
cp "${OPENSSL_PREFIX}/LICENSE.txt" "${INSTALL_DIR}/licenses/LICENSE-OpenSSL-Apache-2.0.txt"

cat > "${INSTALL_DIR}/NOTICE.txt" <<NOTICE
This product includes FFmpeg and FFprobe as separate executables.

FFmpeg is licensed under the GNU Lesser General Public License (LGPL). This
Videorc bundle is built without --enable-gpl and without --enable-nonfree,
with --enable-version3 (LGPL version 3) to permit linking OpenSSL.

This bundle statically links OpenSSL (https://www.openssl.org/), licensed
under the Apache License 2.0 (licenses/LICENSE-OpenSSL-Apache-2.0.txt), to
provide TLS for rtmps:// outputs.

FFmpeg project: https://ffmpeg.org/
NOTICE

mkdir -p "${INSTALL_DIR}/source-patches"
cp "${CLOCK_PATCH}" "${INSTALL_DIR}/source-patches/avfoundation-capture-clock.patch"

cat > "${INSTALL_DIR}/SOURCE.txt" <<SOURCE
FFmpeg source archive: ${SOURCE_URL}
FFmpeg version: ${FFMPEG_VERSION}
Source SHA-256: ${SOURCE_SHA256}
Videorc AVF clock protocol: 1
Videorc AVF clock patch SHA-256: ${CLOCK_PATCH_SHA256}
Patch: source-patches/avfoundation-capture-clock.patch

Exact configure command:
MACOSX_DEPLOYMENT_TARGET=${MACOS_TARGET} ${EXTRACTED_DIR}/configure ${CONFIGURE_FLAGS[*]}

OpenSSL (static, built by scripts/build-openssl-macos.sh):
$(cat "${OPENSSL_PREFIX}/SOURCE.txt")

Source code for this exact archive AND the source-patches directory must be made available beside public Videorc binary downloads. Apply the patch with patch -p1 before configuring.
SOURCE

cat > "${INSTALL_DIR}/BUILD-CONFIG.txt" <<CONFIG
Built at: $(date -u +"%Y-%m-%dT%H:%M:%SZ")
Build host: $(uname -a)
Architecture: ${ARCH}
Minimum macOS: ${MACOS_TARGET}
Jobs: ${JOBS}
Videorc AVF clock protocol: 1
Videorc AVF clock patch SHA-256: ${CLOCK_PATCH_SHA256}

${VERSION_OUTPUT}
CONFIG

node "${REPO_ROOT}/scripts/ffmpeg-capture-clock.mjs" "${INSTALL_DIR}"

mkdir -p "${CURRENT_DIR}"
ditto "${INSTALL_DIR}" "${CURRENT_DIR}"

"${CURRENT_DIR}/bin/ffmpeg" -version | head -1
echo "Staged LGPL-compatible FFmpeg bundle at ${CURRENT_DIR}"
