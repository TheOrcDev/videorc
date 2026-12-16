// The GPUI Linux AppImage's public download (W280, after plan 262 D4).
//
// `release-linux-alpha.yml app=gpui` stores the candidate privately under
// candidates/linux-alpha/<releaseId>/<sourceCommit>/gpui/ (six key parts).
// videorc-web's Linux key check accepts releases/linux-<channel>/<releaseId>/<file>
// or a five-part Electron candidate key, never the GPUI one, and the
// candidate's own release.json already names the public key. So the public
// download is a create-only copy, and nothing else (<channel> is the release
// id's track: alpha for 0.39.1-alpha.1, beta from 0.39.2-beta.1 on, owner
// 2026-12-16; the private candidate stays under candidates/linux-alpha/):
//
//   releases/linux-<channel>/<releaseId>/<AppImage>          immutable, the candidate's bytes
//   releases/linux-<channel>/<releaseId>/<AppImage>.sha256   immutable, the candidate's sidecar
//   releases/linux-<channel>/<releaseId>/release.json        immutable, written last
//
// The public release.json is the candidate's, field for field, with three
// changes: `acceptanceStatus: waived`, `acceptanceRecordUrl` (the record at a
// pinned commit) and `stage` (`release` on an Alpha, what every public Linux
// Alpha says; `public` on a Beta, what videorc-web's Beta check reads). The
// record is the release owner's waiver of that track
// (`videorc-linux-alpha-owner-waiver` or `videorc-linux-beta-owner-waiver`,
// committed as docs/acceptance/linux-<channel>/<releaseId>.json):
// `linux-acceptance-record.mjs` refuses a physical PASS record on an Alpha, and
// this publisher takes waivers only. The record is read from git at a commit
// whose record is still the one on `origin/main`, and checked against the
// exact candidate, its byte size included, before anything is written.
//
// Every object goes through `publishReleaseUploadPhases` (create-only PUTs,
// read back after each), origin by origin, mirrors first and the primary last.
// Before the first write every key on every origin is inspected: a key that
// already holds other bytes stops the run with nothing written. A key that
// already holds these exact bytes is reused, so a run that stopped half way can
// be repeated. Finally release.json is read back as text and must equal what
// was sent.
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { createWriteStream, existsSync } from 'node:fs'
import { mkdir, rename, rm, stat } from 'node:fs/promises'
import { join } from 'node:path'
import { Readable } from 'node:stream'
import { pipeline } from 'node:stream/promises'

import {
  assertLinuxAcceptanceRecord,
  isLinuxOwnerWaiverShaped,
  linuxCandidateReleaseIdOf
} from './linux-acceptance-record.mjs'
import {
  assertLinuxAlphaReleaseManifest,
  formatSha256File,
  assertLinuxAppImageFilename,
  linuxAlphaAppImageFilename,
  linuxDefaultMinimumOS,
  linuxKnownIssuesUrl,
  linuxPublicPrefix,
  linuxPublicStage,
  parseLinuxAlphaReleaseId,
  sha256File
} from './linux-alpha-release.mjs'
import {
  assertPendingLinuxCandidateManifest,
  linuxCandidatePrefix
} from './linux-release-candidate.mjs'
import {
  buildSignedS3Request,
  inspectReleaseUploadArtifact,
  publishReleaseUploadPhases
} from './release-upload-s3.mjs'

export const LINUX_PUBLIC_RECORD_REPOSITORY = 'TheOrcDev/videorc'
export const LINUX_PUBLIC_APP = 'gpui'
// The types the 0.39.1-alpha.1 objects were stored with, so a repeat run or
// --verify on them reads "identical".
export const LINUX_PUBLIC_CONTENT_TYPES = Object.freeze({
  appimage: 'application/octet-stream',
  sha256: 'text/plain; charset=utf-8',
  manifest: 'application/json'
})

const COMMIT = /^[a-f0-9]{40}$/

export class LinuxPublicReleaseError extends Error {
  constructor(code, message) {
    super(message)
    this.name = 'LinuxPublicReleaseError'
    this.code = code
  }
}

const fail = (code, message) => {
  throw new LinuxPublicReleaseError(code, message)
}
const sha256Hex = (bytes) => createHash('sha256').update(bytes).digest('hex')

/** The committed record's path in the repo, `docs/acceptance/linux-<channel>/<id>.json`. */
export function linuxAcceptanceRecordPath(releaseId) {
  const { channel } = parseLinuxAlphaReleaseId(releaseId)
  return `docs/acceptance/linux-${channel}/${releaseId}.json`
}

/** The commit-pinned GitHub URL the public release.json names. */
export function linuxAcceptanceRecordUrl({ releaseId, recordCommit }) {
  if (!COMMIT.test(recordCommit ?? '')) {
    fail('invalid-record-commit', 'The record commit must be a full 40-character lowercase SHA.')
  }
  return `https://github.com/${LINUX_PUBLIC_RECORD_REPOSITORY}/blob/${recordCommit}/${linuxAcceptanceRecordPath(releaseId)}`
}

/** The three public keys for this release, and nothing else. */
export function linuxPublicKeys({ releaseId, filename }) {
  const { bundleVersion } = parseLinuxAlphaReleaseId(releaseId)
  if (assertLinuxAppImageFilename(filename) !== linuxAlphaAppImageFilename(bundleVersion)) {
    fail(
      'linux-public-filename-mismatch',
      `${filename} is not the AppImage of ${releaseId} (${linuxAlphaAppImageFilename(bundleVersion)}).`
    )
  }
  const prefix = `${linuxPublicPrefix(releaseId)}/${releaseId}`
  return {
    appimage: `${prefix}/${filename}`,
    sha256: `${prefix}/${filename}.sha256`,
    manifest: `${prefix}/release.json`
  }
}

export function assertLinuxPublicKeys(artifacts, { releaseId, filename }) {
  const allowed = new Set(Object.values(linuxPublicKeys({ releaseId, filename })))
  for (const artifact of artifacts) {
    if (!allowed.has(artifact.objectKey)) {
      fail(
        'linux-public-key-refused',
        `The Linux public publisher refuses ${artifact.objectKey}: it is not one of ${[...allowed].join(', ')}.`
      )
    }
    if (artifact.immutable !== true) {
      fail('linux-public-not-immutable', `${artifact.objectKey} must be written create-only.`)
    }
  }
}

/**
 * The public release.json from the stored candidate and the committed record.
 * Throws unless the candidate is a pending GPUI candidate and the record
 * accepts exactly this AppImage (`assertLinuxAcceptanceRecord`).
 *
 * `releaseId` is the public id (default: the candidate's). It differs from the
 * candidate's only when the record is a Beta waiver whose `candidateReleaseId`
 * names this Alpha candidate (0.39.2: built as 0.39.2-alpha.1, published as
 * 0.39.2-beta.1). Then every field that follows from the id is the Beta's: the
 * channel, display version, public key, release notes, known issues page and
 * the Beta's minimum-OS words. The bytes, size, SHA-256, source commit and
 * build time stay the candidate's.
 */
export function buildLinuxPublicManifest({
  candidate,
  record,
  recordCommit,
  releaseId = candidate?.releaseId,
  now = new Date()
}) {
  assertPendingLinuxCandidateManifest(candidate)
  if (releaseId !== candidate.releaseId) {
    if (
      record?.releaseId !== releaseId ||
      linuxCandidateReleaseIdOf(record) !== candidate.releaseId
    ) {
      fail(
        'candidate-release-id-mismatch',
        `The candidate is ${candidate.releaseId}; publishing it as ${releaseId} needs a Beta waiver for ${releaseId} whose candidateReleaseId is ${candidate.releaseId}.`
      )
    }
  }
  if (candidate.app !== LINUX_PUBLIC_APP) {
    fail(
      'candidate-not-gpui',
      `The candidate's release.json says app ${JSON.stringify(candidate.app)}; this publishes the GPUI AppImage only.`
    )
  }
  assertLinuxAcceptanceRecord(record, {
    app: LINUX_PUBLIC_APP,
    appImageSha256: candidate.sha256,
    candidateReleaseId: candidate.releaseId,
    filename: candidate.filename,
    now,
    releaseId,
    releasedAt: candidate.releasedAt,
    sizeBytes: candidate.sizeBytes,
    sourceCommit: candidate.sourceCommit
  })
  // The legacy Electron waivers may omit artifact.sizeBytes; a GPUI waiver must
  // name the candidate's exact size.
  if (record.artifact?.sizeBytes !== candidate.sizeBytes) {
    fail(
      'record-size-mismatch',
      `The record's artifact.sizeBytes (${record.artifact?.sizeBytes ?? 'missing'}) is not the candidate's ${candidate.sizeBytes}.`
    )
  }
  // assertLinuxAcceptanceRecord already refuses a PASS record on an Alpha. A
  // Beta PASS record is plan 257's physical path, which this publisher does not
  // take: it would need acceptanceStatus pass, not waived.
  if (!isLinuxOwnerWaiverShaped(record)) {
    fail(
      'record-not-waiver',
      "This publisher ships a Linux release on the release owner's waiver only."
    )
  }
  const acceptanceStatus = 'waived'
  const promoted = releaseId !== candidate.releaseId
  const { bundleVersion, channel, prereleaseNumber } = parseLinuxAlphaReleaseId(releaseId)
  const manifest = {
    ...candidate,
    ...(promoted
      ? {
          channel,
          releaseId,
          displayVersion: `${bundleVersion} ${channel} ${prereleaseNumber}`,
          objectKey: `${linuxPublicPrefix(releaseId)}/${releaseId}/${candidate.filename}`,
          minimumOS: linuxDefaultMinimumOS(releaseId),
          releaseNotesUrl: `https://www.videorc.com/releases/${releaseId}`,
          knownIssuesUrl: linuxKnownIssuesUrl(releaseId)
        }
      : {}),
    acceptanceStatus,
    acceptanceRecordUrl: linuxAcceptanceRecordUrl({ recordCommit, releaseId }),
    stage: linuxPublicStage(releaseId)
  }
  assertLinuxAlphaReleaseManifest(manifest, { requireAccepted: true })
  return { acceptanceStatus, manifest }
}

function git(repoRoot, args) {
  const result = spawnSync('git', args, { cwd: repoRoot, encoding: 'utf8' })
  return { ok: result.status === 0, stdout: result.stdout ?? '', stderr: result.stderr ?? '' }
}

/**
 * The committed record at `recordCommit` (default: the newest commit on
 * `recordRef` that touched it). The commit must be on `recordRef`, and the
 * record must still be on `recordRef` with the same bytes, so the URL the
 * public release.json names is reviewed, merged and current: a record that was
 * reverted or replaced since that commit is refused.
 */
export function readLinuxAcceptanceRecordAtCommit({
  repoRoot,
  releaseId,
  recordCommit = null,
  recordRef = 'origin/main'
}) {
  const path = linuxAcceptanceRecordPath(releaseId)
  if (!git(repoRoot, ['rev-parse', '--verify', '--quiet', `${recordRef}^{commit}`]).ok) {
    fail(
      'record-ref-missing',
      `${recordRef} is not a commit here: run git fetch origin main first.`
    )
  }
  let commit = recordCommit
  if (commit === null || commit === undefined) {
    commit = git(repoRoot, ['log', '-1', '--format=%H', recordRef, '--', path]).stdout.trim()
    if (!commit) {
      fail(
        'record-missing',
        `${path} is not on ${recordRef}: merge the record PR first (gpui.md, The Linux switch, step 2).`
      )
    }
  }
  if (!COMMIT.test(commit)) {
    fail('invalid-record-commit', 'The record commit must be a full 40-character lowercase SHA.')
  }
  if (!git(repoRoot, ['merge-base', '--is-ancestor', commit, recordRef]).ok) {
    fail('record-commit-not-merged', `Record commit ${commit} is not on ${recordRef}.`)
  }
  const shown = git(repoRoot, ['show', `${commit}:${path}`])
  if (!shown.ok) fail('record-missing', `${path} does not exist at ${commit}.`)
  const onRef = git(repoRoot, ['rev-parse', '--verify', '--quiet', `${recordRef}:${path}`])
  if (!onRef.ok) {
    fail('record-removed', `${path} is no longer on ${recordRef}: it was removed after ${commit}.`)
  }
  const atCommit = git(repoRoot, ['rev-parse', '--verify', '--quiet', `${commit}:${path}`])
  if (onRef.stdout.trim() !== atCommit.stdout.trim()) {
    fail(
      'record-superseded',
      `${path} on ${recordRef} differs from ${commit}: pin the commit of the current record.`
    )
  }
  let record
  try {
    record = JSON.parse(shown.stdout)
  } catch {
    fail('record-json', `${path} at ${commit} is not valid JSON.`)
  }
  return { path, record, recordCommit: commit }
}

/**
 * Reads the stored candidate's release.json and sidecar. Every origin that has
 * the candidate must hold the same release.json and a sidecar that matches it;
 * the last one (the primary when it has it) is the source of the AppImage bytes.
 */
export async function readLinuxCandidate({
  targets,
  transportFor = () => null,
  readText,
  releaseId,
  sourceCommit
}) {
  const prefix = linuxCandidatePrefix({ app: LINUX_PUBLIC_APP, releaseId, sourceCommit })
  const found = []
  const missing = []
  for (const target of targets) {
    const text = await readText({
      config: target.config,
      objectKey: `${prefix}/release.json`,
      transport: transportFor(target)
    })
    if (text === null) missing.push(target.name)
    else found.push({ target, text })
  }
  if (!found.length) {
    fail(
      'candidate-missing',
      `No origin holds ${prefix}/release.json (looked at ${targets.map((target) => target.name).join(', ')}).`
    )
  }
  if (new Set(found.map(({ text }) => text)).size > 1) {
    fail(
      'candidate-origins-disagree',
      `The origins hold different ${prefix}/release.json: ${found.map(({ target }) => target.name).join(', ')}.`
    )
  }
  const { target: source, text } = found.at(-1)
  let candidate
  try {
    candidate = JSON.parse(text)
  } catch {
    fail('candidate-json', `${prefix}/release.json on ${source.name} is not valid JSON.`)
  }
  assertPendingLinuxCandidateManifest(candidate, { releaseId, sourceCommit })
  const sidecarKey = `${prefix}/${candidate.filename}.sha256`
  for (const { target } of found) {
    const sidecar = await readText({
      config: target.config,
      objectKey: sidecarKey,
      transport: transportFor(target)
    })
    if (sidecar !== formatSha256File(candidate)) {
      fail(
        'candidate-sidecar-mismatch',
        `${sidecarKey} on ${target.name} is ${sidecar === null ? 'missing' : 'not the release.json SHA-256'}.`
      )
    }
  }
  return { candidate, missing, prefix, source }
}

/**
 * Downloads the candidate AppImage to `<workDir>/<filename>` and checks its
 * size and SHA-256 against release.json. A file already there with exactly
 * those bytes is reused; any other file there is refused, never replaced.
 */
export async function fetchLinuxCandidateAppImage({
  candidate,
  prefix,
  source,
  transport,
  workDir
}) {
  await mkdir(workDir, { recursive: true })
  const path = join(workDir, candidate.filename)
  if (existsSync(path)) {
    const sizeBytes = (await stat(path)).size
    if (sizeBytes === candidate.sizeBytes && (await sha256File(path)) === candidate.sha256) {
      return { path, reused: true }
    }
    fail(
      'local-appimage-differs',
      `${path} exists and is not the candidate's AppImage: move it away, it is never overwritten.`
    )
  }
  const objectKey = `${prefix}/${candidate.filename}`
  const partial = `${path}.partial`
  await rm(partial, { force: true })
  const signed = buildSignedS3Request({ config: source.config, method: 'GET', objectKey })
  const response = await transport.request(signed.url, {
    headers: { ...signed.headers, 'accept-encoding': 'identity' },
    method: 'GET'
  })
  if (!response.ok || !response.body) {
    if (typeof response.body?.destroy === 'function') response.body.destroy()
    else await response.body?.cancel?.()
    fail(
      'candidate-download-failed',
      `GET ${objectKey} on ${source.name}: HTTP ${response.status}.`
    )
  }
  const hash = createHash('sha256')
  let sizeBytes = 0
  const body =
    typeof response.body.getReader === 'function' ? Readable.fromWeb(response.body) : response.body
  await pipeline(
    body,
    async function* (chunks) {
      for await (const chunk of chunks) {
        sizeBytes += chunk.byteLength
        if (sizeBytes > candidate.sizeBytes) {
          fail('candidate-download-mismatch', `${objectKey} is larger than release.json says.`)
        }
        hash.update(chunk)
        yield chunk
      }
    },
    createWriteStream(partial, { flags: 'wx' })
  ).catch(async (error) => {
    await rm(partial, { force: true })
    throw error
  })
  const sha256 = hash.digest('hex')
  if (sizeBytes !== candidate.sizeBytes || sha256 !== candidate.sha256) {
    await rm(partial, { force: true })
    fail(
      'candidate-download-mismatch',
      `${objectKey} on ${source.name} is ${sizeBytes} bytes, sha256 ${sha256}; release.json says ${candidate.sizeBytes} bytes, sha256 ${candidate.sha256}.`
    )
  }
  await rename(partial, path)
  return { path, reused: false }
}

function inlineArtifact({ label, objectKey, bytes }) {
  return {
    body: bytes,
    contentType: LINUX_PUBLIC_CONTENT_TYPES[label],
    immutable: true,
    label,
    objectKey,
    sha256: sha256Hex(bytes),
    sizeBytes: bytes.byteLength
  }
}

/**
 * What gets written, in order: the AppImage, its sidecar, release.json last.
 * The AppImage file must already be the candidate's bytes.
 */
export async function planLinuxPublicRelease({ manifest, appImagePath, acceptanceStatus }) {
  assertLinuxAlphaReleaseManifest(manifest, { requireAccepted: true })
  const keys = linuxPublicKeys(manifest)
  const sizeBytes = (await stat(appImagePath)).size
  const sha256 = await sha256File(appImagePath)
  if (sizeBytes !== manifest.sizeBytes || sha256 !== manifest.sha256) {
    fail('local-appimage-differs', `${appImagePath} is not the AppImage release.json describes.`)
  }
  const manifestText = `${JSON.stringify(manifest, null, 2)}\n`
  const artifacts = [
    {
      contentType: LINUX_PUBLIC_CONTENT_TYPES.appimage,
      immutable: true,
      label: 'appimage',
      objectKey: keys.appimage,
      path: appImagePath,
      sha256,
      sizeBytes
    },
    inlineArtifact({
      bytes: Buffer.from(formatSha256File(manifest)),
      label: 'sha256',
      objectKey: keys.sha256
    }),
    inlineArtifact({
      bytes: Buffer.from(manifestText),
      label: 'manifest',
      objectKey: keys.manifest
    })
  ]
  assertLinuxPublicKeys(artifacts, manifest)
  return {
    acceptanceStatus,
    artifacts,
    filename: manifest.filename,
    manifest,
    manifestText,
    releaseId: manifest.releaseId
  }
}

/**
 * Every key on every origin, before anything is written. Throws (create-only
 * refusal) when any key holds other bytes; otherwise returns the states.
 */
export async function preflightLinuxPublicRelease({
  plan,
  targets,
  transportFor = () => null,
  inspect = inspectReleaseUploadArtifact
}) {
  assertLinuxPublicKeys(plan.artifacts, plan)
  const states = []
  for (const target of targets) {
    for (const artifact of plan.artifacts) {
      const { state } = await inspect({
        artifact,
        config: target.config,
        transport: transportFor(target)
      })
      states.push({ objectKey: artifact.objectKey, state, target: target.name })
    }
  }
  const collisions = states.filter(({ state }) => state !== 'missing' && state !== 'identical')
  if (collisions.length) {
    fail(
      'linux-public-collision',
      `Refusing to overwrite: ${collisions.map(({ target, objectKey }) => `[${target}] ${objectKey}`).join(', ')} already hold other bytes. Nothing was written.`
    )
  }
  return states
}

/** Reads release.json back as text on one origin; it must equal what was sent. */
async function assertManifestReadBack({ plan, target, transportFor, readText }) {
  const objectKey = linuxPublicKeys(plan).manifest
  const text = await readText({ config: target.config, objectKey, transport: transportFor(target) })
  if (text !== plan.manifestText) {
    fail(
      'linux-public-read-back-mismatch',
      `[${target.name}] ${objectKey} does not read back exactly as sent (${text === null ? 'missing' : `${Buffer.byteLength(text)} bytes`}).`
    )
  }
}

/** Publishes to each target in order (mirrors first, primary last). */
export async function publishLinuxPublicRelease({
  plan,
  targets,
  transportFor = () => null,
  readText,
  onPublished = () => {},
  publishPhases = publishReleaseUploadPhases,
  inspect = inspectReleaseUploadArtifact
}) {
  if (!targets.length) fail('no-origin', 'No release origin to publish to.')
  await preflightLinuxPublicRelease({ inspect, plan, targets, transportFor })
  const published = []
  for (const target of targets) {
    const results = await publishPhases({
      artifacts: plan.artifacts,
      config: target.config,
      onPublished: (entry) => onPublished({ target: target.name, ...entry }),
      transport: transportFor(target),
      verifyAfterPut: true
    })
    await assertManifestReadBack({ plan, readText, target, transportFor })
    published.push({ results, target: target.name })
  }
  return published
}

/** Reads back every public object on every origin, no writes. */
export async function verifyLinuxPublicRelease({
  plan,
  targets,
  transportFor = () => null,
  readText,
  inspect = inspectReleaseUploadArtifact
}) {
  assertLinuxPublicKeys(plan.artifacts, plan)
  const checks = []
  for (const target of targets) {
    for (const artifact of plan.artifacts) {
      const { state } = await inspect({
        artifact,
        config: target.config,
        transport: transportFor(target)
      })
      checks.push({ objectKey: artifact.objectKey, state, target: target.name })
    }
    const objectKey = linuxPublicKeys(plan).manifest
    const text = await readText({
      config: target.config,
      objectKey,
      transport: transportFor(target)
    })
    checks.push({
      objectKey: `${objectKey} (text)`,
      state: text === plan.manifestText ? 'identical' : text === null ? 'missing' : 'different',
      target: target.name
    })
  }
  return checks
}

/**
 * The --verify verdict. Every check must be identical, and an origin that could
 * not be reached fails the verify unless `allowSkipped`; then the line names it.
 */
export function summarizeLinuxPublicVerify({
  checks,
  verified,
  skipped = [],
  allowSkipped = false
}) {
  const bad = checks.filter(({ state }) => state !== 'identical')
  if (bad.length) {
    fail(
      'linux-public-verify-failed',
      `Not identical: ${bad.map(({ target, objectKey, state }) => `[${target}] ${objectKey} ${state}`).join(', ')}.`
    )
  }
  if (!verified.length) fail('linux-public-verify-failed', 'No origin was verified.')
  if (skipped.length && !allowSkipped) {
    fail(
      'linux-public-verify-incomplete',
      `Verified ${verified.join(', ')} only: ${skipped.join(', ')} could not be reached. Run it again, or set VIDEORC_RELEASE_ALLOW_MIRROR_ONLY=1 to accept a partial verify.`
    )
  }
  return skipped.length
    ? `VERIFY (PARTIAL): every public object matches on ${verified.join(', ')}; NOT verified on ${skipped.join(', ')} (unreachable)`
    : `VERIFY: every public object matches on ${verified.join(', ')}`
}

/** What a person reads before anything is sent. */
export function formatLinuxPublicPlan({ plan, source, prefix, recordCommit, targets }) {
  const lines = [
    `GPUI Linux download ${plan.releaseId} (${plan.filename}), acceptance ${plan.acceptanceStatus}`,
    `candidate ${prefix}/ on ${source.name}`,
    `record ${linuxAcceptanceRecordPath(plan.releaseId)} at ${recordCommit}`
  ]
  for (const [index, target] of targets.entries()) {
    lines.push(
      `origin ${index + 1}/${targets.length}: ${target.name}${index === targets.length - 1 ? ' (last)' : ''}`
    )
  }
  for (const artifact of plan.artifacts) {
    lines.push(
      `PUT once (create-only) ${artifact.objectKey}  ${artifact.sizeBytes} bytes  sha256 ${artifact.sha256}  ${artifact.contentType}`
    )
  }
  for (const line of plan.manifestText.trimEnd().split('\n')) lines.push(`    ${line}`)
  return lines
}
