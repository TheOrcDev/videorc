#!/usr/bin/env bash
# Builds OpenSSL 3 as static archives for the bundled ffmpeg (rtmps TLS) and
# libsrt (SRT encryption), compiled for Videorc's macOS floor.
#
# Homebrew's openssl@3 archives are compiled for the Homebrew host's macOS
# (minos 26.0 on a macOS 26 Mac), and linking them stamped that into the
# shipped ffmpeg: dyld then refuses it on every macOS the app still claims to
# support. This build pins MACOSX_DEPLOYMENT_TARGET to the app's
# LSMinimumSystemVersion (scripts/lib/macos-minos.mjs) and checks every object.
#
# Output: vendor/openssl/macos-<arch>-<target>/{include,lib/libssl.a,
# lib/libcrypto.a,LICENSE.txt,SOURCE.txt}, reused while the version and target
# match. Prints the prefix as the last line of stdout.
set -euo pipefail

OPENSSL_VERSION="${OPENSSL_VERSION:-3.6.3}"
# The checksum OpenSSL publishes beside the tarball on openssl.org and the
# GitHub release (both checked 2026-12-14).
OPENSSL_SOURCE_SHA256="${OPENSSL_SOURCE_SHA256:-243a86649cf6f23eeb6a2ff2456e09e5d77dd9018a54d3d96b0c6bdd6ba6c7f1}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ARCH="$(uname -m)"
TARGET="$(node "${REPO_ROOT}/scripts/check-macos-minos.mjs" --print-target)"
SOURCE_URL="https://github.com/openssl/openssl/releases/download/openssl-${OPENSSL_VERSION}/openssl-${OPENSSL_VERSION}.tar.gz"
SOURCE_DIR="${REPO_ROOT}/vendor/openssl/_src"
BUILD_DIR="${REPO_ROOT}/vendor/openssl/_build/macos-${ARCH}"
PREFIX="${REPO_ROOT}/vendor/openssl/macos-${ARCH}-${TARGET}"
TARBALL="${SOURCE_DIR}/openssl-${OPENSSL_VERSION}.tar.gz"
JOBS="${JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 4)}"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "The OpenSSL macOS build must run on macOS." >&2
  exit 1
fi

case "${ARCH}" in
  arm64) OPENSSL_TARGET="darwin64-arm64-cc" ;;
  x86_64) OPENSSL_TARGET="darwin64-x86_64-cc" ;;
  *)
    echo "No OpenSSL build target for ${ARCH}." >&2
    exit 1
    ;;
esac

log() { echo "[build-openssl-macos] $*" >&2; }

staged_copy_is_current() {
  [[ -f "${PREFIX}/lib/libssl.a" && -f "${PREFIX}/lib/libcrypto.a" && -f "${PREFIX}/LICENSE.txt" ]] || return 1
  grep -q "^OpenSSL version: ${OPENSSL_VERSION}$" "${PREFIX}/SOURCE.txt" 2>/dev/null || return 1
  grep -q "^Deployment target: ${TARGET}$" "${PREFIX}/SOURCE.txt" || return 1
  node "${REPO_ROOT}/scripts/check-macos-minos.mjs" "${PREFIX}/lib/libssl.a" "${PREFIX}/lib/libcrypto.a" >/dev/null 2>&1
}

if [[ "${OPENSSL_REBUILD:-0}" != "1" ]] && staged_copy_is_current; then
  log "Using existing OpenSSL ${OPENSSL_VERSION} (${ARCH}, macOS ${TARGET}) at ${PREFIX}"
  echo "${PREFIX}"
  exit 0
fi

mkdir -p "${SOURCE_DIR}"
if [[ ! -f "${TARBALL}" ]]; then
  log "Downloading ${SOURCE_URL}"
  # Into a .part file, moved into place only once it matches the pinned
  # checksum, so an interrupted download never leaves a truncated tarball.
  rm -f "${TARBALL}.part"
  curl -fL "${SOURCE_URL}" -o "${TARBALL}.part" >&2
  PART_SHA256="$(shasum -a 256 "${TARBALL}.part" | awk '{print $1}')"
  if [[ "${PART_SHA256}" != "${OPENSSL_SOURCE_SHA256}" ]]; then
    echo "OpenSSL download does not match its checksum (expected ${OPENSSL_SOURCE_SHA256}, got ${PART_SHA256})." >&2
    rm -f "${TARBALL}.part"
    exit 1
  fi
  mv "${TARBALL}.part" "${TARBALL}"
fi
ACTUAL_SHA256="$(shasum -a 256 "${TARBALL}" | awk '{print $1}')"
if [[ "${ACTUAL_SHA256}" != "${OPENSSL_SOURCE_SHA256}" ]]; then
  echo "OpenSSL source checksum mismatch." >&2
  echo "Expected: ${OPENSSL_SOURCE_SHA256}" >&2
  echo "Actual:   ${ACTUAL_SHA256}" >&2
  exit 1
fi

rm -rf "${BUILD_DIR}" "${PREFIX}"
mkdir -p "${BUILD_DIR}"
tar -xzf "${TARBALL}" -C "${BUILD_DIR}"
EXTRACTED_DIR="${BUILD_DIR}/openssl-${OPENSSL_VERSION}"

# no-shared: only the static archives exist, so neither link can pick a dylib.
# --openssldir names macOS's own certificate store (/private/etc/ssl/cert.pem)
# rather than a Homebrew path that user machines do not have.
CONFIGURE_FLAGS=(
  "${OPENSSL_TARGET}"
  "no-shared"
  "no-tests"
  "no-docs"
  "--prefix=${PREFIX}"
  "--openssldir=/private/etc/ssl"
  "--libdir=lib"
  "-mmacosx-version-min=${TARGET}"
)

(
  cd "${EXTRACTED_DIR}"
  export MACOSX_DEPLOYMENT_TARGET="${TARGET}"
  ./Configure "${CONFIGURE_FLAGS[@]}" >&2
  make -j "${JOBS}" build_libs >&2
  make install_dev >&2
)

# Fail closed: every object in both archives must run on the floor.
node "${REPO_ROOT}/scripts/check-macos-minos.mjs" "${PREFIX}/lib/libssl.a" "${PREFIX}/lib/libcrypto.a" | tail -1 >&2

cp "${EXTRACTED_DIR}/LICENSE.txt" "${PREFIX}/LICENSE.txt"
cat > "${PREFIX}/SOURCE.txt" <<SOURCE
OpenSSL source archive: ${SOURCE_URL}
OpenSSL version: ${OPENSSL_VERSION}
Source SHA-256: ${OPENSSL_SOURCE_SHA256}
Deployment target: ${TARGET}

Exact configure command:
MACOSX_DEPLOYMENT_TARGET=${TARGET} ./Configure ${CONFIGURE_FLAGS[*]}
SOURCE

rm -rf "${BUILD_DIR}"
log "Staged OpenSSL ${OPENSSL_VERSION} (${ARCH}, macOS ${TARGET}) at ${PREFIX}"
echo "${PREFIX}"
