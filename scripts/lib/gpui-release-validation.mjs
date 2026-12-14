// The GPUI app in the macOS release validator (plan 260 S5.5; the release guide's
// "Build, sign, notarise, check": `.claude/skills/videorc-release/gpui.md`).
//
// `release:validate:macos` knew only Electron's artifacts. With `--app gpui` it
// validates a GPUI release candidate without publishing anything:
//
// - the notarised, stapled `Videorc.app` and DMG: delegated to
//   `check-gpui-packaged-app --release --notarized` (every code object signed by
//   the Developer ID of the team with the hardened runtime, the layout whole,
//   entitlements exact, `stapler validate`, Gatekeeper's `Notarized Developer ID`,
//   and `--bridge-version`), see `gpuiPackagedAppArgs`;
// - the update pair `feed:gpui` wrote: `latest-mac.yml` and the zip it names, see
//   `checkGpuiFeedDir`: the feed's shape, the zip's SHA-512 and size, the app inside
//   the zip (its version, stapled, notarised), the version the release is, and the
//   rule that the GPUI release is a plain x.y.z strictly above the bridge build.
//
// Everything pure takes its inputs as arguments, so the tests run anywhere; the
// two probes that need macOS (`zippedAppVersion`, `zippedAppNotarization`) are
// defaults the caller may replace.
import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import yaml from 'js-yaml'

import { bridgeHandoffProblems } from './gpui-bridge-version.mjs'
import {
  MACOS_FEED_FILE,
  fileDigest,
  isPlainVersion,
  macUpdateFileName
} from './gpui-update-feed.mjs'

const ZIP_NAME = /^Videorc-(\d+\.\d+\.\d+)-mac-(arm64|x64|universal)\.zip$/

/** The feed file's fields, or an error naming what is wrong with its shape. */
export function parseGpuiMacFeed(text) {
  let doc
  try {
    // JSON_SCHEMA keeps `version: 1.10` and dates as the strings they are.
    doc = yaml.load(text, { schema: yaml.JSON_SCHEMA })
  } catch (error) {
    throw new Error(`${MACOS_FEED_FILE} is not YAML: ${error.message}`)
  }
  if (!doc || typeof doc !== 'object') throw new Error(`${MACOS_FEED_FILE} is empty`)
  const version = String(doc.version ?? '')
  if (!isPlainVersion(version)) {
    throw new Error(
      `${MACOS_FEED_FILE} version ${JSON.stringify(doc.version)} is not a plain x.y.z`
    )
  }
  if (!Array.isArray(doc.files) || doc.files.length !== 1) {
    throw new Error(`${MACOS_FEED_FILE} must list exactly one file, the update zip`)
  }
  const [entry] = doc.files
  const file = {
    name: String(entry?.url ?? ''),
    sha512: String(entry?.sha512 ?? ''),
    size: entry?.size
  }
  if (doc.path !== file.name) {
    throw new Error(`${MACOS_FEED_FILE} path ${doc.path} is not its one file ${file.name}`)
  }
  if (doc.sha512 !== file.sha512) throw new Error(`${MACOS_FEED_FILE} sha512 is not its file's`)
  if (!Number.isSafeInteger(file.size) || file.size <= 0) {
    throw new Error(`${MACOS_FEED_FILE} size ${file.size} is not a positive integer`)
  }
  if (Buffer.from(file.sha512, 'base64').length !== 64) {
    throw new Error(`${MACOS_FEED_FILE} sha512 is not a base64 SHA-512`)
  }
  const named = ZIP_NAME.exec(file.name)
  if (!named || file.name !== macUpdateFileName(version, named[2])) {
    throw new Error(`${file.name} is not Videorc-${version}-mac-<arm64|x64|universal>.zip`)
  }
  if (typeof doc.releaseDate !== 'string' || Number.isNaN(Date.parse(doc.releaseDate))) {
    throw new Error(
      `${MACOS_FEED_FILE} releaseDate ${JSON.stringify(doc.releaseDate)} is not a date`
    )
  }
  return { version, file, arch: named[2], releaseDate: doc.releaseDate }
}

/**
 * Why a feed and its zip are not the GPUI release `version`. Empty when they are.
 * Pure: the zip's digest, its app's version and its notarisation are read by the
 * caller.
 *
 * @param {object} input
 * @param {ReturnType<typeof parseGpuiMacFeed>} input.feed
 * @param {{size:number, sha512:string}} input.digest  of the zip's bytes
 * @param {string} input.zippedVersion  the app inside the zip
 * @param {{stapled:boolean, notarized:boolean, source:string|null}} input.zipNotarization
 * @param {string} input.version  the release being validated (V-prime)
 * @param {string} [input.bridgeVersion]  the bridge build's version (V)
 * @returns {string[]}
 */
export function gpuiFeedProblems({
  feed,
  digest,
  zippedVersion,
  zipNotarization,
  version,
  bridgeVersion
}) {
  const problems = []
  if (feed.version !== version) {
    problems.push(`the feed says ${feed.version}, the release being validated is ${version}`)
  }
  if (digest.size !== feed.file.size || digest.sha512 !== feed.file.sha512) {
    problems.push(
      `${feed.file.name} is not the file the feed describes (size ${digest.size} vs ${feed.file.size}, sha512 ${digest.sha512 === feed.file.sha512 ? 'same' : 'differs'})`
    )
  }
  if (zippedVersion !== feed.version) {
    problems.push(`the zipped app is ${zippedVersion}, the feed says ${feed.version}`)
  }
  if (!zipNotarization.stapled) {
    problems.push('the app inside the zip is not stapled (xcrun stapler validate fails)')
  }
  if (!zipNotarization.notarized) {
    problems.push(
      `Gatekeeper does not accept the app inside the zip as notarised (source ${JSON.stringify(zipNotarization.source)})`
    )
  }
  if (bridgeVersion !== undefined) {
    problems.push(...bridgeHandoffProblems({ bridgeVersion, gpuiVersion: feed.version }))
  }
  return problems
}

/** The app version inside a zip `feed:gpui` made (`Videorc.app/Contents/Info.plist`). */
export function zippedAppVersion(zip, run = spawnSync) {
  const plist = run('/usr/bin/unzip', ['-p', zip, 'Videorc.app/Contents/Info.plist'], {
    maxBuffer: 16 * 1024 * 1024
  })
  if (plist.status !== 0 || !plist.stdout?.length) {
    throw new Error(`${zip} holds no Videorc.app/Contents/Info.plist`)
  }
  const version = run(
    '/usr/bin/plutil',
    ['-extract', 'CFBundleShortVersionString', 'raw', '-o', '-', '-'],
    { input: plist.stdout, encoding: 'utf8' }
  )
  if (version.status !== 0) throw new Error(`${zip}: the app's Info.plist has no version`)
  return String(version.stdout).trim()
}

/**
 * Unpacks the zip into a scratch folder and asks the stapler and Gatekeeper about
 * the app inside: what a streamer's Mac will get.
 */
export function zippedAppNotarization(zip, run = spawnSync) {
  const scratch = mkdtempSync(join(tmpdir(), 'videorc-gpui-validate-'))
  try {
    const unpacked = run('/usr/bin/ditto', ['-x', '-k', zip, scratch], { encoding: 'utf8' })
    if (unpacked.status !== 0) throw new Error(`could not unpack ${zip}: ${unpacked.stderr}`)
    const app = join(scratch, 'Videorc.app')
    const stapled =
      run('/usr/bin/xcrun', ['stapler', 'validate', app], { encoding: 'utf8' }).status === 0
    const spctl = run('/usr/sbin/spctl', ['-a', '-vvv', '-t', 'exec', app], { encoding: 'utf8' })
    const source = /source=([^\n]+)/.exec(`${spctl.stdout}\n${spctl.stderr}`)?.[1]?.trim() ?? null
    return {
      stapled,
      notarized: spctl.status === 0 && source === 'Notarized Developer ID',
      source
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}

/**
 * Checks the folder `pnpm feed:gpui` wrote against the release `version`.
 * `{ problems, feed }`: `feed` is the parsed feed when it could be read.
 */
export async function checkGpuiFeedDir({
  dir,
  version,
  bridgeVersion,
  readZipVersion = zippedAppVersion,
  readZipNotarization = zippedAppNotarization
}) {
  const feedPath = join(dir, MACOS_FEED_FILE)
  if (!existsSync(feedPath)) {
    return { problems: [`${dir} has no ${MACOS_FEED_FILE}: run pnpm feed:gpui`], feed: null }
  }
  let feed
  try {
    feed = parseGpuiMacFeed(readFileSync(feedPath, 'utf8'))
  } catch (error) {
    return { problems: [error.message], feed: null }
  }
  const zipPath = join(dir, feed.file.name)
  if (!existsSync(zipPath)) {
    return { problems: [`${feed.file.name} (named by the feed) is not in ${dir}`], feed }
  }
  try {
    const digest = await fileDigest(zipPath)
    const problems = gpuiFeedProblems({
      feed,
      digest,
      zippedVersion: readZipVersion(zipPath),
      zipNotarization: readZipNotarization(zipPath),
      version,
      bridgeVersion
    })
    return { problems, feed }
  } catch (error) {
    return { problems: [error.message], feed }
  }
}

/**
 * The arguments for `check-gpui-packaged-app` on a release candidate: always a
 * release (the right team, no ad hoc, no development build) and notarised.
 */
export function gpuiPackagedAppArgs({ path, version, bridgeVersion }) {
  const args = ['--app', path, '--version', version, '--release', '--notarized']
  if (bridgeVersion !== undefined) args.push('--bridge-version', bridgeVersion)
  return args
}

/**
 * The changelog entry a GPUI macOS release at `version` ships with: a `version`
 * or `version-<tag>.N` entry whose `platforms` name `macos` (plan 262 B8). One
 * numeric version can carry a Linux `-alpha.1` entry beside the macOS `-beta.N`
 * one, so the version alone is not enough: a Linux-only entry must not satisfy
 * the Mac gate. `{ entry }`, or `{ entry: null, problem }` naming what is wrong.
 */
export function gpuiMacosChangelogEntry(entries, version) {
  const sameVersion = entries.filter(
    (entry) => entry.version === version || entry.version.startsWith(`${version}-`)
  )
  const entry = sameVersion.find((candidate) => (candidate.platforms ?? []).includes('macos'))
  if (entry) return { entry }
  if (sameVersion.length > 0) {
    return {
      entry: null,
      problem: `no changelog entry for ${version} lists macos (${sameVersion
        .map((candidate) => `${candidate.version}: ${(candidate.platforms ?? []).join(', ')}`)
        .join('; ')}): add macos to platforms in changelog/<releaseId>.md`
    }
  }
  return {
    entry: null,
    problem: `no changelog entry for ${version}: write changelog/<releaseId>.md with platforms [macos] (see changelog/README.md)`
  }
}

const VALUE_FLAGS = new Set(['--app', '--version', '--bridge-version', '--feed-dir'])

/**
 * `release:validate:macos`'s command line. Electron stays the default and its
 * paths stay positional; the GPUI-only flags fail on the Electron path instead
 * of being ignored, because a flag that does nothing reads as a check that ran.
 */
export function parseValidateArgs(argv) {
  const given = {}
  const paths = []
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (VALUE_FLAGS.has(arg)) {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      given[arg] = argv[++index]
    } else if (arg.startsWith('--')) {
      throw new Error(`unknown argument ${arg}`)
    } else {
      paths.push(arg)
    }
  }
  const app = given['--app'] ?? 'electron'
  if (app !== 'electron' && app !== 'gpui') throw new Error('--app is electron or gpui')
  if (app === 'electron') {
    for (const flag of ['--version', '--bridge-version', '--feed-dir']) {
      if (given[flag] !== undefined) throw new Error(`${flag} is only with --app gpui`)
    }
    return { app, paths }
  }
  if (given['--version'] === undefined) {
    throw new Error('--app gpui needs --version <x.y.z>: the release being validated')
  }
  if (paths.length === 0 && given['--feed-dir'] === undefined) {
    throw new Error('--app gpui needs at least one .app or .dmg path, or a --feed-dir')
  }
  const options = { app, version: given['--version'], paths }
  if (given['--bridge-version'] !== undefined) options.bridgeVersion = given['--bridge-version']
  if (given['--feed-dir'] !== undefined) options.feedDir = given['--feed-dir']
  return options
}
