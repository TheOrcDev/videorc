// Every Mach-O Videorc ships must start on the oldest macOS the app says it
// supports. dyld refuses a binary whose LC_BUILD_VERSION minos is newer than
// the running system, so an ffmpeg built with minos 26.0 inside an app whose
// Info.plist says LSMinimumSystemVersion 12.0 installs fine on macOS 12-25 and
// then cannot record or stream there. Clang stamps the build host's own macOS
// as minos when nothing sets a deployment target, and Homebrew's static
// archives carry the Homebrew host's, which is how 0.38.4 shipped it.
//
// This module holds the one deployment target the native builds use and the
// pure parse/compare logic; scripts/check-macos-minos.mjs is its CLI, and the
// GPUI package step and packaged-app check run the bundle scan.

import fs from 'node:fs'
import path from 'node:path'

/**
 * The oldest macOS Videorc runs on: Electron 39's floor and the GPUI bundle's
 * `LSMinimumSystemVersion`. The ffmpeg, OpenSSL and libsrt builds compile for
 * it. Raising it drops users; do it only with the owner's call, and only once a
 * release is out whose updater reads the feed's `minimumSystemVersion` (W99):
 * older ones would swap a working app for one that does not open.
 */
export const MACOS_MINIMUM_SYSTEM_VERSION = '12.0'

/** `12`, `12.0`, `12.0.1` as numbers, or null. */
export function parseMacosVersion(text) {
  if (typeof text !== 'string') return null
  const match = /^(\d+)(?:\.(\d+))?(?:\.(\d+))?$/.exec(text.trim())
  if (!match) return null
  return [Number(match[1]), Number(match[2] ?? 0), Number(match[3] ?? 0)]
}

/** Negative, zero or positive as `a` is older than, equal to or newer than `b`. */
export function compareMacosVersions(a, b) {
  const left = parseMacosVersion(a)
  const right = parseMacosVersion(b)
  if (!left || !right) throw new Error(`not a macOS version: ${!left ? a : b}`)
  for (let index = 0; index < 3; index += 1) {
    if (left[index] !== right[index]) return left[index] - right[index]
  }
  return 0
}

/**
 * The minimum macOS of each slice in `otool -arch all -l` output. A slice is
 * one header line (`file:`, `file (architecture arm64):`, or an archive
 * member `lib.a(member.o):`) and the load commands under it. Each slice:
 * `{ slice, platform, minos }`, where `minos` comes from LC_BUILD_VERSION or
 * the older LC_VERSION_MIN_MACOSX, and is null when the slice has neither.
 */
export function minosFromOtool(text) {
  const slices = []
  let current = null
  let pending = null
  for (const raw of text.split('\n')) {
    const line = raw.trim()
    if (line === '') continue
    if (!raw.startsWith(' ') && line.endsWith(':') && !line.startsWith('Load command')) {
      const header = line.slice(0, -1)
      const arch = /\(architecture ([^)]+)\)$/.exec(header)
      const member = /\(([^()]+)\)$/.exec(header)
      current = {
        slice: arch ? arch[1] : member ? member[1] : 'thin',
        platform: null,
        minos: null
      }
      slices.push(current)
      pending = null
      continue
    }
    if (!current) continue
    if (line.startsWith('Load command')) {
      pending = null
      continue
    }
    const [key, value] = line.split(/\s+/, 2)
    if (key === 'cmd') {
      pending =
        value === 'LC_BUILD_VERSION'
          ? 'build'
          : value === 'LC_VERSION_MIN_MACOSX'
            ? 'versionMin'
            : null
      if (pending === 'versionMin') current.platform = 'MACOS'
      continue
    }
    if (pending === 'build' && key === 'platform') {
      current.platform = value === '1' ? 'MACOS' : value
    } else if (pending === 'build' && key === 'minos') {
      current.minos = value
    } else if (pending === 'versionMin' && key === 'version') {
      current.minos = value
    }
  }
  return slices
}

/**
 * Problems, in words, for objects `[{ label, floor, slices }]`: an object
 * with no slices or no stated minimum, one built for another platform, or a
 * slice whose minos is newer than `floor` (its bundle's
 * `LSMinimumSystemVersion`). Fail closed: unknown counts as a problem.
 */
export function minosProblems(objects) {
  const problems = []
  for (const object of objects) {
    if (!parseMacosVersion(object.floor)) {
      problems.push(
        `${object.label}: its bundle states no LSMinimumSystemVersion (${JSON.stringify(object.floor ?? null)}), so its floor is unknown`
      )
      continue
    }
    if (!object.slices || object.slices.length === 0) {
      problems.push(`${object.label}: otool read no Mach-O slices from it`)
      continue
    }
    for (const slice of object.slices) {
      const where = slice.slice === 'thin' ? object.label : `${object.label} (${slice.slice})`
      if (slice.platform !== 'MACOS') {
        problems.push(`${where}: built for platform ${slice.platform ?? 'unknown'}, not macOS`)
      } else if (!parseMacosVersion(slice.minos)) {
        problems.push(`${where}: states no minimum macOS (minos ${slice.minos ?? 'missing'})`)
      } else if (compareMacosVersions(slice.minos, object.floor) > 0) {
        problems.push(
          `${where}: needs macOS ${slice.minos}, newer than its floor ${object.floor} (LSMinimumSystemVersion); rebuild it with MACOSX_DEPLOYMENT_TARGET=${object.floor}`
        )
      }
    }
  }
  return problems
}

/** Each object's distinct minos values for a report: `{ label: '12.0 / 13.0' }`. */
export function minosSummary(objects) {
  return Object.fromEntries(
    objects.map((object) => [
      object.label,
      [...new Set((object.slices ?? []).map((slice) => slice.minos ?? 'none'))].join(' / ')
    ])
  )
}

/**
 * Whether the first bytes of a file are a Mach-O header: thin 32/64-bit in
 * either byte order, or a fat header with a believable slice count (Java
 * class files share 0xcafebabe and carry their version where the count is).
 */
export function isMachOHeader(bytes) {
  if (!bytes || bytes.length < 8) return false
  const magic = bytes.readUInt32BE(0)
  if ([0xfeedface, 0xcefaedfe, 0xfeedfacf, 0xcffaedfe].includes(magic)) return true
  if (magic === 0xcafebabe || magic === 0xcafebabf) {
    const count = bytes.readUInt32BE(4)
    return count > 0 && count < 20
  }
  return false
}

/**
 * The `Contents/Info.plist` of the innermost bundle holding `file`, walking up
 * from its folder no higher than `bundleRoot` (an `.app`). A system extension
 * inside the app answers with its own plist, so it is held to its own floor.
 */
export function owningInfoPlist(file, bundleRoot, { exists }) {
  const stop = path.resolve(bundleRoot)
  let dir = path.dirname(path.resolve(file))
  // Inside the bundle only: a sibling such as `Videorc.app.partial` shares the
  // prefix but is not under it.
  while (dir === stop || dir.startsWith(stop + path.sep)) {
    if (path.basename(dir) === 'Contents') {
      const plist = path.join(dir, 'Info.plist')
      if (exists(plist)) return plist
    }
    if (dir === stop) break
    dir = path.dirname(dir)
  }
  return null
}

/** Every regular Mach-O file under `dir` (symlinks are not followed). */
export function findMachOFiles(dir, fsOps = fs) {
  const found = []
  const header = Buffer.alloc(8)
  const visit = (folder) => {
    for (const entry of fsOps.readdirSync(folder, { withFileTypes: true })) {
      const full = path.join(folder, entry.name)
      if (entry.isDirectory()) {
        visit(full)
      } else if (entry.isFile()) {
        const handle = fsOps.openSync(full, 'r')
        try {
          const read = fsOps.readSync(handle, header, 0, 8, 0)
          if (read === 8 && isMachOHeader(header)) found.push(full)
        } finally {
          fsOps.closeSync(handle)
        }
      }
    }
  }
  visit(dir)
  return found.sort()
}

/**
 * Every Mach-O object in the `.app` at `appPath`, each with its floor (the
 * `LSMinimumSystemVersion` of its innermost bundle) and its slices. `readOtool`
 * returns `otool -arch all -l` text for a file and `readMinimum` a plist's
 * `LSMinimumSystemVersion` (or null).
 */
export function scanBundleMinos(appPath, { readOtool, readMinimum, fsOps = fs }) {
  const floors = new Map()
  return findMachOFiles(appPath, fsOps).map((file) => {
    const plist = owningInfoPlist(file, appPath, { exists: fsOps.existsSync })
    if (plist && !floors.has(plist)) floors.set(plist, readMinimum(plist))
    return {
      label: path
        .relative(path.dirname(path.resolve(appPath)), file)
        .split(path.sep)
        .join('/'),
      floor: plist ? floors.get(plist) : null,
      slices: minosFromOtool(readOtool(file))
    }
  })
}
