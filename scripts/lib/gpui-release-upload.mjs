// The GPUI app's update files on the release origins (plan 260 S5.5; the
// release guide's "Publishing": `.claude/skills/videorc-release/gpui.md`): the
// counterpart of `release:upload:macos`, for `updates/gpui/macos/` only, and
// (gaps B1) of Electron's Windows promotion, for `updates/gpui/windows/` only.
//
// It reads what `pnpm feed:gpui` wrote (`latest-mac.yml` and the zip it names),
// checks the pair against itself and the zipped app, and publishes it through the
// Electron uploader's own machinery (`publishReleaseUploadPhases`: signed
// requests, the zip immutable and never overwritten, the feed file a conditional
// pointer written last, every object read back), origin by origin, mirrors first
// and the primary last (`resolveReleaseUploadOrigins`).
//
// Every object key is under `updates/gpui/macos/` (or, for a Windows plan,
// `updates/gpui/windows/`); anything else is refused before a request is made. Electron's feed (`updates/macos/`), its releases, the
// download manifest and the changelog are never in a GPUI feed plan: the GPUI
// DMG, its download manifest and the changelog are `release:publish:gpui:macos`
// (`gpui-download-publish.mjs`, plan 262 B8).
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  createReadStream,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import yaml from 'js-yaml'

import {
  MACOS_FEED_FILE,
  WINDOWS_FEED_FILE,
  fileDigest,
  isPlainVersion,
  macUpdateFileName
} from './gpui-update-feed.mjs'
import { readGpuiWindowsCandidate } from './gpui-windows-release.mjs'
import { inspectReleaseUploadArtifact, publishReleaseUploadPhases } from './release-upload-s3.mjs'
import { resolveReleaseUploadOrigins } from './release-upload-origins.mjs'

export const GPUI_MACOS_UPDATES_PREFIX = 'updates/gpui/macos'
export const GPUI_WINDOWS_UPDATES_PREFIX = 'updates/gpui/windows'
export const GPUI_UPDATES_PREFIXES = {
  macos: GPUI_MACOS_UPDATES_PREFIX,
  windows: GPUI_WINDOWS_UPDATES_PREFIX
}
export const GPUI_INSTALLER_CONTENT_TYPE = 'application/vnd.microsoft.portable-executable'
// What the GPUI app asks for (`crates/videorc-updater/src/second_feed.rs`): the
// web route maps `latest.yml` and `Videorc-X.Y.Z-win-x64.exe` to
// `updates/gpui/windows/`, `latest-mac.yml` and the zip to `updates/gpui/macos/`.
export const GPUI_UPDATE_FEED_URL = 'https://www.videorc.com/api/updates/gpui/'
export const GPUI_MIRROR_UPDATE_FEED_URL = 'https://www.videorc.com/api/updates/mirror/gpui/'
export const GPUI_ZIP_CONTENT_TYPE = 'application/zip'
export const GPUI_FEED_CONTENT_TYPE = 'text/yaml; charset=utf-8'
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

export function sha256Hex(path) {
  return new Promise((resolve, reject) => {
    const hash = createHash('sha256')
    createReadStream(path)
      .on('data', (chunk) => hash.update(chunk))
      .on('error', reject)
      .on('end', () => resolve(hash.digest('hex')))
  })
}

/** Refuses any key that is not a file directly under the platform's GPUI prefix. */
export function assertGpuiFeedKeys(artifacts, platform) {
  const prefix = GPUI_UPDATES_PREFIXES[platform]
  if (!prefix) throw new Error(`the GPUI feed is macos or windows, not ${platform}`)
  for (const artifact of artifacts) {
    const key = String(artifact.objectKey ?? '')
    const rest = key.slice(prefix.length + 1)
    if (!key.startsWith(`${prefix}/`) || !rest || rest.includes('/')) {
      throw new Error(
        `${key} is not a file directly under ${prefix}/: the GPUI uploader writes nowhere else`
      )
    }
  }
}

/** Refuses any key outside `updates/gpui/macos/`. */
export function assertGpuiMacKeys(artifacts) {
  assertGpuiFeedKeys(artifacts, 'macos')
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
 * the app inside: what a streamer's Mac will get. `{ stapled, notarized, source }`.
 */
export function zippedAppNotarization(zip, run = spawnSync) {
  const scratch = mkdtempSync(join(tmpdir(), 'videorc-gpui-upload-check-'))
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
 * The upload plan for a `feed:gpui` folder: two objects, the zip (immutable) and
 * `latest-mac.yml` (the pointer, last). Checks the feed's digest and size against
 * the zip's bytes and the version against the zipped app.
 */
export async function planGpuiMacUpload({ dir, readZipVersion = zippedAppVersion }) {
  const feedPath = join(dir, MACOS_FEED_FILE)
  if (!existsSync(feedPath)) throw new Error(`${dir} has no ${MACOS_FEED_FILE}: run pnpm feed:gpui`)
  const feed = parseGpuiMacFeed(readFileSync(feedPath, 'utf8'))
  const zipPath = join(dir, feed.file.name)
  if (!existsSync(zipPath))
    throw new Error(`${feed.file.name} (named by the feed) is not in ${dir}`)
  const digest = await fileDigest(zipPath)
  if (digest.size !== feed.file.size || digest.sha512 !== feed.file.sha512) {
    throw new Error(
      `${feed.file.name} is not the file the feed describes (size ${digest.size} vs ${feed.file.size}, sha512 ${digest.sha512 === feed.file.sha512 ? 'same' : 'different'})`
    )
  }
  const appVersion = readZipVersion(zipPath)
  if (appVersion !== feed.version) {
    throw new Error(`the zipped app is ${appVersion}, the feed says ${feed.version}`)
  }
  const artifacts = [
    {
      contentType: GPUI_ZIP_CONTENT_TYPE,
      immutable: true,
      label: 'gpui-feed-zip',
      objectKey: `${GPUI_MACOS_UPDATES_PREFIX}/${feed.file.name}`,
      path: zipPath,
      sha256: await sha256Hex(zipPath),
      sizeBytes: digest.size
    },
    {
      contentType: GPUI_FEED_CONTENT_TYPE,
      immutable: false,
      label: 'gpui-feed-manifest',
      objectKey: `${GPUI_MACOS_UPDATES_PREFIX}/${MACOS_FEED_FILE}`,
      path: feedPath,
      sha256: await sha256Hex(feedPath),
      sizeBytes: statSync(feedPath).size
    }
  ]
  assertGpuiMacKeys(artifacts)
  const ignored = readdirSync(dir).filter(
    (name) => name !== MACOS_FEED_FILE && name !== feed.file.name && !name.startsWith('.')
  )
  return {
    arch: feed.arch,
    artifacts,
    ignored,
    platform: 'macos',
    prefix: GPUI_MACOS_UPDATES_PREFIX,
    releaseDate: feed.releaseDate,
    version: feed.version
  }
}

/**
 * The Windows upload plan for a GPUI candidate folder (the signing job's
 * artifact, `gpui-windows-release.mjs`): the installer (immutable) and
 * `latest.yml` (the pointer, last). The whole candidate is checked first:
 * manifest, `.sha256`, the feed against the installer's bytes, and the signing
 * job's record. `readSignature` re-reads Authenticode on Windows.
 */
export async function planGpuiWindowsUpload({ dir, expect = {}, readSignature = null }) {
  const candidate = readGpuiWindowsCandidate(dir, { expect, readSignature })
  const { manifest } = candidate
  const artifacts = [
    {
      contentType: GPUI_INSTALLER_CONTENT_TYPE,
      immutable: true,
      label: 'gpui-feed-installer',
      objectKey: `${GPUI_WINDOWS_UPDATES_PREFIX}/${manifest.filename}`,
      path: candidate.installer,
      sha256: manifest.sha256,
      sizeBytes: manifest.sizeBytes
    },
    {
      contentType: GPUI_FEED_CONTENT_TYPE,
      immutable: false,
      label: 'gpui-feed-manifest',
      objectKey: `${GPUI_WINDOWS_UPDATES_PREFIX}/${WINDOWS_FEED_FILE}`,
      path: candidate.feedPath,
      sha256: await sha256Hex(candidate.feedPath),
      sizeBytes: candidate.feedSizeBytes
    }
  ]
  assertGpuiFeedKeys(artifacts, 'windows')
  const ignored = readdirSync(dir).filter(
    (name) => name !== WINDOWS_FEED_FILE && name !== manifest.filename && !name.startsWith('.')
  )
  return {
    arch: 'x64',
    artifacts,
    ignored,
    platform: 'windows',
    prefix: GPUI_WINDOWS_UPDATES_PREFIX,
    releaseDate: manifest.releasedAt,
    releaseId: manifest.releaseId,
    sourceCommit: manifest.sourceCommit,
    version: manifest.bundleVersion
  }
}

/** The addresses the GPUI app reads for this plan's feed file and download. */
export function gpuiFeedUrls(plan) {
  const [download, feed] = plan.artifacts
  const name = (artifact) => artifact.objectKey.slice(plan.prefix.length + 1)
  return {
    feed: `${GPUI_UPDATE_FEED_URL}${name(feed)}`,
    mirrorFeed: `${GPUI_MIRROR_UPDATE_FEED_URL}${name(feed)}`,
    download: `${GPUI_UPDATE_FEED_URL}${name(download)}`
  }
}

/**
 * The configured origins without touching the network or printing a credential:
 * `{ origins: [{ name, bucket, endpointHost, primary }], primaryName }`, or
 * `{ error }` when the environment configures none (a dry run on a lane's Mac).
 */
export function describeGpuiUploadOrigins(env = process.env) {
  try {
    const { origins, primaryName } = resolveReleaseUploadOrigins(env)
    return {
      origins: origins.map(({ name, config }) => ({
        bucket: config.bucket,
        endpointHost: config.endpointUrl ? new URL(config.endpointUrl).host : 'aws',
        name,
        primary: name === primaryName
      })),
      primaryName
    }
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) }
  }
}

/** The plan as lines a person reads before anything is sent. */
export function formatGpuiUploadPlan(plan, originsInfo) {
  const lines = [
    plan.platform === 'windows'
      ? `GPUI Windows ${plan.version} (${plan.releaseId}, ${plan.arch}, source ${plan.sourceCommit}), released ${plan.releaseDate}`
      : `GPUI macOS ${plan.version} (${plan.arch}), released ${plan.releaseDate}`
  ]
  const origins = originsInfo.origins ?? []
  if (originsInfo.error) lines.push(`origins: none configured here (${originsInfo.error})`)
  for (const [index, origin] of origins.entries()) {
    lines.push(
      `origin ${index + 1}/${origins.length}: ${origin.name}${origin.primary ? ' (primary, last)' : ' (mirror)'} s3://${origin.bucket} at ${origin.endpointHost}`
    )
  }
  for (const artifact of plan.artifacts) {
    lines.push(
      `  ${artifact.immutable ? 'PUT once (immutable) ' : 'PUT pointer (if-match)'} ${artifact.objectKey}  ${artifact.sizeBytes} bytes  sha256 ${artifact.sha256}`
    )
  }
  if (plan.ignored.length)
    lines.push(`not uploaded (not the feed's files): ${plan.ignored.join(', ')}`)
  if (plan.platform === 'windows') {
    const urls = gpuiFeedUrls(plan)
    lines.push(
      `the GPUI app reads ${urls.feed} (mirror ${urls.mirrorFeed}) and downloads ${urls.download}`
    )
  }
  return lines
}

/**
 * Publishes the plan to each target in order (mirrors first, primary last). A
 * target is `{ name, config }`; `transportFor(target)` gives a transport (null:
 * the real HTTPS one), so a fake target runs the very same path.
 */
export async function publishGpuiMacUpload({
  plan,
  targets,
  transportFor = () => null,
  verifyAfterPut = true,
  onPublished = () => {},
  publishPhases = publishReleaseUploadPhases
}) {
  assertGpuiFeedKeys(plan.artifacts, plan.platform ?? 'macos')
  if (!targets.length) throw new Error('no release origin to publish to')
  const published = []
  for (const target of targets) {
    const results = await publishPhases({
      artifacts: plan.artifacts,
      config: target.config,
      onPublished: (entry) => onPublished({ target: target.name, ...entry }),
      transport: transportFor(target),
      verifyAfterPut
    })
    published.push({ target: target.name, results })
  }
  return published
}

/** Reads every object back on every target (GET, nothing written). */
export async function verifyGpuiMacUpload({ plan, targets, transportFor = () => null }) {
  assertGpuiFeedKeys(plan.artifacts, plan.platform ?? 'macos')
  const checks = []
  for (const target of targets) {
    for (const artifact of plan.artifacts) {
      const inspected = await inspectReleaseUploadArtifact({
        artifact,
        config: target.config,
        transport: transportFor(target)
      })
      checks.push({ objectKey: artifact.objectKey, state: inspected.state, target: target.name })
    }
  }
  return checks
}
