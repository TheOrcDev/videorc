// The GPUI app's public download and changelog (plan 262 B8): the DMG and its
// download-page manifest for macOS, and the GPUI entry merged into
// `changelog/changelog.json` for macOS or Linux. `release:upload:gpui:macos`
// (`gpui-release-upload.mjs`) publishes the update feed under
// `updates/gpui/macos/` and nothing else; this is the other half, a separate
// command (`release:publish:gpui:macos`, `release:publish:gpui:linux-changelog`)
// so the feed uploader's refusal stays as it is.
//
// The keys, and nothing else (`assertGpuiPublishKeys`):
//
//   macOS  releases/macos/<releaseId>/<dmg>             immutable
//          releases/macos/<releaseId>/<dmg>.sha256      immutable
//          releases/macos/<releaseId>/release.json      immutable
//          releases/macos/gpui/latest/release.json      pointer (the GPUI download manifest)
//          changelog/changelog.json                     pointer
//   Linux  changelog/changelog.json                     pointer
//   Windows releases/windows/<releaseId>/<exe>           immutable (gaps B1)
//          releases/windows/<releaseId>/<exe>.sha256    immutable
//          releases/windows/<releaseId>/release.json    immutable
//          releases/windows/gpui/latest/release.json    pointer (the GPUI download manifest)
//          changelog/changelog.json                     pointer
//
// Windows takes its files from a GPUI candidate folder, the signing job's
// artifact (`gpui-windows-release.mjs`), and publishes the candidate's own
// `release.json` and `.sha256` bytes. Electron's `releases/windows/latest/` and
// `releases/windows/pilot/` pointers are refused by name, as Electron's macOS
// manifest is; the Windows feed is `release:upload:gpui:windows`.
//
// The GPUI download manifest has its own stable key. Electron's
// `releases/macos/latest/release.json` is never written: it stays the previous
// Electron download (one cycle, plan 260 rollback rule), a held Electron Mac
// release keeps moving it without touching the GPUI download, and the web
// switches by pointing `VIDEORC_DOWNLOAD_MANIFEST_OBJECT_KEY` at the GPUI key
// (B4). The DMG is under `releases/macos/<releaseId>/` because videorc-web
// presigns macOS downloads only there (`lib/download.ts`,
// `assertReleaseArtifactObjectKey`).
//
// The changelog is merged additively with the Electron uploader's own code
// (`mergeChangelogDocuments`): every entry already published on any reachable
// origin is kept, only the entry being published is added, and entries for
// other platforms that are not public yet are withheld and named. Publication
// goes through `publishReleaseUploadPhases` (immutable objects once and never
// overwritten, pointers conditional and last, every object read back), origin by
// origin, mirrors first and the primary last.
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync, statSync } from 'node:fs'
import { basename } from 'node:path'

import { sha256File } from './beta-release-manifest.mjs'
import {
  CHANGELOG_SCHEMA_VERSION,
  changelogEntriesWithheldFrom,
  mergeChangelogDocuments
} from './changelog.mjs'
import { gpuiRecordProblems } from './gpui-release-record.mjs'
import {
  ELECTRON_WINDOWS_DOWNLOAD_MANIFEST_KEY,
  ELECTRON_WINDOWS_PILOT_MANIFEST_KEY,
  GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY,
  GPUI_WINDOWS_MANIFEST_FILE,
  GPUI_WINDOWS_RELEASE_ID,
  readGpuiWindowsCandidate
} from './gpui-windows-release.mjs'
import { inspectReleaseUploadArtifact, publishReleaseUploadPhases } from './release-upload-s3.mjs'

export const GPUI_MACOS_DOWNLOAD_MANIFEST_KEY = 'releases/macos/gpui/latest/release.json'
export const ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY = 'releases/macos/latest/release.json'
export const CHANGELOG_KEY = 'changelog/changelog.json'
export const GPUI_PUBLISH_PLATFORMS = ['macos', 'linux', 'windows']
// What the macOS download page says today (beta-release-manifest.mjs): the GPUI
// app replaces the Electron one, so the words stay.
export const GPUI_MINIMUM_MACOS = 'macOS 13 Ventura or later'

const RELEASE_ID = {
  macos: /^(\d+\.\d+\.\d+)-beta\.([1-9]\d*)$/,
  linux: /^(\d+\.\d+\.\d+)-(?:alpha|beta)\.([1-9]\d*)$/,
  windows: GPUI_WINDOWS_RELEASE_ID
}
const ID_FORMAT = {
  macos: 'X.Y.Z-beta.N',
  linux: 'X.Y.Z-alpha.N or X.Y.Z-beta.N',
  windows: 'X.Y.Z-beta.N'
}
const JSON_TYPE = 'application/json'
const DMG_TYPE = 'application/x-apple-diskimage'
const SHA256_TYPE = 'text/plain; charset=utf-8'

const sha256Hex = (bytes) => createHash('sha256').update(bytes).digest('hex')
const jsonBytes = (value) => Buffer.from(`${JSON.stringify(value, null, 2)}\n`)

/** `{ version, number }` of a GPUI release id for `platform`, or throws why not. */
export function parseGpuiReleaseId(platform, releaseId) {
  if (!GPUI_PUBLISH_PLATFORMS.includes(platform)) {
    throw new Error(`--platform is macos, linux or windows, not ${platform}`)
  }
  const match = RELEASE_ID[platform].exec(String(releaseId ?? ''))
  if (!match) {
    throw new Error(`${releaseId} is not a GPUI ${platform} release id (${ID_FORMAT[platform]})`)
  }
  return { version: match[1], number: Number(match[2]) }
}

/** The exact keys a GPUI publication may write for this release. */
export function gpuiPublishKeys({ platform, releaseId, dmgFilename = null }) {
  if (platform === 'linux') return [CHANGELOG_KEY]
  // `dmgFilename` is the download's file name: the DMG, or the Windows installer.
  const prefix = `releases/${platform}/${releaseId}`
  return [
    `${prefix}/${dmgFilename}`,
    `${prefix}/${dmgFilename}.sha256`,
    `${prefix}/release.json`,
    platform === 'windows' ? GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY : GPUI_MACOS_DOWNLOAD_MANIFEST_KEY,
    CHANGELOG_KEY
  ]
}

/**
 * Refuses any key that is not one of `gpuiPublishKeys`: Electron's download
 * manifest, either update feed, another release's folder, a nested path.
 */
export function assertGpuiPublishKeys(artifacts, { platform, releaseId, dmgFilename = null }) {
  const allowed = new Set(gpuiPublishKeys({ platform, releaseId, dmgFilename }))
  for (const artifact of artifacts) {
    const key = String(artifact.objectKey ?? '')
    if (allowed.has(key)) continue
    const why = [
      ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY,
      ELECTRON_WINDOWS_DOWNLOAD_MANIFEST_KEY,
      ELECTRON_WINDOWS_PILOT_MANIFEST_KEY
    ].includes(key)
      ? "it is Electron's download manifest"
      : key.startsWith('updates/')
        ? 'update feeds are release:upload:macos and release:upload:gpui:macos'
        : `it is not one of ${[...allowed].join(', ')}`
    throw new Error(`the GPUI publisher refuses ${key}: ${why}`)
  }
}

/**
 * The download page's manifest for the GPUI DMG: Electron's `release.json`
 * shape (what videorc-web's `downloadReleaseMetadataFromManifest` reads), with
 * `app: "gpui"` and the GPUI source commit. Deterministic from the record, so
 * a re-run is a no-op on the immutable copy and the pointer.
 */
export function buildGpuiMacosDownloadManifest({ record, releaseId }) {
  const { version, number } = parseGpuiReleaseId('macos', releaseId)
  if (version !== record.version) {
    throw new Error(`release id ${releaseId} is not the record's version ${record.version}`)
  }
  return {
    product: 'Videorc',
    app: 'gpui',
    channel: 'beta',
    releaseId,
    displayVersion: `${version} beta ${number}`,
    bundleVersion: version,
    platform: 'macos',
    architecture: record.architecture,
    filename: record.dmg.filename,
    objectKey: `releases/macos/${releaseId}/${record.dmg.filename}`,
    sha256: record.dmg.sha256,
    sizeBytes: record.dmg.sizeBytes,
    minimumMacOS: GPUI_MINIMUM_MACOS,
    releasedAt: record.update.releaseDate,
    releaseNotesUrl: `https://www.videorc.com/releases/${releaseId}`,
    sourceCommit: record.gpui.sourceCommit
  }
}

function inlineArtifact({ label, objectKey, immutable, contentType, bytes }) {
  return {
    body: bytes,
    contentType,
    immutable,
    label,
    objectKey,
    sha256: sha256Hex(bytes),
    sizeBytes: bytes.byteLength
  }
}

/**
 * The macOS plan: reads `gpui-release.json` (`release:record:gpui:macos`, written
 * only for a candidate `release:validate:gpui:macos` passed) and binds the DMG
 * to it by name, size and SHA-256. Four objects; the changelog comes after the
 * origins are read (`withChangelog`).
 */
export async function planGpuiMacosDownload({ recordPath, dmgPath, releaseId }) {
  if (!existsSync(recordPath)) {
    throw new Error(`${recordPath} does not exist: run pnpm release:record:gpui:macos first`)
  }
  const record = JSON.parse(readFileSync(recordPath, 'utf8'))
  const problems = gpuiRecordProblems(record)
  if (problems.length) throw new Error(`the GPUI release record: ${problems.join('; ')}`)
  if (!existsSync(dmgPath)) throw new Error(`${dmgPath} does not exist`)
  const filename = basename(dmgPath)
  if (filename !== record.dmg.filename) {
    throw new Error(`the DMG is ${filename}, the record names ${record.dmg.filename}`)
  }
  const sizeBytes = statSync(dmgPath).size
  const sha256 = await sha256File(dmgPath)
  if (sizeBytes !== record.dmg.sizeBytes || sha256 !== record.dmg.sha256) {
    throw new Error(
      `${filename} is not the DMG the record describes (size ${sizeBytes} vs ${record.dmg.sizeBytes}, sha256 ${sha256 === record.dmg.sha256 ? 'same' : 'different'})`
    )
  }
  const manifest = buildGpuiMacosDownloadManifest({ record, releaseId })
  const prefix = `releases/macos/${releaseId}`
  const manifestBytes = jsonBytes(manifest)
  const artifacts = [
    {
      contentType: DMG_TYPE,
      immutable: true,
      label: 'gpui-dmg',
      objectKey: `${prefix}/${filename}`,
      path: dmgPath,
      sha256,
      sizeBytes
    },
    inlineArtifact({
      bytes: Buffer.from(`${sha256}  ${filename}\n`),
      contentType: SHA256_TYPE,
      immutable: true,
      label: 'gpui-dmg-sha256',
      objectKey: `${prefix}/${filename}.sha256`
    }),
    inlineArtifact({
      bytes: manifestBytes,
      contentType: JSON_TYPE,
      immutable: true,
      label: 'gpui-manifest',
      objectKey: `${prefix}/release.json`
    }),
    inlineArtifact({
      bytes: manifestBytes,
      contentType: JSON_TYPE,
      immutable: false,
      label: 'gpui-latest-manifest',
      objectKey: GPUI_MACOS_DOWNLOAD_MANIFEST_KEY
    })
  ]
  const plan = {
    artifacts,
    dmgFilename: filename,
    manifest,
    platform: 'macos',
    releaseId,
    version: record.version
  }
  assertGpuiPublishKeys(artifacts, plan)
  return plan
}

/** The Linux plan: the changelog only. The AppImage and its `release.json` are `release:publish:gpui:linux-download`. */
export function planGpuiLinuxChangelog({ releaseId }) {
  const { version } = parseGpuiReleaseId('linux', releaseId)
  return { artifacts: [], dmgFilename: null, manifest: null, platform: 'linux', releaseId, version }
}

/**
 * The Windows plan: a GPUI candidate folder (the signing job's artifact), checked
 * whole (`readGpuiWindowsCandidate`), and its installer, `.sha256` and
 * `release.json` published under `releases/windows/<releaseId>/`, then the GPUI
 * download pointer. Four objects; the changelog comes after the origins are read.
 * `readSignature` re-reads Authenticode (Windows only).
 */
export function planGpuiWindowsDownload({
  candidateDir,
  releaseId,
  sourceCommit = null,
  readSignature = null
}) {
  parseGpuiReleaseId('windows', releaseId)
  const candidate = readGpuiWindowsCandidate(candidateDir, {
    expect: { releaseId, sourceCommit },
    readSignature
  })
  const { manifest } = candidate
  const prefix = `releases/windows/${releaseId}`
  const manifestBytes = Buffer.from(candidate.manifestText)
  const artifacts = [
    {
      contentType: 'application/vnd.microsoft.portable-executable',
      immutable: true,
      label: 'gpui-installer',
      objectKey: `${prefix}/${manifest.filename}`,
      path: candidate.installer,
      sha256: manifest.sha256,
      sizeBytes: manifest.sizeBytes
    },
    inlineArtifact({
      bytes: Buffer.from(candidate.sha256Text),
      contentType: SHA256_TYPE,
      immutable: true,
      label: 'gpui-installer-sha256',
      objectKey: `${prefix}/${manifest.filename}.sha256`
    }),
    inlineArtifact({
      bytes: manifestBytes,
      contentType: JSON_TYPE,
      immutable: true,
      label: 'gpui-manifest',
      objectKey: `${prefix}/${GPUI_WINDOWS_MANIFEST_FILE}`
    }),
    inlineArtifact({
      bytes: manifestBytes,
      contentType: JSON_TYPE,
      immutable: false,
      label: 'gpui-latest-manifest',
      objectKey: GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY
    })
  ]
  const plan = {
    artifacts,
    dmgFilename: manifest.filename,
    manifest,
    platform: 'windows',
    releaseId,
    version: manifest.bundleVersion
  }
  assertGpuiPublishKeys(artifacts, plan)
  return plan
}

/** A published changelog, validated and normalized by the merge's own checks. */
function normalizePublished(document) {
  return mergeChangelogDocuments({
    localEntries: [],
    remoteDocument: document,
    generatedAt: document?.generatedAt
  })
}

/**
 * The changelog to publish: every origin's published entries (they must agree),
 * plus this release's entry, which must name `platform`. `remotes` is
 * `[{ name, document | null }]` (null: that origin has no changelog yet).
 * `unchanged` is true when every origin already has exactly these entries, so the
 * pointer is not rewritten.
 */
export function prepareGpuiChangelog({ entries, remotes, platform, releaseId, generatedAt }) {
  const union = new Map()
  let newestGeneratedAt = null
  const normalized = remotes.map(({ name, document }) => {
    if (document === null) return { name, document: null }
    let doc
    try {
      doc = normalizePublished(document)
    } catch (error) {
      throw new Error(`${name}'s ${CHANGELOG_KEY}: ${error.message}`)
    }
    for (const entry of doc.entries) {
      const held = union.get(entry.version)
      if (held && JSON.stringify(held.entry) !== JSON.stringify(entry)) {
        throw new Error(
          `the origins disagree on changelog entry ${entry.version} (${held.name} and ${name}): run pnpm release:sync:origins first`
        )
      }
      if (!held) union.set(entry.version, { entry, name })
    }
    if (!newestGeneratedAt || doc.generatedAt > newestGeneratedAt)
      newestGeneratedAt = doc.generatedAt
    return { name, document: doc }
  })
  const remoteDocument = union.size
    ? {
        schemaVersion: CHANGELOG_SCHEMA_VERSION,
        generatedAt: newestGeneratedAt,
        entries: [...union.values()].map(({ entry }) => entry)
      }
    : null
  const withheld = changelogEntriesWithheldFrom({
    localEntries: entries,
    publishingPlatform: platform,
    remoteDocument
  })
  // One entry can serve two platforms (0.39.2-beta.1: macOS and Linux, owner
  // 2026-12-16). Each platform's publish lists only the platforms that are out:
  // the ones already on the published entry plus this one. So a macOS publish
  // of a `[macos, linux]` entry never tells Linux users about a download that
  // is not up yet, and the Linux publish later adds `linux` to the entry macOS
  // published, with every other field unchanged.
  const publishedPlatforms = union.get(releaseId)?.entry.platforms ?? []
  const document = mergeChangelogDocuments({
    generatedAt,
    localEntries: entries,
    publishingPlatform: platform,
    publishingReleaseId: releaseId,
    publicationPlatforms: {
      [releaseId]: [...new Set([...publishedPlatforms, platform])]
    },
    remoteDocument
  })
  const merged = new Set(document.entries.map((entry) => entry.version))
  const dropped = [...union.keys()].filter((version) => !merged.has(version))
  if (dropped.length) throw new Error(`the merge would drop ${dropped.join(', ')}`)
  const entriesJson = JSON.stringify(document.entries)
  const unchanged =
    normalized.length > 0 &&
    normalized.every(
      ({ document: published }) => published && JSON.stringify(published.entries) === entriesJson
    )
  return {
    added: !union.has(releaseId),
    document,
    publishedVersions: union.size,
    unchanged,
    withheld: withheld.map((entry) => ({ version: entry.version, platforms: entry.platforms }))
  }
}

/** The plan with its changelog pointer (none when every origin already has it). */
export function withChangelog(plan, changelog) {
  const artifacts = changelog.unchanged
    ? plan.artifacts
    : [
        ...plan.artifacts,
        inlineArtifact({
          bytes: jsonBytes(changelog.document),
          contentType: JSON_TYPE,
          immutable: false,
          label: 'changelog',
          objectKey: CHANGELOG_KEY
        })
      ]
  assertGpuiPublishKeys(artifacts, plan)
  return { ...plan, artifacts, changelog }
}

/** Reads each target's published changelog before anything is written. */
export async function readPublishedChangelogs({ targets, transportFor = () => null, readText }) {
  const remotes = []
  for (const target of targets) {
    const text = await readText({
      config: target.config,
      objectKey: CHANGELOG_KEY,
      transport: transportFor(target)
    })
    let document = null
    if (text !== null) {
      try {
        document = JSON.parse(text)
      } catch {
        throw new Error(`${target.name}'s ${CHANGELOG_KEY} is not valid JSON`)
      }
    }
    remotes.push({ name: target.name, document })
  }
  return remotes
}

/**
 * What a person reads before anything is sent: every origin, every key, and
 * every body this run would write (the DMG by size and digest).
 */
export function formatGpuiPublishPlan(plan, originsInfo) {
  const lines = [
    plan.platform === 'macos'
      ? `GPUI macOS download ${plan.releaseId} (${plan.dmgFilename})`
      : plan.platform === 'windows'
        ? `GPUI Windows download ${plan.releaseId} (${plan.dmgFilename}, source ${plan.manifest.sourceCommit}; the feed is release:upload:gpui:windows)`
        : `GPUI Linux changelog ${plan.releaseId} (the AppImage and its release.json are release:publish:gpui:linux-download)`
  ]
  const origins = originsInfo.origins ?? []
  if (originsInfo.error) lines.push(`origins: none configured here (${originsInfo.error})`)
  for (const [index, origin] of origins.entries()) {
    lines.push(
      `origin ${index + 1}/${origins.length}: ${origin.name}${origin.primary ? ' (primary, last)' : ' (mirror)'} s3://${origin.bucket} at ${origin.endpointHost}`
    )
  }
  const { changelog } = plan
  if (changelog) {
    for (const entry of changelog.withheld) {
      lines.push(
        `withholding ${entry.version} (${entry.platforms.join(', ')}) until its own platform publishes it`
      )
    }
    lines.push(
      changelog.unchanged
        ? `${CHANGELOG_KEY}: every origin already lists ${plan.releaseId}; not rewritten`
        : `${CHANGELOG_KEY}: ${changelog.publishedVersions} published entries kept, ${changelog.added ? `${plan.releaseId} added` : `${plan.releaseId} already listed`}`
    )
  }
  for (const artifact of plan.artifacts) {
    lines.push(
      `${artifact.immutable ? 'PUT once (immutable) ' : 'PUT pointer (if-match)'} ${artifact.objectKey}  ${artifact.sizeBytes} bytes  sha256 ${artifact.sha256}  ${artifact.contentType}`
    )
    if (artifact.body) {
      for (const line of artifact.body.toString('utf8').trimEnd().split('\n'))
        lines.push(`    ${line}`)
    }
  }
  return lines
}

/** Publishes to each target in order (mirrors first, primary last). */
export async function publishGpuiDownload({
  plan,
  targets,
  transportFor = () => null,
  verifyAfterPut = true,
  onPublished = () => {},
  publishPhases = publishReleaseUploadPhases
}) {
  assertGpuiPublishKeys(plan.artifacts, plan)
  if (!targets.length) throw new Error('no release origin to publish to')
  if (!plan.artifacts.length) return []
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

/**
 * Reads back what this release published, no writes: the macOS objects byte for
 * byte, and on every origin a changelog that lists the release for `platform`.
 */
export async function verifyGpuiDownload({ plan, targets, transportFor = () => null, readText }) {
  assertGpuiPublishKeys(plan.artifacts, plan)
  const checks = []
  for (const target of targets) {
    for (const artifact of plan.artifacts.filter((candidate) => candidate.label !== 'changelog')) {
      const inspected = await inspectReleaseUploadArtifact({
        artifact,
        config: target.config,
        transport: transportFor(target)
      })
      checks.push({ objectKey: artifact.objectKey, state: inspected.state, target: target.name })
    }
    const [{ document }] = await readPublishedChangelogs({
      readText,
      targets: [target],
      transportFor
    })
    const entry = document?.entries?.find?.((candidate) => candidate.version === plan.releaseId)
    checks.push({
      objectKey: CHANGELOG_KEY,
      state: !document
        ? 'missing'
        : entry && (entry.platforms ?? ['macos']).includes(plan.platform)
          ? 'lists-release'
          : 'release-not-listed',
      target: target.name
    })
  }
  return checks
}

/**
 * The DMG as a streamer's Mac gets it: stapled, and Gatekeeper's
 * `Notarized Developer ID`. macOS only.
 */
export function dmgNotarization(dmg, run = spawnSync) {
  const stapled =
    run('/usr/bin/xcrun', ['stapler', 'validate', dmg], { encoding: 'utf8' }).status === 0
  const spctl = run(
    '/usr/sbin/spctl',
    ['-a', '-vvv', '-t', 'open', '--context', 'context:primary-signature', dmg],
    { encoding: 'utf8' }
  )
  const source = /source=([^\n]+)/.exec(`${spctl.stdout}\n${spctl.stderr}`)?.[1]?.trim() ?? null
  return {
    stapled,
    notarized: spctl.status === 0 && source === 'Notarized Developer ID',
    source
  }
}
