#!/usr/bin/env bash
# Plan 280 B5: builds Videorc's trimmed static LGPL FFmpeg 8.1.2 for Windows x64
# under MSYS2 UCRT64 (the same toolchain already provisioned in Windows CI for
# scripts/build-ffmpeg-capture-windows.sh).
#
# Uses Windows Schannel for TLS/rtmps (no OpenSSL needed), MediaFoundation for
# h264_mf/hevc_mf, Direct3D 11 (`ddagrab` + D3D11VA), Intel oneVPL (`libvpl` for
# `h264_qsv`), DirectShow/gdigrab for capture, and statically linked zlib +
# Cisco OpenH264 (BSD-2-Clause) + VideoLAN dav1d (BSD-2-Clause), linked with
# `-static` so ffmpeg.exe and ffprobe.exe import ONLY Windows system DLLs
# (W199 PE import gate). Preserves any existing `bin/ffmpeg-capture.exe` and
# `capture/` inside `vendor/ffmpeg/windows-x64`.
set -euo pipefail

[[ "${MSYSTEM:-}" == UCRT64 ]] || { echo 'Use MSYS2 UCRT64 to build trimmed Windows FFmpeg.' >&2; exit 1; }

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"
NODE_EXE="$(cygpath -u "${VIDEORC_NODE_EXECUTABLE:?Pass VIDEORC_NODE_EXECUTABLE from the wrapper}")"
PIN_PATH="${REPO_ROOT}/vendor/ffmpeg/trimmed-pin.json"
SRC_DIR="${REPO_ROOT}/vendor/ffmpeg/_src"
BUILD_ROOT="${REPO_ROOT}/vendor/ffmpeg/_build/windows-x64"
DEPS_PREFIX="${BUILD_ROOT}/deps"
OUT_DIR="${REPO_ROOT}/vendor/ffmpeg/windows-x64"
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 4)}"
FORCE="${FFMPEG_REBUILD:-0}"
for arg in "$@"; do
  if [[ "$arg" == "--force" ]]; then FORCE=1; fi
done

pin_field() {
  "${NODE_EXE}" -e 'const p = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")); const keys = process.argv[2].split("."); let v = p; for (const k of keys) v = v[k]; console.log(v);' "${PIN_PATH}" "$1"
}

FFMPEG_VERSION="$(pin_field ffmpeg.version)"
FFMPEG_URL="$(pin_field ffmpeg.url)"
FFMPEG_SHA="$(pin_field ffmpeg.sha256)"

OPENH264_VERSION="$(pin_field openh264.version)"
OPENH264_URL="$(pin_field openh264.url)"
OPENH264_SHA="$(pin_field openh264.sha256)"

DAV1D_VERSION="$(pin_field dav1d.version)"
DAV1D_URL="$(pin_field dav1d.url)"
DAV1D_SHA="$(pin_field dav1d.sha256)"

LIBVPL_VERSION="$(pin_field libvpl.version)"
LIBVPL_URL="$(pin_field libvpl.url)"
LIBVPL_SHA="$(pin_field libvpl.sha256)"

ZLIB_VERSION="$(pin_field zlib.version)"
ZLIB_URL="$(pin_field zlib.url)"
ZLIB_SHA="$(pin_field zlib.sha256)"

RECIPE_SHA="$(cat "${PIN_PATH}" "${REPO_ROOT}/scripts/lib/ffmpeg-trimmed-flags.mjs" "${REPO_ROOT}/scripts/build-ffmpeg-windows.sh" "${REPO_ROOT}/scripts/build-ffmpeg-windows.mjs" | sha256sum | awk '{print $1}')"

verify_staged_bundle() {
  local ffmpeg_exe="${OUT_DIR}/bin/ffmpeg.exe"
  local ffprobe_exe="${OUT_DIR}/bin/ffprobe.exe"
  [[ -f "${ffmpeg_exe}" && -f "${ffprobe_exe}" && -f "${OUT_DIR}/SOURCE.txt" && -f "${OUT_DIR}/LICENSE.txt" && -f "${OUT_DIR}/BUILD-CONFIG.txt" ]] || return 1
  grep -q "^Videorc trimmed recipe SHA-256: ${RECIPE_SHA}$" "${OUT_DIR}/SOURCE.txt" 2>/dev/null || return 1
  "${NODE_EXE}" --input-type=module - "$(cygpath -w "${ffmpeg_exe}")" "$(cygpath -w "${ffprobe_exe}")" <<'JS'
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { parsePe, runtimeProblems } from './scripts/lib/windows-pe-imports.mjs'
import { probeWindowsFfmpegCapabilities } from './scripts/lib/windows-ffmpeg-capabilities.mjs'
import { verifyTrimmedRuntimeCapabilities } from './scripts/lib/ffmpeg-trimmed-flags.mjs'

const [ffmpegExe, ffprobeExe] = process.argv.slice(2)
const run = (flag) =>
  execFileSync(ffmpegExe, ['-hide_banner', flag], {
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe']
  })
const cap = probeWindowsFfmpegCapabilities(ffmpegExe, { execFileSync })
if (!cap.ok) {
  throw new Error(`Windows FFmpeg capability gate failed: missing ${cap.missing.join(', ')}`)
}
const version = execFileSync(ffmpegExe, ['-version'], { encoding: 'utf8' })
if (/--enable-(?:gpl|nonfree)/.test(version)) {
  throw new Error('Refusing GPL/nonfree Windows FFmpeg build')
}
if (version.includes('--disable-x86asm')) {
  throw new Error('Refusing Windows FFmpeg built with --disable-x86asm')
}
verifyTrimmedRuntimeCapabilities({
  platform: 'windows',
  encodersOutput: run('-encoders'),
  decodersOutput: run('-decoders'),
  filtersOutput: run('-filters'),
  muxersOutput: run('-muxers'),
  demuxersOutput: run('-demuxers'),
  bitstreamFiltersOutput: run('-bsfs'),
  protocolsOutput: run('-protocols')
})
execFileSync(
  ffmpegExe,
  [
    '-hide_banner', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'color=c=black:s=128x72:r=30',
    '-frames:v', '3', '-an',
    '-c:v', 'libopenh264', '-profile:v', 'high', '-rc_mode', 'bitrate', '-b:v', '1000k',
    '-f', 'null', '-'
  ],
  { stdio: ['ignore', 'ignore', 'pipe'] }
)
execFileSync(ffprobeExe, ['-version'], { stdio: ['ignore', 'ignore', 'pipe'] })
const forbiddenMinGW = /^(?:libgcc_s|libstdc\+\+|libwinpthread|zlib1|libopenh264|libdav1d|libvpl)/i
for (const bin of [ffmpegExe, ffprobeExe]) {
  const parsed = parsePe(readFileSync(bin))
  const probs = runtimeProblems(bin, parsed, { forbidVcRuntime: true, forbidUcrtApiSets: false })
  if (probs.length > 0) throw new Error(probs.join('; '))
  const bad = [...parsed.imports, ...parsed.delayImports].filter((dll) => forbiddenMinGW.test(dll))
  if (bad.length > 0) {
    throw new Error(`${bin} depends on unbundled MinGW/third-party DLLs: ${bad.join(', ')}`)
  }
}
JS
}

if [[ "${FORCE}" != "1" ]] && verify_staged_bundle >/dev/null 2>&1; then
  echo "Pinned trimmed Windows FFmpeg already verified at ${OUT_DIR}/bin/ffmpeg.exe"
  exit 0
fi

for tool in nasm meson ninja cmake pkgconf; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "build-ffmpeg-windows: missing MSYS2 UCRT64 tool '${tool}' (install mingw-w64-ucrt-x86_64-{gcc,pkgconf,nasm,meson,ninja,cmake})." >&2
    exit 1
  fi
done

download_pinned() {
  local url="$1"
  local sha="$2"
  local dest="$3"
  mkdir -p "$(dirname "${dest}")"
  if [[ -f "${dest}" ]] && [[ "$(sha256sum "${dest}" | awk '{print $1}')" == "${sha}" ]]; then
    return 0
  fi
  echo "[build-ffmpeg-windows] downloading ${url}"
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

FFMPEG_TAR="${SRC_DIR}/ffmpeg-${FFMPEG_VERSION}.tar.xz"
OPENH264_TAR="${SRC_DIR}/openh264-${OPENH264_VERSION}.tar.gz"
DAV1D_TAR="${SRC_DIR}/dav1d-${DAV1D_VERSION}.tar.xz"
LIBVPL_TAR="${SRC_DIR}/libvpl-${LIBVPL_VERSION}.tar.gz"
ZLIB_TAR="${SRC_DIR}/zlib-${ZLIB_VERSION}.tar.gz"

download_pinned "${FFMPEG_URL}" "${FFMPEG_SHA}" "${FFMPEG_TAR}"
download_pinned "${OPENH264_URL}" "${OPENH264_SHA}" "${OPENH264_TAR}"
download_pinned "${DAV1D_URL}" "${DAV1D_SHA}" "${DAV1D_TAR}"
download_pinned "${LIBVPL_URL}" "${LIBVPL_SHA}" "${LIBVPL_TAR}"
download_pinned "${ZLIB_URL}" "${ZLIB_SHA}" "${ZLIB_TAR}"

rm -rf "${BUILD_ROOT}"
mkdir -p "${BUILD_ROOT}" "${DEPS_PREFIX}/include" "${DEPS_PREFIX}/lib/pkgconfig"
DEPS_WIN="$(cygpath -m "${DEPS_PREFIX}")"

# 1. Static zlib
echo "[build-ffmpeg-windows] building static zlib ${ZLIB_VERSION}"
tar -xzf "${ZLIB_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/zlib-${ZLIB_VERSION}"
  make -j"${JOBS}" -f win32/Makefile.gcc \
    CFLAGS="-O2 -ffunction-sections -fdata-sections -D_WIN32_WINNT=0x0A00 -DWINVER=0x0A00" \
    libz.a >/dev/null
  cp libz.a "${DEPS_PREFIX}/lib/"
  cp zlib.h zconf.h "${DEPS_PREFIX}/include/"
  cat > "${DEPS_PREFIX}/lib/pkgconfig/zlib.pc" <<PC
prefix=${DEPS_WIN}
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: zlib
Description: zlib static library
Version: ${ZLIB_VERSION}
Libs: -L\${libdir} -lz
Cflags: -I\${includedir}
PC
)

# 2. Static OpenH264 (BSD-2-Clause, with NASM SIMD)
echo "[build-ffmpeg-windows] building static OpenH264 ${OPENH264_VERSION}"
tar -xzf "${OPENH264_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/openh264-${OPENH264_VERSION}"
  make -j"${JOBS}" OS=mingw_nt ARCH=x86_64 \
    CFLAGS_OPT="-O2 -ffunction-sections -fdata-sections" \
    libopenh264.a >/dev/null
  mkdir -p "${DEPS_PREFIX}/include/wels"
  cp codec/api/wels/*.h "${DEPS_PREFIX}/include/wels/"
  cp libopenh264.a "${DEPS_PREFIX}/lib/"
  cat > "${DEPS_PREFIX}/lib/pkgconfig/openh264.pc" <<PC
prefix=${DEPS_WIN}
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: OpenH264
Description: OpenH264 static library
Version: ${OPENH264_VERSION}
Libs: -L\${libdir} -lopenh264 -lm
Cflags: -I\${includedir}
PC
)

# 3. Static dav1d (BSD-2-Clause, software AV1 decoder with NASM SIMD)
echo "[build-ffmpeg-windows] building static dav1d ${DAV1D_VERSION}"
tar -xJf "${DAV1D_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/dav1d-${DAV1D_VERSION}"
  CFLAGS="-O2 -ffunction-sections -fdata-sections -D_WIN32_WINNT=0x0A00 -DWINVER=0x0A00" \
    meson setup build \
      --default-library=static \
      --buildtype=release \
      --prefix="${DEPS_WIN}" \
      --libdir=lib \
      -Denable_tools=false \
      -Denable_tests=false \
      -Denable_examples=false \
      -Denable_docs=false \
      -Denable_asm=true >/dev/null
  ninja -C build -j"${JOBS}" >/dev/null
  ninja -C build install >/dev/null
  cat > "${DEPS_PREFIX}/lib/pkgconfig/dav1d.pc" <<PC
prefix=${DEPS_WIN}
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: libdav1d
Description: AV1 decoding library
Version: ${DAV1D_VERSION}
Libs: -L\${libdir} -ldav1d
Cflags: -I\${includedir}
PC
)

# 4. Static Intel oneVPL dispatcher (MIT, for h264_qsv)
echo "[build-ffmpeg-windows] building static libvpl ${LIBVPL_VERSION}"
tar -xzf "${LIBVPL_TAR}" -C "${BUILD_ROOT}"
(
  cd "${BUILD_ROOT}/libvpl-${LIBVPL_VERSION}"
  cmake -S . -B build -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_TESTS=OFF \
    -DBUILD_EXAMPLES=OFF \
    -DINSTALL_EXAMPLES=OFF \
    -DCMAKE_INSTALL_PREFIX="${DEPS_WIN}" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_C_FLAGS="-O2 -ffunction-sections -fdata-sections -D_WIN32_WINNT=0x0A00 -DWINVER=0x0A00" \
    -DCMAKE_CXX_FLAGS="-O2 -ffunction-sections -fdata-sections -D_WIN32_WINNT=0x0A00 -DWINVER=0x0A00" >/dev/null
  ninja -C build -j"${JOBS}" >/dev/null
  ninja -C build install >/dev/null
  cat > "${DEPS_PREFIX}/lib/pkgconfig/vpl.pc" <<PC
prefix=${DEPS_WIN}
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: Intel(R) Video Processing Library
Description: Accelerated video decode, encode, and frame processing capabilities on Intel(R) GPUs
Version: ${LIBVPL_VERSION}
Libs: -L\${libdir} -lvpl -lstdc++ -lole32 -lgdi32 -luuid -ladvapi32
Cflags: -I\${includedir} -I\${includedir}/vpl
PC
)

# 5. Trimmed static LGPL FFmpeg 8.1.2
echo "[build-ffmpeg-windows] configuring and building trimmed LGPL FFmpeg ${FFMPEG_VERSION}"
tar -xJf "${FFMPEG_TAR}" -C "${BUILD_ROOT}"
FFMPEG_SRC="${BUILD_ROOT}/ffmpeg-${FFMPEG_VERSION}"
FFMPEG_OBJ="${BUILD_ROOT}/ffmpeg-obj"
FFMPEG_INST="${BUILD_ROOT}/ffmpeg-inst"
mkdir -p "${FFMPEG_OBJ}" "${FFMPEG_INST}"

mapfile -t TRIMMED_FLAGS < <("${NODE_EXE}" "$(cygpath -w "${REPO_ROOT}/scripts/lib/ffmpeg-trimmed-flags.mjs")" --platform windows | tr -d '\r')

(
  cd "${FFMPEG_OBJ}"
  export PKG_CONFIG_LIBDIR="${DEPS_WIN}/lib/pkgconfig"
  export PKG_CONFIG_PATH=""
  "${FFMPEG_SRC}/configure" \
    --prefix="${FFMPEG_INST}" \
    --arch=x86_64 \
    --target-os=mingw32 \
    --ld=g++ \
    --pkg-config-flags="--static" \
    --extra-cflags="-O2 -ffunction-sections -fdata-sections -D_WIN32_WINNT=0x0A00 -DWINVER=0x0A00 -I${DEPS_WIN}/include" \
    --extra-ldflags="-static -Wl,--gc-sections -L${DEPS_WIN}/lib" \
    "${TRIMMED_FLAGS[@]}" \
    2>&1 | tee "${BUILD_ROOT}/configure.log"
  "${NODE_EXE}" "$(cygpath -w "${REPO_ROOT}/scripts/lib/ffmpeg-trimmed-flags.mjs")" \
    --check-configure-log "$(cygpath -w "${BUILD_ROOT}/configure.log")"
  make -j"${JOBS}" >/dev/null
  make install >/dev/null
)

strip --strip-all "${FFMPEG_INST}/bin/ffmpeg.exe" "${FFMPEG_INST}/bin/ffprobe.exe"

mkdir -p "${OUT_DIR}/bin" "${OUT_DIR}/licenses"
cp "${FFMPEG_INST}/bin/ffmpeg.exe" "${OUT_DIR}/bin/ffmpeg.exe"
cp "${FFMPEG_INST}/bin/ffprobe.exe" "${OUT_DIR}/bin/ffprobe.exe"
cp "${FFMPEG_SRC}/COPYING.LGPLv2.1" "${OUT_DIR}/LICENSE.txt"
cp "${FFMPEG_SRC}/COPYING.LGPLv2.1" "${OUT_DIR}/licenses/COPYING.LGPLv2.1"
cp "${FFMPEG_SRC}/COPYING.LGPLv3" "${OUT_DIR}/licenses/COPYING.LGPLv3"
cp "${FFMPEG_SRC}/LICENSE.md" "${OUT_DIR}/licenses/LICENSE-FFmpeg.md"
cp "${BUILD_ROOT}/openh264-${OPENH264_VERSION}/LICENSE" "${OUT_DIR}/licenses/LICENSE-OpenH264-BSD-2-Clause.txt"
cp "${BUILD_ROOT}/dav1d-${DAV1D_VERSION}/COPYING" "${OUT_DIR}/licenses/LICENSE-dav1d-BSD-2-Clause.txt"
cp "${BUILD_ROOT}/libvpl-${LIBVPL_VERSION}/LICENSE" "${OUT_DIR}/licenses/LICENSE-libvpl-MIT.txt"
cp "${BUILD_ROOT}/zlib-${ZLIB_VERSION}/LICENSE" "${OUT_DIR}/licenses/LICENSE-zlib.txt"

cat > "${OUT_DIR}/NOTICE.txt" <<NOTICE
This product includes FFmpeg and FFprobe as separate executables built from
source without --enable-gpl and without --enable-nonfree (LGPL v2.1+).

Statically linked third-party libraries:
- OpenH264 ${OPENH264_VERSION} (BSD-2-Clause): licenses/LICENSE-OpenH264-BSD-2-Clause.txt
- dav1d ${DAV1D_VERSION} (BSD-2-Clause): licenses/LICENSE-dav1d-BSD-2-Clause.txt
- Intel libvpl ${LIBVPL_VERSION} (MIT): licenses/LICENSE-libvpl-MIT.txt
- zlib ${ZLIB_VERSION} (zlib): licenses/LICENSE-zlib.txt
NOTICE

cat > "${OUT_DIR}/SOURCE.txt" <<SOURCE
Trimmed LGPL FFmpeg and FFprobe (Windows x64) for Videorc.
Videorc trimmed recipe SHA-256: ${RECIPE_SHA}

FFmpeg ${FFMPEG_VERSION}: ${FFMPEG_URL} (SHA-256 ${FFMPEG_SHA})
OpenH264 ${OPENH264_VERSION}: ${OPENH264_URL} (SHA-256 ${OPENH264_SHA})
dav1d ${DAV1D_VERSION}: ${DAV1D_URL} (SHA-256 ${DAV1D_SHA})
libvpl ${LIBVPL_VERSION}: ${LIBVPL_URL} (SHA-256 ${LIBVPL_SHA})
zlib ${ZLIB_VERSION}: ${ZLIB_URL} (SHA-256 ${ZLIB_SHA})

Build script: scripts/build-ffmpeg-windows.sh
Flags: scripts/lib/ffmpeg-trimmed-flags.mjs (--platform windows)
SOURCE

"${OUT_DIR}/bin/ffmpeg.exe" -version > "${OUT_DIR}/BUILD-CONFIG.txt"

verify_staged_bundle
echo "Windows trimmed FFmpeg verified at ${OUT_DIR}:"
ls -lh "${OUT_DIR}/bin/ffmpeg.exe" "${OUT_DIR}/bin/ffprobe.exe"
