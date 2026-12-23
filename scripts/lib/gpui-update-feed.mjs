// The GPUI app's update files (plan 260 S5.2): from a built app (macOS) or a built
// installer (Windows), the update archive and the feed file the updater reads,
// written to a local folder. The one place the feed's format is written: the
// rehearsals' fake feed (`fake-update-feed.mjs`) uses it too, so a rehearsal and a
// release can never disagree.
//
// The shape is electron-builder's `latest-mac.yml` / `latest.yml`: `version`,
// `files` (`url`, `sha512` in base64, `size`), `path`, `sha512`, `releaseDate`,
// and on macOS `minimumSystemVersion`.
// What the app reads is pinned by `crates/videorc-updater/src/feed.rs` (its real
// feeds, and a golden of this generator's output in
// `protocol-fixtures/gpui-update-feed/`, which a Rust test parses with the
// updater's own reader).
//
// Nothing here signs, notarises, uploads or publishes. Sign and staple the app
// (and sign the installer) BEFORE it comes here: the digest and size are of the
// bytes as they are now, and a file changed afterwards fails the updater's check.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  copyFileSync,
  createReadStream,
  existsSync,
  mkdirSync,
  statSync,
  writeFileSync
} from 'node:fs'
import { basename, join, resolve } from 'node:path'

import { isWindowsPe } from './gpui-windows-bundle.mjs'

export const MACOS_FEED_FILE = 'latest-mac.yml'
export const WINDOWS_FEED_FILE = 'latest.yml'

/** SHA-512 of `bytes`, base64: the feed's digest. */
export function sha512Base64(bytes) {
  return createHash('sha512').update(bytes).digest('base64')
}

/** `{ size, sha512 }` of a file, read as a stream (an app archive is hundreds of MB). */
export function fileDigest(file) {
  return new Promise((resolve, reject) => {
    const hash = createHash('sha512')
    const stream = createReadStream(file)
    stream.on('data', (chunk) => hash.update(chunk))
    stream.on('error', reject)
    stream.on('end', () => resolve({ size: statSync(file).size, sha512: hash.digest('base64') }))
  })
}

/**
 * The GPUI feed's version: a plain `x.y.z`. electron-updater switches to a
 * prerelease's own channel file, and ignores build metadata when it compares, so a
 * tag or metadata can never be what puts the GPUI app above the bridge build
 * (review I7).
 */
export function isPlainVersion(version) {
  return typeof version === 'string' && /^\d+\.\d+\.\d+$/.test(version)
}

function requirePlainVersion(version) {
  if (!isPlainVersion(version)) {
    throw new Error(
      `the GPUI feed's version is a plain x.y.z (no prerelease tag, no build metadata), got ${JSON.stringify(version)}`
    )
  }
}

/** `Videorc-<version>-mac-<arch>.zip`: the name the web route serves and the updater asks for. */
export function macUpdateFileName(version, archSuffix) {
  requirePlainVersion(version)
  if (!['arm64', 'x64', 'universal'].includes(archSuffix)) {
    throw new Error(`unknown architecture ${JSON.stringify(archSuffix)}`)
  }
  return `Videorc-${version}-mac-${archSuffix}.zip`
}

/** `Videorc-<version>-win-x64.exe`. */
export function windowsUpdateFileName(version) {
  requirePlainVersion(version)
  return `Videorc-${version}-win-x64.exe`
}

/** The name's suffix for what `lipo -archs` says: arm64, x64 or universal. */
export function archSuffixFromLipo(archs) {
  const set = new Set(String(archs).trim().split(/\s+/).filter(Boolean))
  const arm = set.has('arm64')
  const intel = set.has('x86_64')
  if (arm && intel) return 'universal'
  if (arm && set.size === 1) return 'arm64'
  if (intel && set.size === 1) return 'x64'
  throw new Error(`unsupported architectures ${JSON.stringify([...set])}`)
}

/**
 * A macOS version as the feed's `minimumSystemVersion` has it: its kernel's.
 * electron-updater compares that field with `os.release()`, which on macOS 13 is
 * 22, so a plain `13.0` would hold nobody back. Apple went from 15 to 26. A point
 * release is refused, not rounded: kernels count those differently (13.1 is 22.2),
 * and rounding down would offer the update to a Mac that cannot open it.
 */
export function macosKernelVersion(macos) {
  const major = Number(/^(\d+)(?:\.0){0,2}$/.exec(macos)?.[1])
  if (major >= 11 && major <= 15) return `${major + 9}.0.0`
  if (major >= 26) return `${major - 1}.0.0`
  throw new Error(`${JSON.stringify(macos)} is not a whole macOS version (13.0)`)
}

/**
 * The feed file, from digests. `files` are `{ name, size, sha512 }`; `path` names
 * the one the updater downloads (default: the first).
 *
 * @param {{version:string, files:{name:string,size:number,sha512:string}[], path?:string, releaseDate:string, minimumMacos?:string}} release
 */
export function updateInfoYamlFromDigests({ version, files, path, releaseDate, minimumMacos }) {
  if (files.length === 0) throw new Error('a release names at least one file')
  const primary = path ?? files[0].name
  const entry = files.find((file) => file.name === primary)
  if (!entry) throw new Error(`path ${primary} is not one of the files`)
  for (const file of files) {
    if (!Number.isSafeInteger(file.size) || file.size <= 0) {
      throw new Error(`${file.name}: size must be a positive integer, got ${file.size}`)
    }
    // A SHA-512 is 64 bytes; the updater refuses anything else.
    if (Buffer.from(file.sha512, 'base64').length !== 64) {
      throw new Error(`${file.name}: sha512 is not a base64 SHA-512`)
    }
  }
  const lines = [`version: ${version}`, 'files:']
  for (const file of files) {
    lines.push(`  - url: ${file.name}`, `    sha512: ${file.sha512}`, `    size: ${file.size}`)
  }
  lines.push(`path: ${primary}`, `sha512: ${entry.sha512}`, `releaseDate: '${releaseDate}'`)
  if (minimumMacos) lines.push(`minimumSystemVersion: ${macosKernelVersion(minimumMacos)}`)
  return `${lines.join('\n')}\n`
}

/** The same, from the bytes themselves (rehearsals serve small in-memory files). */
export function updateInfoYaml({
  version,
  files,
  path,
  releaseDate = '2026-11-28T12:00:00.000Z',
  minimumMacos
}) {
  return updateInfoYamlFromDigests({
    version,
    files: files.map((file) => ({
      name: file.name,
      size: file.bytes.length,
      sha512: sha512Base64(file.bytes)
    })),
    path,
    releaseDate,
    minimumMacos
  })
}

const run = (command, args) =>
  execFileSync(command, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim()

function refuseToOverwrite(paths, force) {
  if (force) return
  const present = paths.filter((path) => existsSync(path))
  if (present.length > 0) {
    throw new Error(
      `${present.join(', ')} already exists: a release's bytes are never overwritten (pass --force for a scratch folder)`
    )
  }
}

/**
 * macOS: zips a built `Videorc.app` and writes `latest-mac.yml` beside it.
 *
 * The zip is `ditto -c -k --keepParent` of the app, as electron-builder makes
 * Electron's: the archive Squirrel.Mac unpacks and swaps in. Zip the app AFTER it
 * is signed, notarised and stapled.
 *
 * @returns {Promise<{version:string, zip:string, feed:string, files:object[]}>}
 */
export async function buildMacUpdate({
  app,
  out,
  version,
  arch: archOverride,
  releaseDate,
  force = false,
  log = () => {}
}) {
  if (process.platform !== 'darwin')
    throw new Error('The macOS update archive is made on macOS (ditto, plutil).')
  const plist = join(app, 'Contents', 'Info.plist')
  if (!existsSync(plist)) throw new Error(`${app} is not an app bundle (no Contents/Info.plist)`)
  const read = (key) => run('plutil', ['-extract', key, 'raw', plist])
  const bundleVersion = read('CFBundleShortVersionString')
  if (version && version !== bundleVersion) {
    throw new Error(`--version ${version} is not the app's own version ${bundleVersion}`)
  }
  const feedVersion = version ?? bundleVersion
  requirePlainVersion(feedVersion)
  // The app's own word for the oldest macOS it opens on, so the feed can never
  // promise more than the app holds.
  const minimumMacos = read('LSMinimumSystemVersion')
  const executable = join(app, 'Contents', 'MacOS', read('CFBundleExecutable'))
  // The name's architecture is read from the app's own executable; a stand-in
  // that is not Mach-O (a rehearsal's payload) names it instead.
  const arch = archOverride ?? archSuffixFromLipo(run('lipo', ['-archs', executable]))
  const name = macUpdateFileName(feedVersion, arch)
  mkdirSync(out, { recursive: true })
  const zip = join(out, name)
  const feed = join(out, MACOS_FEED_FILE)
  refuseToOverwrite([zip, feed], force)
  log(`zipping ${basename(app)} (${bundleVersion}, ${arch}) as ${name}`)
  run('ditto', ['-c', '-k', '--keepParent', app, zip])
  const digest = await fileDigest(zip)
  const files = [{ name, ...digest }]
  writeFileSync(
    feed,
    updateInfoYamlFromDigests({
      version: feedVersion,
      files,
      releaseDate: releaseDate ?? new Date().toISOString(),
      minimumMacos
    })
  )
  log(`wrote ${feed} (${digest.size} bytes, sha512 ${digest.sha512.slice(0, 12)}...)`)
  return { version: feedVersion, zip, feed, files }
}

/**
 * Windows: copies a built installer into `out` under its feed name and writes
 * `latest.yml` beside it. Run it on the SIGNED installer: the digest is of these
 * bytes, and signing changes them.
 *
 * @returns {Promise<{version:string, installer:string, feed:string, files:object[]}>}
 */
export async function buildWindowsUpdate({
  installer,
  out,
  version,
  releaseDate,
  force = false,
  log = () => {}
}) {
  if (!existsSync(installer)) throw new Error(`${installer} does not exist`)
  const fromName = /^Videorc-(\d+\.\d+\.\d+)-win-x64\.exe$/.exec(basename(installer))?.[1]
  const feedVersion = version ?? fromName
  if (!feedVersion) {
    throw new Error(
      `${basename(installer)} is not named Videorc-<x.y.z>-win-x64.exe; pass --version to name the release`
    )
  }
  requirePlainVersion(feedVersion)
  if (fromName && fromName !== feedVersion) {
    throw new Error(`--version ${feedVersion} is not the installer's own version ${fromName}`)
  }
  if (!isWindowsPe(installer))
    throw new Error(`${installer} is not a Windows executable (no PE header)`)
  const name = windowsUpdateFileName(feedVersion)
  mkdirSync(out, { recursive: true })
  const target = join(out, name)
  const feed = join(out, WINDOWS_FEED_FILE)
  // An installer already sitting in `out` under its feed name is used as it is.
  const inPlace = resolve(installer) === resolve(target)
  refuseToOverwrite(inPlace ? [feed] : [target, feed], force)
  if (inPlace) {
    log(`${name} is already in ${out}`)
  } else {
    copyFileSync(installer, target)
  }
  const digest = await fileDigest(target)
  const files = [{ name, ...digest }]
  writeFileSync(
    feed,
    updateInfoYamlFromDigests({
      version: feedVersion,
      files,
      releaseDate: releaseDate ?? new Date().toISOString()
    })
  )
  log(`wrote ${feed} (${digest.size} bytes, sha512 ${digest.sha512.slice(0, 12)}...)`)
  return { version: feedVersion, installer: target, feed, files }
}
