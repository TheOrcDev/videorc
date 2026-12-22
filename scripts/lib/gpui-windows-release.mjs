// The GPUI app's Windows release candidate (gaps B1): the files the signing job
// (`sign-windows-alpha.yml`, `app: gpui`) writes beside the signed installer, and
// the check every later step runs on them. The Mac GPUI lane's counterpart is
// `gpui-release-record.mjs` plus `feed:gpui`; Electron's Windows candidate
// (`windows-alpha-release.mjs`, `windows-release-candidate.mjs`) is a different
// layout and is never read or written here.
//
// A candidate folder is the signing job's workflow artifact, as `gh run download`
// unpacks it:
//
//   Videorc-X.Y.Z-win-x64.exe          the signed NSIS installer
//   Videorc-X.Y.Z-win-x64.exe.sha256   `<sha256>  <installer>\n`
//   latest.yml                         the GPUI feed file (`gpui-update-feed.mjs`)
//   release.json                       the download manifest (below)
//   gpui-signed-installer.json         the signing job's Authenticode and updater check
//   gpui-unsigned-staging.json         the build job's hash-bound staging manifest
//
// The release id is `X.Y.Z-beta.N`: the GPUI Windows app ships as a Beta, the way
// the Mac and Linux GPUI apps do (owner, plan 262), never as Electron's
// `-alpha.1`. Its public keys are `releases/windows/<X.Y.Z-beta.N>/` and its own
// download pointer `releases/windows/gpui/latest/release.json`, so Electron's
// `releases/windows/latest/release.json` and the pilot pointer are never written.
import { readAuthenticodeSignature } from './windows-authenticode.mjs'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { basename, join } from 'node:path'

import { EXPECTED_SYMBOL_BINARIES, readPackagedBinaryIds } from './gpui-release-symbols.mjs'
import {
  WINDOWS_FEED_FILE,
  buildWindowsUpdate,
  windowsUpdateFileName
} from './gpui-update-feed.mjs'
import { isWindowsPe } from './gpui-windows-bundle.mjs'
import { parseWindowsUpdateFeed } from './windows-alpha-release.mjs'

export const GPUI_WINDOWS_RELEASE_ID = /^(\d+\.\d+\.\d+)-beta\.([1-9]\d*)$/
export const GPUI_WINDOWS_MANIFEST_FILE = 'release.json'
export const GPUI_WINDOWS_SIGNED_RECORD_FILE = 'gpui-signed-installer.json'
export const GPUI_WINDOWS_STAGING_RECORD_FILE = 'gpui-unsigned-staging.json'
export const GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY = 'releases/windows/gpui/latest/release.json'
// Electron's Windows pointers: the GPUI lane refuses both by name.
export const ELECTRON_WINDOWS_DOWNLOAD_MANIFEST_KEY = 'releases/windows/latest/release.json'
export const ELECTRON_WINDOWS_PILOT_MANIFEST_KEY = 'releases/windows/pilot/release.json'
// What the Windows download page says today (Electron's release.json).
export const GPUI_MINIMUM_WINDOWS = 'Windows 11 or later'
// The only public Windows notes page there is; a Windows Beta page is videorc-web's.
export const GPUI_WINDOWS_KNOWN_ISSUES_URL = 'https://www.videorc.com/windows-alpha'
const RELEASE_ORIGIN = 'https://www.videorc.com'

const sha256Hex = (bytes) => createHash('sha256').update(bytes).digest('hex')
const jsonText = (value) => `${JSON.stringify(value, null, 2)}\n`
// PowerShell 5.1's `Set-Content -Encoding utf8` writes a BOM; pwsh 7 does not.
const readJson = (file) => JSON.parse(readFileSync(file, 'utf8').replace(/^\uFEFF/, ''))

/** `{ version, number }` of a GPUI Windows release id, or throws why not. */
export function parseGpuiWindowsReleaseId(releaseId) {
  const match = GPUI_WINDOWS_RELEASE_ID.exec(String(releaseId ?? ''))
  if (!match) {
    throw new Error(
      `${releaseId} is not a GPUI Windows release id (X.Y.Z-beta.N; Electron's Windows Alpha keeps -alpha.1)`
    )
  }
  return { version: match[1], number: Number(match[2]) }
}

/** The installer's `.sha256` file, as the Electron and Mac lanes write theirs. */
export function sha256FileText({ sha256, filename }) {
  return `${sha256}  ${filename}\n`
}

const PE_CODEVIEW_ID = /^[A-F0-9]{33,}$/

function normalizeWindowsBinaryIds(binaryIds) {
  if (binaryIds === undefined) return undefined
  if (!binaryIds || typeof binaryIds !== 'object' || Array.isArray(binaryIds)) {
    throw new Error('binaryIds must be an object mapping each Windows binary to its CodeView ID')
  }
  const expected = EXPECTED_SYMBOL_BINARIES.windows
  const keys = Object.keys(binaryIds)
  if (keys.length !== expected.length || expected.some((name) => !Object.hasOwn(binaryIds, name))) {
    throw new Error(`binaryIds must contain exact keys: ${expected.join(', ')}`)
  }
  const normalized = {}
  for (const name of expected) {
    const id = String(binaryIds[name] ?? '').trim()
    if (!PE_CODEVIEW_ID.test(id)) {
      throw new Error(`binaryIds[${JSON.stringify(name)}] is not an uppercase PE CodeView RSDS ID`)
    }
    normalized[name] = id
  }
  return normalized
}

/**
 * The download manifest: Electron's Windows `release.json` shape (what
 * videorc-web's download route reads) with `app: "gpui"`, the Beta channel and
 * the GPUI keys. Deterministic from its inputs, so the publish step can rebuild
 * it and require the candidate's file byte for byte.
 */
export function buildGpuiWindowsReleaseManifest({
  releaseId,
  sha256,
  sizeBytes,
  sourceCommit,
  publisherName,
  releasedAt,
  binaryIds = undefined
}) {
  const { version, number } = parseGpuiWindowsReleaseId(releaseId)
  const filename = windowsUpdateFileName(version)
  if (!/^[a-f0-9]{64}$/.test(sha256 ?? '')) throw new Error('sha256 is not a lowercase hex SHA-256')
  if (!Number.isSafeInteger(sizeBytes) || sizeBytes <= 0) {
    throw new Error(`sizeBytes ${sizeBytes} is not a positive integer`)
  }
  if (!/^[a-f0-9]{40}$/.test(sourceCommit ?? '')) {
    throw new Error('sourceCommit is not a lowercase full 40-character Git SHA')
  }
  if (typeof publisherName !== 'string' || !publisherName.trim()) {
    throw new Error('publisherName is empty: the GPUI updater checks every installer against it')
  }
  if (
    typeof releasedAt !== 'string' ||
    Number.isNaN(Date.parse(releasedAt)) ||
    new Date(releasedAt).toISOString() !== releasedAt
  ) {
    throw new Error(`releasedAt ${JSON.stringify(releasedAt)} is not a canonical UTC ISO time`)
  }
  const normalizedBinaryIds = normalizeWindowsBinaryIds(binaryIds)
  return {
    product: 'Videorc',
    app: 'gpui',
    channel: 'beta',
    releaseId,
    displayVersion: `${version} beta ${number}`,
    bundleVersion: version,
    platform: 'windows',
    architecture: 'x64',
    filename,
    objectKey: `releases/windows/${releaseId}/${filename}`,
    sha256,
    sizeBytes,
    minimumOS: GPUI_MINIMUM_WINDOWS,
    minimumWindows: GPUI_MINIMUM_WINDOWS,
    releasedAt,
    releaseNotesUrl: `${RELEASE_ORIGIN}/releases/${releaseId}`,
    knownIssuesUrl: GPUI_WINDOWS_KNOWN_ISSUES_URL,
    signingStatus: 'signed',
    publisherName: publisherName.trim(),
    sourceCommit,
    ...(normalizedBinaryIds ? { binaryIds: normalizedBinaryIds } : {})
  }
}

/**
 * The signing job's last write: `latest.yml`, `release.json` and the `.sha256`
 * beside the signed installer in `dir`. Never overwrites one of them. When
 * `stagedDir` (`win-unpacked`) is passed, reads the signed PE CodeView RSDS
 * symbol IDs from `Videorc.exe`, `videorc-backend.exe` and `videorc-mcp.exe`
 * and records them in `release.json` so the release Mac publisher can match
 * stored symbols without unpacking the NSIS installer.
 */
export async function writeGpuiWindowsCandidate({
  dir,
  releaseId,
  sourceCommit,
  publisherName,
  releasedAt = new Date().toISOString(),
  stagedDir = null,
  log = () => {}
}) {
  const { version } = parseGpuiWindowsReleaseId(releaseId)
  const filename = windowsUpdateFileName(version)
  const installer = join(dir, filename)
  if (!existsSync(installer)) throw new Error(`${filename} is not in ${dir}`)
  const outputs = [GPUI_WINDOWS_MANIFEST_FILE, `${filename}.sha256`].map((name) => join(dir, name))
  const present = outputs.filter((file) => existsSync(file))
  if (present.length) throw new Error(`${present.join(', ')} already exists: never overwritten`)
  // The feed file (and its own no-overwrite check), from the generator every
  // GPUI feed comes from. The installer is already in `dir`: used in place.
  const feed = await buildWindowsUpdate({
    installer,
    out: dir,
    version,
    releaseDate: releasedAt,
    log
  })
  const bytes = readFileSync(installer)
  const sha256 = sha256Hex(bytes)
  const binaryIds = stagedDir ? readPackagedBinaryIds('windows', stagedDir) : undefined
  const manifest = buildGpuiWindowsReleaseManifest({
    publisherName,
    releaseId,
    releasedAt,
    sha256,
    sizeBytes: bytes.byteLength,
    sourceCommit,
    ...(binaryIds !== undefined ? { binaryIds } : {})
  })
  writeFileSync(join(dir, `${filename}.sha256`), sha256FileText({ sha256, filename }))
  writeFileSync(join(dir, GPUI_WINDOWS_MANIFEST_FILE), jsonText(manifest))
  log(`wrote ${GPUI_WINDOWS_MANIFEST_FILE}, ${filename}.sha256 and ${basename(feed.feed)}`)
  return { manifest, feed: feed.feed }
}

const SIGNER_CN = (subjectOrName) => {
  const text = String(subjectOrName ?? '').trim()
  if (!text.includes('=')) return text
  const cn = /(?:^|,)\s*CN=("([^"]*)"|[^,]*)/.exec(text)
  return cn ? (cn[2] ?? cn[1]).trim() : ''
}

/**
 * Every problem with a GPUI Windows candidate folder, as plain sentences; an
 * empty list is a candidate the feed and the download may be built from.
 *
 * `expect` pins what the caller already knows (`releaseId`, `sourceCommit`,
 * `publisherName`). `readSignature` (Windows only) re-reads the installer's
 * Authenticode signature; elsewhere the signing job's record, bound to the
 * installer by its SHA-256, is what says it was signed.
 */
export function gpuiWindowsCandidateProblems(dir, { expect = {}, readSignature = null } = {}) {
  const problems = []
  const need = (name) => {
    const file = join(dir, name)
    if (!existsSync(file)) problems.push(`${name} is missing`)
    return existsSync(file) ? file : null
  }
  const manifestPath = need(GPUI_WINDOWS_MANIFEST_FILE)
  if (!manifestPath) return { problems }
  let manifest
  try {
    manifest = readJson(manifestPath)
  } catch (error) {
    return { problems: [`${GPUI_WINDOWS_MANIFEST_FILE} is not JSON: ${error.message}`] }
  }
  let rebuilt
  try {
    rebuilt = buildGpuiWindowsReleaseManifest(manifest)
  } catch (error) {
    return { problems: [`${GPUI_WINDOWS_MANIFEST_FILE}: ${error.message}`], manifest }
  }
  if (readFileSync(manifestPath, 'utf8') !== jsonText(rebuilt)) {
    problems.push(
      `${GPUI_WINDOWS_MANIFEST_FILE} is not the GPUI Windows manifest its own fields make (a field is missing, extra, changed or reordered)`
    )
  }
  for (const [field, wanted] of Object.entries(expect)) {
    if (wanted !== undefined && wanted !== null && rebuilt[field] !== wanted) {
      problems.push(
        `${GPUI_WINDOWS_MANIFEST_FILE} ${field} is ${rebuilt[field]}, expected ${wanted}`
      )
    }
  }
  const { filename, bundleVersion: version } = rebuilt

  const installer = need(filename)
  let facts = null
  if (installer) {
    const bytes = readFileSync(installer)
    facts = {
      sha256: sha256Hex(bytes),
      sha512: createHash('sha512').update(bytes).digest('base64'),
      sizeBytes: bytes.byteLength
    }
    if (!isWindowsPe(installer)) problems.push(`${filename} is not a Windows executable`)
    if (facts.sha256 !== rebuilt.sha256 || facts.sizeBytes !== rebuilt.sizeBytes) {
      problems.push(
        `${filename} is not the installer ${GPUI_WINDOWS_MANIFEST_FILE} names (size ${facts.sizeBytes} vs ${rebuilt.sizeBytes}, sha256 ${facts.sha256 === rebuilt.sha256 ? 'same' : 'different'})`
      )
    }
  }

  const shaPath = need(`${filename}.sha256`)
  if (shaPath && readFileSync(shaPath, 'utf8') !== sha256FileText(rebuilt)) {
    problems.push(`${filename}.sha256 is not "${rebuilt.sha256}  ${filename}"`)
  }

  const feedPath = need(WINDOWS_FEED_FILE)
  if (feedPath) {
    try {
      const feed = parseWindowsUpdateFeed(readFileSync(feedPath, 'utf8'))
      if (feed.version !== version) problems.push(`latest.yml says ${feed.version}, not ${version}`)
      if (feed.path !== filename) problems.push(`latest.yml names ${feed.path}, not ${filename}`)
      if (feed.releaseDate !== rebuilt.releasedAt) {
        problems.push(
          `latest.yml releaseDate ${feed.releaseDate} is not releasedAt ${rebuilt.releasedAt}`
        )
      }
      if (facts && (feed.sha512 !== facts.sha512 || feed.files[0].size !== facts.sizeBytes)) {
        problems.push(
          `latest.yml's SHA-512 or size is not ${filename}'s: the updater would refuse it`
        )
      }
    } catch (error) {
      problems.push(`latest.yml: ${error.message}`)
    }
  }

  const signedPath = need(GPUI_WINDOWS_SIGNED_RECORD_FILE)
  if (signedPath) {
    let signed = null
    try {
      signed = readJson(signedPath)
    } catch (error) {
      problems.push(`${GPUI_WINDOWS_SIGNED_RECORD_FILE} is not JSON: ${error.message}`)
    }
    if (signed) {
      const triple = /^(\d+)\.(\d+)\.(\d+)/.exec(String(signed.productVersion ?? ''))
      for (const [ok, why] of [
        [signed.schemaVersion === 1, 'schemaVersion is not 1'],
        [
          signed.kind === 'videorc.gpui-windows-signed-installer',
          'kind is not the GPUI signed installer'
        ],
        [signed.version === version, `version ${signed.version} is not ${version}`],
        [signed.sourceCommit === rebuilt.sourceCommit, "sourceCommit is not the manifest's"],
        [signed.installer === filename, `installer ${signed.installer} is not ${filename}`],
        [signed.installerSha256 === rebuilt.sha256, "installerSha256 is not the manifest's"],
        [signed.installerSize === rebuilt.sizeBytes, "installerSize is not the manifest's"],
        [signed.authenticode === 'Valid', `authenticode is ${signed.authenticode}, not Valid`],
        [signed.updaterCheck === 'pass', `updaterCheck is ${signed.updaterCheck}, not pass`],
        [
          triple && triple.slice(1).map(Number).join('.') === version,
          `productVersion ${signed.productVersion} is not ${version}`
        ],
        [
          SIGNER_CN(signed.signerSubject) !== '' &&
            SIGNER_CN(signed.signerSubject) === SIGNER_CN(rebuilt.publisherName),
          `signer ${signed.signerSubject} is not the publisher ${rebuilt.publisherName}`
        ]
      ]) {
        if (!ok) problems.push(`${GPUI_WINDOWS_SIGNED_RECORD_FILE}: ${why}`)
      }
    }
  }

  const stagingPath = need(GPUI_WINDOWS_STAGING_RECORD_FILE)
  if (stagingPath) {
    try {
      const staging = readJson(stagingPath)
      if (staging.kind !== 'videorc.gpui-windows-unsigned-staging') {
        problems.push(`${GPUI_WINDOWS_STAGING_RECORD_FILE}: kind is not the GPUI staging manifest`)
      }
      if (staging.version !== version || staging.sourceCommit !== rebuilt.sourceCommit) {
        problems.push(`${GPUI_WINDOWS_STAGING_RECORD_FILE}: another version or source commit`)
      }
    } catch (error) {
      problems.push(`${GPUI_WINDOWS_STAGING_RECORD_FILE} is not JSON: ${error.message}`)
    }
  }

  if (installer && readSignature) {
    const signature = readSignature(installer)
    if (signature?.status !== 'Valid') {
      problems.push(`${filename}: Authenticode ${signature?.status ?? 'unreadable'}, not Valid`)
    } else if (!signature.timestampPresent) {
      problems.push(`${filename}: the signature has no timestamp`)
    } else if (signature.publisher !== SIGNER_CN(rebuilt.publisherName)) {
      problems.push(`${filename}: signed by ${signature.publisher}, not ${rebuilt.publisherName}`)
    }
  }

  return { problems, manifest: rebuilt, installer, facts }
}

/** The candidate, checked: throws every problem at once. */
export function readGpuiWindowsCandidate(dir, options = {}) {
  const result = gpuiWindowsCandidateProblems(dir, options)
  if (result.problems.length) {
    throw new Error(`the GPUI Windows candidate in ${dir}:\n  - ${result.problems.join('\n  - ')}`)
  }
  return {
    dir,
    manifest: result.manifest,
    manifestText: jsonText(result.manifest),
    installer: result.installer,
    sha256Text: sha256FileText(result.manifest),
    feedPath: join(dir, WINDOWS_FEED_FILE),
    feedSizeBytes: statSync(join(dir, WINDOWS_FEED_FILE)).size
  }
}

/** Windows only: the Authenticode reader the validator takes. */
export const authenticodeReader = () =>
  process.platform === 'win32' ? readAuthenticodeSignature : null
