#!/usr/bin/env bash
# Plan 280 B5: builds Videorc's trimmed static LGPL FFmpeg 8.1.2 for Linux x64.
#
# Replaces the 230 MB BtbN static bundle with a trimmed `--disable-everything`
# LGPL build carrying only the codecs, muxers, demuxers, parsers, bitstream
# filters, protocols, and filters Videorc uses (`scripts/lib/ffmpeg-trimmed-flags.mjs`),
# plus statically linked OpenSSL (rtmps TLS), OpenH264 (software H.264),
# dav1d (software AV1 decode), zlib, and lazy dlopen shims for libva / libva-drm /
# libdrm / libpulse so ffmpeg keeps zero extra DT_NEEDED entries and runs on any
# Linux desktop or headless box (Ubuntu 24.04 GLIBC_2.39 floor when built on
# ubuntu-24.04).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"
PIN_PATH="${REPO_ROOT}/vendor/ffmpeg/trimmed-pin.json"
SRC_DIR="${REPO_ROOT}/vendor/ffmpeg/_src"
BUILD_ROOT="${REPO_ROOT}/vendor/ffmpeg/_build/linux-x64"
TOOLS_PREFIX="${BUILD_ROOT}/tools"
DEPS_PREFIX="${BUILD_ROOT}/deps"
OUT_DIR="${REPO_ROOT}/vendor/ffmpeg/linux-x64"
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 4)}"
FORCE="${FFMPEG_REBUILD:-0}"
for arg in "$@"; do
  if [[ "$arg" == "--force" ]]; then FORCE=1; fi
done

if [[ "$(uname -s)" != "Linux" || "$(uname -m)" != "x86_64" ]]; then
  echo "build-ffmpeg-linux: requires Linux x86_64, got $(uname -s)/$(uname -m)" >&2
  exit 1
fi

pin_field() {
  node -e 'const p = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")); const keys = process.argv[2].split("."); let v = p; for (const k of keys) v = v[k]; console.log(v);' "${PIN_PATH}" "$1"
}

FFMPEG_VERSION="$(pin_field ffmpeg.version)"
FFMPEG_URL="$(pin_field ffmpeg.url)"
FFMPEG_SHA="$(pin_field ffmpeg.sha256)"

OPENSSL_VERSION="$(pin_field openssl.version)"
OPENSSL_URL="$(pin_field openssl.url)"
OPENSSL_SHA="$(pin_field openssl.sha256)"

OPENH264_VERSION="$(pin_field openh264.version)"
OPENH264_URL="$(pin_field openh264.url)"
OPENH264_SHA="$(pin_field openh264.sha256)"

DAV1D_VERSION="$(pin_field dav1d.version)"
DAV1D_URL="$(pin_field dav1d.url)"
DAV1D_SHA="$(pin_field dav1d.sha256)"

ZLIB_VERSION="$(pin_field zlib.version)"
ZLIB_URL="$(pin_field zlib.url)"
ZLIB_SHA="$(pin_field zlib.sha256)"

NASM_VERSION="$(pin_field nasm.version)"
NASM_URL="$(pin_field nasm.url)"
NASM_SHA="$(pin_field nasm.sha256)"

RECIPE_SHA="$(cat "${PIN_PATH}" "${REPO_ROOT}/scripts/lib/ffmpeg-trimmed-flags.mjs" "${REPO_ROOT}/scripts/lib/gen-linux-dlopen-shim.mjs" "${REPO_ROOT}/scripts/build-ffmpeg-linux.sh" | sha256sum | awk '{print $1}')"

verify_staged_bundle() {
  local ffmpeg_bin="${OUT_DIR}/bin/ffmpeg"
  local ffprobe_bin="${OUT_DIR}/bin/ffprobe"
  [[ -x "${ffmpeg_bin}" && -x "${ffprobe_bin}" && -f "${OUT_DIR}/SOURCE.txt" && -f "${OUT_DIR}/BUILD-CONFIG.txt" && -f "${OUT_DIR}/LICENSE.txt" ]] || return 1
  grep -q "^Videorc trimmed recipe SHA-256: ${RECIPE_SHA}$" "${OUT_DIR}/SOURCE.txt" 2>/dev/null || return 1
  node --input-type=module - "${ffmpeg_bin}" "${ffprobe_bin}" <<'JS'
import { execFileSync } from 'node:child_process'
import { assessLinuxFfmpegCapabilities } from './scripts/lib/ffmpeg-linux-pin.mjs'
import { verifyTrimmedRuntimeCapabilities } from './scripts/lib/ffmpeg-trimmed-flags.mjs'

const [ffmpegBin, ffprobeBin] = process.argv.slice(2)
const run = (bin, args) =>
  execFileSync(bin, args, { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] })

const versionOutput = run(ffmpegBin, ['-version'])
if (versionOutput.includes('--disable-x86asm')) {
  throw new Error('Refusing Linux FFmpeg built with --disable-x86asm (NASM SIMD is required)')
}
const encodersOutput = run(ffmpegBin, ['-hide_banner', '-encoders'])
const decodersOutput = run(ffmpegBin, ['-hide_banner', '-decoders'])
const filtersOutput = run(ffmpegBin, ['-hide_banner', '-filters'])
const muxersOutput = run(ffmpegBin, ['-hide_banner', '-muxers'])
const demuxersOutput = run(ffmpegBin, ['-hide_banner', '-demuxers'])
const bitstreamFiltersOutput = run(ffmpegBin, ['-hide_banner', '-bsfs'])
const protocolsOutput = run(ffmpegBin, ['-hide_banner', '-protocols'])

const cap = assessLinuxFfmpegCapabilities({
  versionOutput,
  encodersOutput,
  filtersOutput,
  muxersOutput,
  demuxersOutput,
  bitstreamFiltersOutput
})
if (!cap.ok) {
  throw new Error(`Linux FFmpeg capability gate failed:\n  - ${cap.problems.join('\n  - ')}`)
}
verifyTrimmedRuntimeCapabilities({
  platform: 'linux',
  encodersOutput,
  decodersOutput,
  filtersOutput,
  muxersOutput,
  demuxersOutput,
  bitstreamFiltersOutput,
  protocolsOutput
})
// Real libopenh264 encode proof
execFileSync(
  ffmpegBin,
  [
    '-hide_banner', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'color=c=black:s=128x72:r=30',
    '-frames:v', '3', '-an',
    '-c:v', 'libopenh264', '-profile:v', 'high', '-rc_mode', 'bitrate', '-b:v', '1000k',
    '-f', 'null', '-'
  ],
  { stdio: ['ignore', 'ignore', 'pipe'] }
)
// Verify ffprobe runs cleanly
run(ffprobeBin, ['-version'])
// Verify zero unbundled DT_NEEDED entries on both binaries
const allowedNeeded = new Set([
  'libc.so.6',
  'libm.so.6',
  'libdl.so.2',
  'libpthread.so.0',
  'librt.so.1',
  'libmvec.so.1',
  'libgcc_s.so.1',
  'ld-linux-x86-64.so.2'
])
for (const bin of [ffmpegBin, ffprobeBin]) {
  const dyn = run('readelf', ['-d', bin])
  for (const line of dyn.split('\n')) {
    const m = /Shared library: \[([^\]]+)\]/.exec(line)
    if (m && !allowedNeeded.has(m[1])) {
      throw new Error(`${bin} has unexpected DT_NEEDED: ${m[1]}`)
    }
  }
}
JS
}

if [[ "${FORCE}" != "1" ]] && verify_staged_bundle >/dev/null 2>&1; then
  echo "Pinned trimmed Linux FFmpeg already verified at ${OUT_DIR}/bin/ffmpeg"
  exit 0
fi

download_pinned() {
  local url="$1"
  local sha="$2"
  local dest="$3"
  mkdir -p "$(dirname "${dest}")"
  if [[ -f "${dest}" ]] && [[ "$(sha256sum "${dest}" | awk '{print $1}')" == "${sha}" ]]; then
    return 0
  fi
  echo "[build-ffmpeg-linux] downloading ${url}"
  rm -f "${dest}.part"
  curl -fL --retry 3 --retry-delay 2 "${url}" -o "${dest}.part"
  local actual
  actual="$(sha256sum "${dest}.part" | awk '{print $1}')"
  if [[ "${actual}" != "${sha}" ]]; then
    rm -f "${dest}.part"
    echo "Checksum mismatch for ${url}: expected ${sha}, got ${actual}" >&2
    exit 1
  fi
  mv "${dest}.part" "${dest}"
}

# Always compile FFmpeg + deps with GCC/G++ (ignoring CC=clang-21 set by CI for
# webrtc-sys) so -static-libstdc++ and OpenH264 flags stay deterministic.
CC_BIN="${FFMPEG_CC:-gcc}"
CXX_BIN="${FFMPEG_CXX:-g++}"

FFMPEG_TAR="${SRC_DIR}/ffmpeg-${FFMPEG_VERSION}.tar.xz"
OPENSSL_TAR="${SRC_DIR}/openssl-${OPENSSL_VERSION}.tar.gz"
OPENH264_TAR="${SRC_DIR}/openh264-${OPENH264_VERSION}.tar.gz"
DAV1D_TAR="${SRC_DIR}/dav1d-${DAV1D_VERSION}.tar.xz"
ZLIB_TAR="${SRC_DIR}/zlib-${ZLIB_VERSION}.tar.gz"

download_pinned "${FFMPEG_URL}" "${FFMPEG_SHA}" "${FFMPEG_TAR}"
download_pinned "${OPENSSL_URL}" "${OPENSSL_SHA}" "${OPENSSL_TAR}"
download_pinned "${OPENH264_URL}" "${OPENH264_SHA}" "${OPENH264_TAR}"
download_pinned "${DAV1D_URL}" "${DAV1D_SHA}" "${DAV1D_TAR}"
download_pinned "${ZLIB_URL}" "${ZLIB_SHA}" "${ZLIB_TAR}"

rm -rf "${BUILD_ROOT}"
mkdir -p "${BUILD_ROOT}" "${TOOLS_PREFIX}/bin" "${DEPS_PREFIX}/lib/pkgconfig"
export PATH="${TOOLS_PREFIX}/bin:${PATH}"

# 0. Ensure NASM (required for x86 SIMD in OpenH264, dav1d, and FFmpeg — never
# silently fall back to non-SIMD builds). If the host lacks `nasm`, build the
# pinned source tarball into ${TOOLS_PREFIX}/bin/nasm.
if ! command -v nasm >/dev/null 2>&1; then
  echo "[build-ffmpeg-linux] nasm not found on PATH; building pinned nasm ${NASM_VERSION}"
  NASM_TAR="${SRC_DIR}/nasm-${NASM_VERSION}.tar.xz"
  download_pinned "${NASM_URL}" "${NASM_SHA}" "${NASM_TAR}"
  tar -xJf "${NASM_TAR}" -C "${BUILD_ROOT}"
  (
    cd "${BUILD_ROOT}/nasm-${NASM_VERSION}"
    CC="${CC_BIN}" ./configure --prefix="${TOOLS_PREFIX}" >/dev/null
    make -j"${JOBS}" nasm >/dev/null
    install -m 755 nasm "${TOOLS_PREFIX}/bin/nasm"
  )
fi
echo "[build-ffmpeg-linux] using $(nasm --version)"

# Ensure meson and ninja for dav1d (CI installs meson + ninja-build; local dev
# boxes with uv can run them transparently via uvx).
if ! command -v meson >/dev/null 2>&1; then
  if command -v uvx >/dev/null 2>&1; then
    cat > "${TOOLS_PREFIX}/bin/meson" <<'SH'
#!/usr/bin/env bash
exec uvx --from meson meson "$@"
SH
    chmod 755 "${TOOLS_PREFIX}/bin/meson"
  else
    echo "build-ffmpeg-linux: meson is required to build dav1d (install meson and ninja-build)." >&2
    exit 1
  fi
fi
if ! command -v ninja >/dev/null 2>&1; then
  if command -v uvx >/dev/null 2>&1; then
    cat > "${TOOLS_PREFIX}/bin/ninja" <<'SH'
#!/usr/bin/env bash
exec uvx --from ninja ninja "$@"
SH
    chmod 755 "${TOOLS_PREFIX}/bin/ninja"
  else
    echo "build-ffmpeg-linux: ninja is required to build dav1d (install meson and ninja-build)." >&2
    exit 1
  fi
fi

# 1. Static zlib
echo "[build-ffmpeg-linux] building static zlib ${ZLIB_VERSION}"
tar -xzf "${ZLIB_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/zlib-${ZLIB_VERSION}"
  CC="${CC_BIN}" CFLAGS="-O2 -fPIC -ffunction-sections -fdata-sections" \
    ./configure --prefix="${DEPS_PREFIX}" --static >/dev/null
  make -j"${JOBS}" >/dev/null
  make install >/dev/null
)

# 2. Static OpenSSL 3 (Apache-2.0, for rtmps TLS)
echo "[build-ffmpeg-linux] building static OpenSSL ${OPENSSL_VERSION}"
tar -xzf "${OPENSSL_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/openssl-${OPENSSL_VERSION}"
  CC="${CC_BIN}" ./Configure linux-x86_64 no-shared no-tests no-docs no-apps \
    --prefix="${DEPS_PREFIX}" --libdir=lib --openssldir=/etc/ssl \
    -O2 -fPIC -ffunction-sections -fdata-sections >/dev/null
  make -j"${JOBS}" build_libs >/dev/null
  make install_dev >/dev/null
)

# 3. Static OpenH264 (BSD-2-Clause, software H.264 encoder with NASM SIMD)
echo "[build-ffmpeg-linux] building static OpenH264 ${OPENH264_VERSION}"
tar -xzf "${OPENH264_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/openh264-${OPENH264_VERSION}"
  make -j"${JOBS}" CC="${CC_BIN}" CXX="${CXX_BIN}" ARCH=x86_64 \
    PREFIX="${DEPS_PREFIX}" CFLAGS_OPT="-O2 -fPIC -ffunction-sections -fdata-sections" \
    libopenh264.a openh264-static.pc >/dev/null
  mkdir -p "${DEPS_PREFIX}/include/wels" "${DEPS_PREFIX}/lib/pkgconfig"
  cp codec/api/wels/*.h "${DEPS_PREFIX}/include/wels/"
  cp libopenh264.a "${DEPS_PREFIX}/lib/"
  cat > "${DEPS_PREFIX}/lib/pkgconfig/openh264.pc" <<PC
prefix=${DEPS_PREFIX}
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: OpenH264
Description: OpenH264 static library
Version: ${OPENH264_VERSION}
Libs: -L\${libdir} -lopenh264 -lpthread -lm
Cflags: -I\${includedir}
PC
)

# 4. Static dav1d (BSD-2-Clause, software AV1 decoder with NASM SIMD)
echo "[build-ffmpeg-linux] building static dav1d ${DAV1D_VERSION}"
tar -xJf "${DAV1D_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/dav1d-${DAV1D_VERSION}"
  CC="${CC_BIN}" CFLAGS="-O2 -fPIC -ffunction-sections -fdata-sections" \
    meson setup build \
      --default-library=static \
      --buildtype=release \
      --prefix="${DEPS_PREFIX}" \
      --libdir=lib \
      -Denable_tools=false \
      -Denable_tests=false \
      -Denable_examples=false \
      -Denable_docs=false \
      -Denable_asm=true >/dev/null
  ninja -C build -j"${JOBS}" >/dev/null
  ninja -C build install >/dev/null
)

# 5. Lazy dlopen shims for libva, libva-drm, libdrm, libpulse, libpulse-simple
echo "[build-ffmpeg-linux] generating lazy dlopen shims (libva, libdrm, libpulse)"
node "${REPO_ROOT}/scripts/lib/gen-linux-dlopen-shim.mjs" --pkg libva --soname libva.so.2 --out-dir "${DEPS_PREFIX}" --cc "${CC_BIN}"
node "${REPO_ROOT}/scripts/lib/gen-linux-dlopen-shim.mjs" --pkg libva-drm --soname libva-drm.so.2 --out-dir "${DEPS_PREFIX}" --cc "${CC_BIN}"
node "${REPO_ROOT}/scripts/lib/gen-linux-dlopen-shim.mjs" --pkg libdrm --soname libdrm.so.2 --out-dir "${DEPS_PREFIX}" --cc "${CC_BIN}"
node "${REPO_ROOT}/scripts/lib/gen-linux-dlopen-shim.mjs" --pkg libpulse --soname libpulse.so.0 --out-dir "${DEPS_PREFIX}" --cc "${CC_BIN}"
node "${REPO_ROOT}/scripts/lib/gen-linux-dlopen-shim.mjs" --pkg libpulse-simple --soname libpulse-simple.so.0 --out-dir "${DEPS_PREFIX}" --cc "${CC_BIN}"

# 6. Trimmed static LGPL FFmpeg 8.1.2 (always with x86asm SIMD)
echo "[build-ffmpeg-linux] configuring and building trimmed LGPL FFmpeg ${FFMPEG_VERSION}"
tar -xJf "${FFMPEG_TAR}" -C "${BUILD_ROOT}"
FFMPEG_SRC="${BUILD_ROOT}/ffmpeg-${FFMPEG_VERSION}"
FFMPEG_OBJ="${BUILD_ROOT}/ffmpeg-obj"
FFMPEG_INST="${BUILD_ROOT}/ffmpeg-inst"
mkdir -p "${FFMPEG_OBJ}" "${FFMPEG_INST}"

mapfile -t TRIMMED_FLAGS < <(node "${REPO_ROOT}/scripts/lib/ffmpeg-trimmed-flags.mjs" --platform linux)

# Note: statically link libstdc++ into ffmpeg so openh264 (C++) adds zero
# libstdc++.so.6 DT_NEEDED dependency (keeping GLIBCXX off the ffmpeg binary).
(
  cd "${FFMPEG_OBJ}"
  export PKG_CONFIG_LIBDIR="${DEPS_PREFIX}/lib/pkgconfig"
  export PKG_CONFIG_PATH=""
  "${FFMPEG_SRC}/configure" \
    --prefix="${FFMPEG_INST}" \
    --cc="${CC_BIN}" \
    --cxx="${CXX_BIN}" \
    --ld="${CXX_BIN}" \
    --pkg-config-flags="--static" \
    --extra-cflags="-O2 -ffunction-sections -fdata-sections -I${DEPS_PREFIX}/include" \
    --extra-ldflags="-Wl,--gc-sections -static-libstdc++ -L${DEPS_PREFIX}/lib" \
    --extra-libs="-lpthread -ldl -lm" \
    "${TRIMMED_FLAGS[@]}" \
    2>&1 | tee "${BUILD_ROOT}/configure.log"
  node "${REPO_ROOT}/scripts/lib/ffmpeg-trimmed-flags.mjs" --check-configure-log "${BUILD_ROOT}/configure.log"
  make -j"${JOBS}" >/dev/null
  make install >/dev/null
)

strip --strip-all "${FFMPEG_INST}/bin/ffmpeg" "${FFMPEG_INST}/bin/ffprobe"

# Stage into vendor/ffmpeg/linux-x64
STAGE_TMP="${OUT_DIR}.partial"
rm -rf "${STAGE_TMP}"
mkdir -p "${STAGE_TMP}/bin" "${STAGE_TMP}/licenses"
cp "${FFMPEG_INST}/bin/ffmpeg" "${STAGE_TMP}/bin/ffmpeg"
cp "${FFMPEG_INST}/bin/ffprobe" "${STAGE_TMP}/bin/ffprobe"
chmod 755 "${STAGE_TMP}/bin/ffmpeg" "${STAGE_TMP}/bin/ffprobe"

cp "${FFMPEG_SRC}/COPYING.LGPLv3" "${STAGE_TMP}/LICENSE.txt"
cp "${FFMPEG_SRC}/COPYING.LGPLv2.1" "${STAGE_TMP}/licenses/COPYING.LGPLv2.1"
cp "${FFMPEG_SRC}/COPYING.LGPLv3" "${STAGE_TMP}/licenses/COPYING.LGPLv3"
cp "${FFMPEG_SRC}/LICENSE.md" "${STAGE_TMP}/licenses/LICENSE-FFmpeg.md"
cp "${BUILD_ROOT}/openssl-${OPENSSL_VERSION}/LICENSE.txt" "${STAGE_TMP}/licenses/LICENSE-OpenSSL-Apache-2.0.txt"
cp "${BUILD_ROOT}/openh264-${OPENH264_VERSION}/LICENSE" "${STAGE_TMP}/licenses/LICENSE-OpenH264-BSD-2-Clause.txt"
cp "${BUILD_ROOT}/dav1d-${DAV1D_VERSION}/COPYING" "${STAGE_TMP}/licenses/LICENSE-dav1d-BSD-2-Clause.txt"
cp "${BUILD_ROOT}/zlib-${ZLIB_VERSION}/LICENSE" "${STAGE_TMP}/licenses/LICENSE-zlib.txt"

cat > "${STAGE_TMP}/NOTICE.txt" <<NOTICE
This product includes FFmpeg and FFprobe as separate executables built from
source without --enable-gpl and without --enable-nonfree, with --enable-version3
(LGPL version 3) to permit statically linking OpenSSL.

Statically linked third-party libraries:
- OpenSSL ${OPENSSL_VERSION} (Apache-2.0): licenses/LICENSE-OpenSSL-Apache-2.0.txt
- OpenH264 ${OPENH264_VERSION} (BSD-2-Clause): licenses/LICENSE-OpenH264-BSD-2-Clause.txt
- dav1d ${DAV1D_VERSION} (BSD-2-Clause): licenses/LICENSE-dav1d-BSD-2-Clause.txt
- zlib ${ZLIB_VERSION} (zlib): licenses/LICENSE-zlib.txt
NOTICE

cat > "${STAGE_TMP}/SOURCE.txt" <<SOURCE
Trimmed LGPL FFmpeg and FFprobe (Linux x64) for Videorc.
Videorc trimmed recipe SHA-256: ${RECIPE_SHA}

FFmpeg ${FFMPEG_VERSION}: ${FFMPEG_URL} (SHA-256 ${FFMPEG_SHA})
OpenSSL ${OPENSSL_VERSION}: ${OPENSSL_URL} (SHA-256 ${OPENSSL_SHA})
OpenH264 ${OPENH264_VERSION}: ${OPENH264_URL} (SHA-256 ${OPENH264_SHA})
dav1d ${DAV1D_VERSION}: ${DAV1D_URL} (SHA-256 ${DAV1D_SHA})
zlib ${ZLIB_VERSION}: ${ZLIB_URL} (SHA-256 ${ZLIB_SHA})

Build script: scripts/build-ffmpeg-linux.sh
Flags: scripts/lib/ffmpeg-trimmed-flags.mjs (--platform linux)
SOURCE

"${STAGE_TMP}/bin/ffmpeg" -version > "${STAGE_TMP}/BUILD-CONFIG.txt"

rm -rf "${OUT_DIR}"
mv "${STAGE_TMP}" "${OUT_DIR}"

verify_staged_bundle
echo "Linux trimmed FFmpeg verified at ${OUT_DIR}:"
ls -lh "${OUT_DIR}/bin/ffmpeg" "${OUT_DIR}/bin/ffprobe"
