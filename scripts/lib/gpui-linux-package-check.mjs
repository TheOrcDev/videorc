// Plan 260 S5.1c: what `check:gpui-packaged-app` holds a Linux GPUI package
// to, as pure functions over facts the script reads (the macOS checks are
// `gpui-macos-bundle.mjs`'s). The package must be what Electron's Linux
// users install: one x64 AppImage named `Videorc-<version>-linux-x64.AppImage`
// on electron-builder's pinned type2-runtime, with its `.sha256` sidecar, and
// inside it the layout the GPUI app reads at run time
// (`gpui-linux-package.mjs`).

import { appImageDesktopEntryProblems } from './packaged-app-hardening.mjs'
import { inspectBundledOauthBinary } from './release-bundled-oauth.mjs'
import {
  APPIMAGE_ICON,
  APPIMAGE_TOOLSET,
  APP_RUN,
  BACKEND,
  BRIDGE,
  DESKTOP_FILE,
  DESKTOP_ICON_FILE,
  DIR_ICON,
  EXECUTABLE,
  MANAGED_KEY,
  URL_MIME_TYPE,
  appImageFileName,
  isPackageVersion
} from './gpui-linux-package.mjs'
import { LINUX_LIBRARY, LINUX_RESOURCES_DIR } from './onnxruntime-pin.mjs'

/**
 * The oldest glibc a package may need: Ubuntu 24.04's 2.39, the box Electron's
 * Linux AppImage is built on and accepted against (docs/distribution.md,
 * plan 257). A build on a newer distro (Arch: 2.44) needs symbols Ubuntu
 * 24.04 lacks and stops at `version 'GLIBC_2.4x' not found` there.
 */
export const GLIBC_FLOOR = '2.39'

/**
 * The newest libstdc++ symbol version a shipped library may need: Ubuntu
 * 24.04's libstdc++6 (GCC 14) defines up to GLIBCXX_3.4.33 (plan 278 F3a).
 */
export const GLIBCXX_FLOOR = '3.4.33'

/**
 * A string only a debug GPUI build carries: the parity-proof seeds
 * (`os-integration-parity-seed` and the rest) are debug-only smoke seams.
 * Measured on Warchief 2026-12-05: 33 hits in a debug `Videorc`, none in a
 * release one.
 */
export const DEBUG_BUILD_MARKER = 'parity-seed'

/** The squashfs superblock magic (`hsqs`), right after the runtime. */
export const SQUASHFS_MAGIC = 'hsqs'

/** Files every package carries, relative to the AppDir root. */
export const REQUIRED_FILES = Object.freeze([
  EXECUTABLE,
  BACKEND,
  BRIDGE,
  APP_RUN,
  DESKTOP_FILE,
  DESKTOP_ICON_FILE,
  DIR_ICON,
  APPIMAGE_ICON,
  'resources/videorc-logo.png',
  'resources/sounds/starter/manifest.json',
  'resources/licenses/rnnoise-rs/LICENSE.txt',
  'resources/ffmpeg/bin/ffmpeg',
  'resources/ffmpeg/bin/ffprobe',
  'resources/ffmpeg/LICENSE.txt',
  'resources/ffmpeg/SOURCE.txt',
  'resources/ffmpeg/BUILD-CONFIG.txt',
  // Plan 278 F3a: the one ONNX Runtime, loaded by its exact path.
  `${LINUX_RESOURCES_DIR}/${LINUX_LIBRARY}`,
  `${LINUX_RESOURCES_DIR}/LICENSE`,
  `${LINUX_RESOURCES_DIR}/ThirdPartyNotices.txt`,
  `${LINUX_RESOURCES_DIR}/SOURCE.txt`
])

/** Folders that must hold at least one file matching `pattern`. */
export const REQUIRED_FOLDERS = Object.freeze([
  { folder: 'resources/background-assets/bundled/', pattern: /\.webp$/ },
  { folder: 'resources/buddy-assets/bundled/', pattern: /./ },
  { folder: 'resources/sounds/starter/', pattern: /\.ogg$/ }
])

/** The ELF programs in a package: all x86-64, all executable. */
export const ELF_PROGRAMS = Object.freeze([
  EXECUTABLE,
  BACKEND,
  BRIDGE,
  'resources/ffmpeg/bin/ffmpeg',
  'resources/ffmpeg/bin/ffprobe'
])

/**
 * The shared libraries a package ships (plan 278 F3a): each is held to the
 * glibc and libstdc++ floors and may only search its own folder.
 */
export const SHARED_LIBRARIES = Object.freeze([`${LINUX_RESOURCES_DIR}/${LINUX_LIBRARY}`])

/** What a package is missing. `files`: every path in it, `/`-separated. */
export function layoutProblems(files) {
  const present = new Set(files)
  const problems = []
  for (const file of REQUIRED_FILES) {
    if (!present.has(file)) problems.push(`missing ${file}`)
  }
  for (const { folder, pattern } of REQUIRED_FOLDERS) {
    const found = [...present].some(
      (file) => file.startsWith(folder) && pattern.test(file.slice(folder.length))
    )
    if (!found) problems.push(`nothing in ${folder} (${pattern})`)
  }
  return problems
}

/**
 * An ELF header's facts from its first 20 bytes: 64-bit little-endian and
 * the machine (`e_machine` 0x3e is x86-64).
 */
export function elfFacts(header) {
  const elf =
    header.length >= 20 &&
    header[0] === 0x7f &&
    header[1] === 0x45 &&
    header[2] === 0x4c &&
    header[3] === 0x46
  if (!elf) return { elf: false }
  const class64 = header[4] === 2
  const littleEndian = header[5] === 1
  const machine = littleEndian ? header[18] | (header[19] << 8) : (header[18] << 8) | header[19]
  return { elf: true, class64, littleEndian, machine }
}

export function elfProblems(name, facts, mode) {
  if (!facts.elf) return [`${name} is not an ELF program`]
  const problems = []
  if (!facts.class64 || !facts.littleEndian || facts.machine !== 0x3e) {
    problems.push(`${name} is not x86-64 (machine 0x${facts.machine?.toString(16)})`)
  }
  if ((mode & 0o111) === 0) problems.push(`${name} is not executable`)
  return problems
}

/** `[major, minor]` for `x.y`, else null. */
export function parseGlibcVersion(text) {
  const match = /^(\d+)\.(\d+)$/.exec(String(text ?? ''))
  return match ? [Number(match[1]), Number(match[2])] : null
}

/**
 * Every `GLIBC_x.y[.z]` version a program's dynamic section names, oldest
 * first. Read from the bytes (the version-need strings sit in `.dynstr`),
 * searched as bytes: a debug `Videorc` is over 1.5 GB, past the longest
 * string Node makes.
 */
export function glibcVersions(bytes) {
  const buffer = Buffer.isBuffer(bytes) ? bytes : Buffer.from(String(bytes), 'latin1')
  const seen = new Map()
  const prefix = Buffer.from('GLIBC_')
  for (let at = buffer.indexOf(prefix); at !== -1; at = buffer.indexOf(prefix, at + 1)) {
    const tail = buffer.subarray(at + prefix.length, at + prefix.length + 16).toString('latin1')
    const match = /^(\d+)\.(\d+)(?:\.(\d+))?(?![\d.])/.exec(tail)
    if (!match) continue
    const parts = [Number(match[1]), Number(match[2]), Number(match[3] ?? 0)]
    seen.set(parts.join('.'), parts)
  }
  return [...seen.values()].sort((a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2])
}

/** Why a program needs a glibc newer than `floor` (`x.y`). */
export function glibcProblems(name, versions, floor = GLIBC_FLOOR) {
  const limit = parseGlibcVersion(floor)
  if (!limit) throw new Error(`not a glibc version: ${floor}`)
  const newest = versions.at(-1)
  if (!newest) return []
  const over = newest[0] > limit[0] || (newest[0] === limit[0] && newest[1] > limit[1])
  return over
    ? [
        `${name} needs GLIBC_${newest.slice(0, newest[2] ? 3 : 2).join('.')}, newer than ${floor} (Ubuntu 24.04): build it on Ubuntu 24.04 as Electron's AppImage is`
      ]
    : []
}

/**
 * Every `GLIBCXX_x.y.z` version a library's dynamic section names, oldest
 * first (searched as bytes, as [`glibcVersions`] does).
 */
export function glibcxxVersions(bytes) {
  const buffer = Buffer.isBuffer(bytes) ? bytes : Buffer.from(String(bytes), 'latin1')
  const seen = new Map()
  const prefix = Buffer.from('GLIBCXX_')
  for (let at = buffer.indexOf(prefix); at !== -1; at = buffer.indexOf(prefix, at + 1)) {
    const tail = buffer.subarray(at + prefix.length, at + prefix.length + 16).toString('latin1')
    const match = /^(\d+)\.(\d+)(?:\.(\d+))?(?![\d.])/.exec(tail)
    if (!match) continue
    const parts = [Number(match[1]), Number(match[2]), Number(match[3] ?? 0)]
    seen.set(parts.join('.'), parts)
  }
  return [...seen.values()].sort((a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2])
}

/** Why a library needs a libstdc++ newer than `floor` (`x.y.z`). */
export function glibcxxProblems(name, versions, floor = GLIBCXX_FLOOR) {
  const limit = /^(\d+)\.(\d+)\.(\d+)$/.exec(String(floor))?.slice(1).map(Number)
  if (!limit) throw new Error(`not a GLIBCXX version: ${floor}`)
  const newest = versions.at(-1)
  if (!newest) return []
  const over = newest[0] - limit[0] || newest[1] - limit[1] || newest[2] - limit[2]
  return over > 0
    ? [`${name} needs GLIBCXX_${newest.join('.')}, newer than ${floor} (Ubuntu 24.04's libstdc++)`]
    : []
}

/**
 * The RUNPATH and RPATH entries of an ELF64 little-endian file, from its
 * dynamic section and the string table that section links to. `null` when
 * the file is not one (or is cut short).
 */
export function elfSearchPaths(bytes) {
  const buffer = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes)
  const facts = elfFacts(buffer.subarray(0, 20))
  if (!facts.elf || !facts.class64 || !facts.littleEndian || buffer.length < 64) return null
  const sectionsAt = Number(buffer.readBigUInt64LE(0x28))
  const sectionSize = buffer.readUInt16LE(0x3a)
  const sectionCount = buffer.readUInt16LE(0x3c)
  if (sectionSize < 64 || sectionsAt + sectionSize * sectionCount > buffer.length) return null
  const section = (index) => {
    const at = sectionsAt + index * sectionSize
    return {
      type: buffer.readUInt32LE(at + 4),
      offset: Number(buffer.readBigUInt64LE(at + 24)),
      size: Number(buffer.readBigUInt64LE(at + 32)),
      link: buffer.readUInt32LE(at + 40)
    }
  }
  const SHT_DYNAMIC = 6
  const DT_NULL = 0n
  const DT_RPATH = 15n
  const DT_RUNPATH = 29n
  const found = { runpath: [], rpath: [] }
  for (let index = 0; index < sectionCount; index += 1) {
    const dynamic = section(index)
    if (dynamic.type !== SHT_DYNAMIC) continue
    if (dynamic.link >= sectionCount) return null
    const strings = section(dynamic.link)
    const inFile = ({ offset, size }) => offset + size <= buffer.length
    if (!inFile(dynamic) || !inFile(strings)) return null
    const table = buffer.subarray(strings.offset, strings.offset + strings.size)
    for (let at = dynamic.offset; at + 16 <= dynamic.offset + dynamic.size; at += 16) {
      const tag = buffer.readBigInt64LE(at)
      if (tag === DT_NULL) break
      if (tag !== DT_RUNPATH && tag !== DT_RPATH) continue
      const start = Number(buffer.readBigUInt64LE(at + 8))
      const end = table.indexOf(0, start)
      if (start >= table.length || end === -1) return null
      const entries = table.toString('utf8', start, end).split(':').filter(Boolean)
      found[tag === DT_RUNPATH ? 'runpath' : 'rpath'].push(...entries)
    }
  }
  return found
}

/** Why a library's search path reaches outside its own folder. */
export function searchPathProblems(name, paths) {
  if (!paths) return [`${name} is not a 64-bit little-endian ELF library`]
  const problems = []
  for (const [kind, entries] of Object.entries(paths)) {
    for (const entry of entries) {
      const inside = /^\$(ORIGIN|\{ORIGIN\})(\/|$)/.test(entry)
      if (!inside || entry.split('/').includes('..')) {
        problems.push(
          `${name} has ${kind.toUpperCase()} ${entry}: a shipped library may only search $ORIGIN`
        )
      }
    }
  }
  return problems
}

/**
 * Plan 278 F3a: everything a shipped `.so` is held to: x86-64, the glibc
 * and libstdc++ floors, and a search path inside its own folder.
 */
export function sharedLibraryProblems(
  name,
  bytes,
  { glibcFloor = GLIBC_FLOOR, glibcxxFloor = GLIBCXX_FLOOR } = {}
) {
  const facts = elfFacts(Buffer.from(bytes).subarray(0, 20))
  const problems = []
  if (!facts.elf) return [`${name} is not an ELF library`]
  if (!facts.class64 || !facts.littleEndian || facts.machine !== 0x3e) {
    problems.push(`${name} is not x86-64 (machine 0x${facts.machine?.toString(16)})`)
  }
  problems.push(...glibcProblems(name, glibcVersions(bytes), glibcFloor))
  problems.push(...glibcxxProblems(name, glibcxxVersions(bytes), glibcxxFloor))
  problems.push(...searchPathProblems(name, elfSearchPaths(bytes)))
  return problems
}

/** The `[Desktop Entry]` group's keys (the first value of each). */
export function desktopEntryKeys(text) {
  const keys = {}
  let inMainGroup = false
  for (const rawLine of String(text ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (line.startsWith('[')) {
      inMainGroup = line === '[Desktop Entry]'
    } else if (inMainGroup && line.includes('=') && !line.startsWith('#')) {
      const key = line.slice(0, line.indexOf('=')).trim()
      if (!(key in keys)) keys[key] = line.slice(line.indexOf('=') + 1).trim()
    }
  }
  return keys
}

/**
 * The bundled `videorc.desktop`: the launcher entry AppImage tools install,
 * as Electron's bundled one is. It must not carry the managed marker: the
 * app overwrites only entries that do, and one a tool installed is the
 * tool's.
 */
export function packageDesktopEntryProblems(text, { version }) {
  if (typeof text !== 'string') return [`the package has no ${DESKTOP_FILE}`]
  const keys = desktopEntryKeys(text)
  const problems = [...appImageDesktopEntryProblems(text)]
  const expect = (key, value) => {
    if (keys[key] !== value) {
      problems.push(`${DESKTOP_FILE} ${key}=${keys[key] ?? '(none)'}, expected ${value}`)
    }
  }
  expect('Type', 'Application')
  expect('Name', 'Videorc')
  expect('Icon', 'videorc')
  if (MANAGED_KEY in keys) {
    problems.push(
      `${DESKTOP_FILE} carries ${MANAGED_KEY}: an entry a tool installs from it would be overwritten by the app`
    )
  }
  if (version) expect('X-AppImage-Version', version)
  const exec = (keys.Exec ?? '').split(/\s+/)
  if (![EXECUTABLE, APP_RUN].includes(exec[0])) {
    problems.push(`${DESKTOP_FILE} Exec=${keys.Exec ?? '(none)'} does not run ${EXECUTABLE}`)
  }
  if (!exec.includes('%U')) problems.push(`${DESKTOP_FILE} Exec does not pass links (%U)`)
  if (!(keys.MimeType ?? '').split(';').includes(URL_MIME_TYPE)) {
    problems.push(`${DESKTOP_FILE} does not handle ${URL_MIME_TYPE}`)
  }
  return problems
}

/** AppRun: a script that execs the GPUI app beside it. */
export function appRunProblems(text) {
  if (typeof text !== 'string') return [`the package has no ${APP_RUN}`]
  const problems = []
  if (!text.startsWith('#!')) problems.push(`${APP_RUN} is not a script`)
  if (!text.includes(`/${EXECUTABLE}"`)) problems.push(`${APP_RUN} does not run ${EXECUTABLE}`)
  if (text.includes('--no-sandbox')) problems.push(`${APP_RUN} passes --no-sandbox`)
  return problems
}

/**
 * The AppImage file itself: its name, the pinned runtime as its first bytes,
 * the squashfs right after it, and the `.sha256` sidecar.
 */
export function appImageFileProblems({
  fileName,
  version,
  mode,
  runtimeSha256,
  magicAfterRuntime,
  sha256,
  sidecarText
}) {
  const problems = []
  if (version && isPackageVersion(version) && fileName !== appImageFileName(version)) {
    problems.push(`the AppImage is named ${fileName}, expected ${appImageFileName(version)}`)
  }
  if ((mode & 0o111) === 0) problems.push('the AppImage is not executable')
  if (runtimeSha256 !== APPIMAGE_TOOLSET.runtimeSha256) {
    problems.push(
      `the AppImage does not start with electron-builder's type2-runtime ${APPIMAGE_TOOLSET.version} (sha256 ${runtimeSha256})`
    )
  }
  if (magicAfterRuntime !== SQUASHFS_MAGIC) {
    problems.push(`no squashfs after the runtime (found ${JSON.stringify(magicAfterRuntime)})`)
  }
  if (sidecarText === null || sidecarText === undefined) {
    problems.push(`no ${fileName}.sha256 beside the AppImage`)
  } else if (sidecarText.trim() !== `${sha256}  ${fileName}`) {
    problems.push(`${fileName}.sha256 does not match the AppImage`)
  }
  return problems
}

/**
 * Why the check must not extract an AppImage, or null when it may.
 * Extracting runs the file's own runtime (`--appimage-extract`), so only
 * electron-builder's pinned runtime is run, with a squashfs after it; any
 * other file is reported, never run.
 */
export function extractRefusal({ runtimeSha256, magicAfterRuntime }) {
  if (runtimeSha256 !== APPIMAGE_TOOLSET.runtimeSha256) {
    return `not extracted: its first ${APPIMAGE_TOOLSET.runtimeSize} bytes are not electron-builder's pinned type2-runtime ${APPIMAGE_TOOLSET.version}, so it is not run`
  }
  if (magicAfterRuntime !== SQUASHFS_MAGIC) {
    return 'not extracted: no squashfs follows the runtime'
  }
  return null
}

/** `version` from the bundled entry, for a check given no `--version`. */
export function packageVersionFromDesktopEntry(text) {
  const version = desktopEntryKeys(text)['X-AppImage-Version']
  return isPackageVersion(version) ? version : null
}

/**
 * Plan 262 B6: what `--release` adds on Linux. A shippable Linux AppImage
 * cannot waive the Ubuntu 24.04 glibc floor (`--allow-newer-glibc`) and must
 * carry all bundled OAuth credentials compiled into `videorc-backend`
 * (presence and byte length only; never prints secret values).
 */
export function linuxReleaseProblems({
  allowNewerGlibc = false,
  backendBinary = null,
  env = process.env
}) {
  const problems = []
  if (allowNewerGlibc) {
    problems.push(
      '--allow-newer-glibc is refused with --release: a Linux release must meet the Ubuntu 24.04 glibc floor.'
    )
  }
  const oauth = inspectBundledOauthBinary({
    binary: backendBinary,
    binaryLabel: BACKEND,
    env
  })
  problems.push(...oauth.problems)
  return { problems, bundledOauth: oauth.summary }
}
