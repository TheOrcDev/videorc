// Plan 280: permanent private archival and pre-publish verification of split
// GPUI release debug symbols (`.dSYM`, `.debug`, `.pdb` archives), strictly
// outside every public download, update-feed, and changelog prefix.
//
// Keys written (and nothing else, enforced by `assertPrivateSymbolsObjectKey`):
//
//   symbols/<platform>/<releaseId>/<sourceCommit>/<archive>          immutable
//   symbols/<platform>/<releaseId>/<sourceCommit>/<archive>.sha256   immutable
//   symbols/<platform>/<releaseId>/<sourceCommit>/symbols-manifest.json immutable
//
// Never writes under `releases/`, `updates/`, `changelog/`, or any `latest*.yml`
// or `release.json` key. `videorc-web` only presigns `releases/...` and
// `updates/...`, so `symbols/...` stays permanently private and immutable.

import { createHash } from 'node:crypto'
import { createReadStream, existsSync, readFileSync, statSync } from 'node:fs'
import { basename, dirname, join } from 'node:path'

import { parseGpuiReleaseId } from './gpui-download-publish.mjs'
import { RELEASE_BUNDLED_OAUTH_ENV } from './release-bundled-oauth.mjs'
import { inspectReleaseUploadArtifact, publishReleaseUploadPhases } from './release-upload-s3.mjs'

export const SYMBOLS_STORAGE_ROOT = 'symbols'
export const SYMBOLS_MANIFEST_FILENAME = 'symbols-manifest.json'
export const SYMBOLS_MANIFEST_SCHEMA_VERSION = 1
export const SYMBOLS_PLATFORMS = Object.freeze(['macos', 'windows', 'linux'])

export const EXPECTED_SYMBOL_BINARIES = Object.freeze({
  macos: Object.freeze(['Videorc', 'videorc-backend', 'videorc-mcp']),
  linux: Object.freeze(['Videorc', 'videorc-backend', 'videorc-mcp']),
  windows: Object.freeze(['Videorc.exe', 'videorc-backend.exe', 'videorc-mcp.exe'])
})

const SOURCE_COMMIT = /^[a-f0-9]{40}$/
const ARCHIVE_PATTERN = Object.freeze({
  macos: /^Videorc-\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?-mac-arm64-symbols\.tar\.gz$/,
  windows: /^Videorc-\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?-win-x64-symbols\.zip$/,
  linux: /^Videorc-\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?-linux-x64-symbols\.tar\.gz$/
})
const CONTENT_TYPES = Object.freeze({
  macos: 'application/gzip',
  windows: 'application/zip',
  linux: 'application/gzip'
})
const JSON_TYPE = 'application/json'
const SHA256_TYPE = 'text/plain; charset=utf-8'

const FORBIDDEN_PREFIXES = [
  'releases/',
  'updates/',
  'changelog/',
  'latest-mac.yml',
  'latest-linux.yml',
  'latest.yml'
]

function sha256Buffer(bytes) {
  return createHash('sha256').update(bytes).digest('hex')
}

export async function sha256FileStream(filePath) {
  const hash = createHash('sha256')
  for await (const chunk of createReadStream(filePath)) {
    hash.update(chunk)
  }
  return hash.digest('hex')
}

// ---------------------------------------------------------------------------
// Binary / symbol identifier parsers (pure)
// ---------------------------------------------------------------------------

/** Extracts the lowercase hex GNU Build ID from `readelf -n` output. */
export function parseElfGnuBuildIdFromReadelf(output) {
  const match = /Build ID:\s*([0-9a-fA-F]{16,})/.exec(String(output ?? ''))
  return match ? match[1].toLowerCase() : null
}

/** Extracts the uppercase Mach-O UUID from `dwarfdump --uuid` output. */
export function parseMachoUuidFromDwarfdump(output) {
  const match =
    /UUID:\s*([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})/.exec(
      String(output ?? '')
    )
  return match ? match[1].toUpperCase() : null
}

/**
 * Extracts the Windows PE CodeView RSDS PDB identifier (`<32-hex-GUID><age-hex>`)
 * directly from a PE32 / PE32+ executable buffer. Pure, host-agnostic.
 */
export function parsePeCodeviewId(buf) {
  if (!Buffer.isBuffer(buf) || buf.length < 0x40) return null
  if (buf[0] !== 0x4d || buf[1] !== 0x5a) return null // MZ
  const peOffset = buf.readUInt32LE(0x3c)
  if (peOffset + 24 > buf.length) return null
  if (
    buf[peOffset] !== 0x50 ||
    buf[peOffset + 1] !== 0x45 ||
    buf[peOffset + 2] !== 0 ||
    buf[peOffset + 3] !== 0
  ) {
    return null
  }
  const numSections = buf.readUInt16LE(peOffset + 6)
  const optHeaderSize = buf.readUInt16LE(peOffset + 20)
  const optStart = peOffset + 24
  const sectionsStart = optStart + optHeaderSize
  if (optStart + 2 > buf.length || sectionsStart + numSections * 40 > buf.length) return null

  const magic = buf.readUInt16LE(optStart)
  // DataDirectory[6] is IMAGE_DIRECTORY_ENTRY_DEBUG.
  const dataDirOffset = magic === 0x20b ? optStart + 112 : magic === 0x10b ? optStart + 96 : -1
  if (dataDirOffset < 0 || dataDirOffset + 7 * 8 > optStart + optHeaderSize) return null
  const debugRva = buf.readUInt32LE(dataDirOffset + 6 * 8)
  const debugSize = buf.readUInt32LE(dataDirOffset + 6 * 8 + 4)
  if (debugRva === 0 || debugSize < 28) return null

  const rvaToOffset = (rva) => {
    for (let i = 0; i < numSections; i += 1) {
      const s = sectionsStart + i * 40
      const vSize = buf.readUInt32LE(s + 8)
      const vAddr = buf.readUInt32LE(s + 12)
      const rawSize = buf.readUInt32LE(s + 16)
      const rawPtr = buf.readUInt32LE(s + 20)
      const span = Math.max(vSize, rawSize)
      if (rva >= vAddr && rva < vAddr + span) {
        return rawPtr + (rva - vAddr)
      }
    }
    return null
  }

  const debugFileOffset = rvaToOffset(debugRva)
  if (debugFileOffset === null || debugFileOffset + debugSize > buf.length) return null

  const count = Math.floor(debugSize / 28)
  for (let i = 0; i < count; i += 1) {
    const entry = debugFileOffset + i * 28
    const type = buf.readUInt32LE(entry + 12)
    if (type !== 2) continue // IMAGE_DEBUG_TYPE_CODEVIEW
    const sizeOfData = buf.readUInt32LE(entry + 16)
    const ptrRaw = buf.readUInt32LE(entry + 24)
    if (sizeOfData < 24 || ptrRaw + 24 > buf.length) continue
    // RSDS signature: 0x53445352 ('RSDS')
    if (
      buf[ptrRaw] !== 0x52 ||
      buf[ptrRaw + 1] !== 0x53 ||
      buf[ptrRaw + 2] !== 0x44 ||
      buf[ptrRaw + 3] !== 0x53
    ) {
      continue
    }
    const d1 = buf
      .readUInt32LE(ptrRaw + 4)
      .toString(16)
      .padStart(8, '0')
    const d2 = buf
      .readUInt16LE(ptrRaw + 8)
      .toString(16)
      .padStart(4, '0')
    const d3 = buf
      .readUInt16LE(ptrRaw + 10)
      .toString(16)
      .padStart(4, '0')
    const d4 = buf.subarray(ptrRaw + 12, ptrRaw + 20).toString('hex')
    const age = buf.readUInt32LE(ptrRaw + 20).toString(16)
    return `${d1}${d2}${d3}${d4}${age}`.toUpperCase()
  }
  return null
}

// ---------------------------------------------------------------------------
// Secret-leak guard for short-lived Actions handoff artifacts (Item 8)
// ---------------------------------------------------------------------------

/**
 * Verifies that none of the `VIDEORC_BUNDLED_*` OAuth secret values present
 * in `env` appear in any of `files`. Never prints or returns secret values.
 */
export async function scanFilesForBundledSecrets({ files, env = process.env }) {
  const needles = []
  for (const name of RELEASE_BUNDLED_OAUTH_ENV) {
    const value = env[name]?.trim()
    if (value && value.length >= 4) {
      needles.push({ name, bytes: Buffer.from(value, 'utf8') })
    }
  }
  const findings = []
  if (needles.length === 0) return { ok: true, checkedEnvCount: 0, findings }
  const maxNeedle = Math.max(...needles.map((n) => n.bytes.length))

  for (const filePath of files) {
    let tail = Buffer.alloc(0)
    const foundNames = new Set()
    for await (const chunk of createReadStream(filePath, { highWaterMark: 1024 * 1024 })) {
      const window = tail.length > 0 ? Buffer.concat([tail, chunk]) : chunk
      for (const needle of needles) {
        if (!foundNames.has(needle.name) && window.includes(needle.bytes)) {
          foundNames.add(needle.name)
          findings.push(`${basename(filePath)} contains ${needle.name}`)
        }
      }
      tail = window.length >= maxNeedle ? window.subarray(window.length - (maxNeedle - 1)) : window
    }
  }
  return { ok: findings.length === 0, checkedEnvCount: needles.length, findings }
}

// ---------------------------------------------------------------------------
// Manifest & object-key guards
// ---------------------------------------------------------------------------

export function assertPrivateSymbolsObjectKey(objectKey, { platform, releaseId, sourceCommit }) {
  if (typeof objectKey !== 'string' || objectKey.length === 0) {
    throw new Error('symbol object key must be a non-empty string')
  }
  if (objectKey.includes('..') || objectKey.startsWith('/')) {
    throw new Error(`unsafe symbol object key: ${objectKey}`)
  }
  for (const forbidden of FORBIDDEN_PREFIXES) {
    if (objectKey.startsWith(forbidden) || objectKey.includes(`/${forbidden}`)) {
      throw new Error(`symbol key must never touch public release space: ${objectKey}`)
    }
  }
  if (/(?:^|\/)release\.json$/.test(objectKey) || /\.(?:dmg|AppImage|exe)$/i.test(objectKey)) {
    throw new Error(`symbol key must never hold public installer or manifest files: ${objectKey}`)
  }
  const prefix = `${SYMBOLS_STORAGE_ROOT}/${platform}/${releaseId}/${sourceCommit}/`
  if (!objectKey.startsWith(prefix)) {
    throw new Error(`symbol object key ${objectKey} left private prefix ${prefix}`)
  }
  return objectKey
}

export function privateSymbolsPrefix({ platform, releaseId, sourceCommit }) {
  if (!SYMBOLS_PLATFORMS.includes(platform)) {
    throw new Error(
      `--platform must be one of ${SYMBOLS_PLATFORMS.join(', ')}, got ${String(platform)}`
    )
  }
  parseGpuiReleaseId(platform, releaseId)
  if (!SOURCE_COMMIT.test(sourceCommit ?? '')) {
    throw new Error(`sourceCommit must be a 40-char lowercase SHA, got ${String(sourceCommit)}`)
  }
  return `${SYMBOLS_STORAGE_ROOT}/${platform}/${releaseId}/${sourceCommit}`
}

export function assertSymbolsArchiveFilename(platform, filename) {
  if (!SYMBOLS_PLATFORMS.includes(platform)) {
    throw new Error(`unsupported platform ${String(platform)}`)
  }
  if (!ARCHIVE_PATTERN[platform].test(filename ?? '')) {
    throw new Error(
      `unexpected ${platform} symbols archive filename ${JSON.stringify(filename)} (expected ${ARCHIVE_PATTERN[platform]})`
    )
  }
  return filename
}

export function buildSymbolsManifest({
  platform,
  version,
  archive,
  archiveSha256,
  archiveSizeBytes,
  entries,
  releaseId = null,
  sourceCommit = null
}) {
  if (!SYMBOLS_PLATFORMS.includes(platform)) {
    throw new Error(`unsupported platform ${String(platform)}`)
  }
  assertSymbolsArchiveFilename(platform, archive)
  if (!/^[a-f0-9]{64}$/.test(archiveSha256 ?? '')) {
    throw new Error(`invalid archiveSha256: ${String(archiveSha256)}`)
  }
  if (!Number.isInteger(archiveSizeBytes) || archiveSizeBytes <= 0) {
    throw new Error(`invalid archiveSizeBytes: ${String(archiveSizeBytes)}`)
  }
  if (!Array.isArray(entries) || entries.length === 0) {
    throw new Error('symbols manifest requires at least one binary entry')
  }
  const normalized = entries.map((entry) => {
    if (!entry?.binary || !entry?.symbolFile || !entry?.idKind || !entry?.id) {
      throw new Error(`incomplete symbols manifest entry: ${JSON.stringify(entry)}`)
    }
    if (!/^[a-f0-9]{64}$/.test(entry.sha256 ?? '')) {
      throw new Error(`invalid entry sha256 for ${entry.binary}`)
    }
    if (!Number.isInteger(entry.sizeBytes) || entry.sizeBytes <= 0) {
      throw new Error(`invalid entry sizeBytes for ${entry.binary}`)
    }
    return {
      binary: entry.binary,
      symbolFile: entry.symbolFile,
      idKind: entry.idKind,
      id: entry.id,
      sizeBytes: entry.sizeBytes,
      sha256: entry.sha256
    }
  })
  return {
    schemaVersion: SYMBOLS_MANIFEST_SCHEMA_VERSION,
    platform,
    version,
    ...(releaseId ? { releaseId } : {}),
    ...(sourceCommit ? { sourceCommit } : {}),
    archive,
    archiveSha256,
    archiveSizeBytes,
    entries: normalized
  }
}

/**
 * Pure pre-publish verification: compares IDs read from the final packaged or
 * signed binaries against the stored `symbols-manifest.json`.
 */
export function verifyBinariesMatchSymbolsManifest({
  manifest,
  binaryIds,
  expectedPlatform,
  expectedReleaseId = null,
  expectedSourceCommit = null,
  requiredBinaries = null
}) {
  const problems = []
  if (!manifest || manifest.schemaVersion !== SYMBOLS_MANIFEST_SCHEMA_VERSION) {
    problems.push(
      `unsupported symbols manifest schemaVersion ${JSON.stringify(manifest?.schemaVersion)}`
    )
    return { ok: false, problems }
  }
  if (manifest.platform !== expectedPlatform) {
    problems.push(
      `symbols manifest platform is ${JSON.stringify(manifest.platform)}, expected ${JSON.stringify(expectedPlatform)}`
    )
  }
  if (expectedReleaseId && manifest.releaseId !== expectedReleaseId) {
    problems.push(
      `symbols manifest releaseId is ${JSON.stringify(manifest.releaseId)}, expected ${JSON.stringify(expectedReleaseId)}`
    )
  }
  if (expectedSourceCommit && manifest.sourceCommit !== expectedSourceCommit) {
    problems.push(
      `symbols manifest sourceCommit is ${JSON.stringify(manifest.sourceCommit)}, expected ${JSON.stringify(expectedSourceCommit)}`
    )
  }
  const byBinary = new Map((manifest.entries ?? []).map((entry) => [entry.binary, entry]))
  const required = requiredBinaries ?? EXPECTED_SYMBOL_BINARIES[expectedPlatform] ?? []
  for (const name of required) {
    const manifestEntry = byBinary.get(name)
    const actualId = binaryIds?.[name] ?? null
    if (!manifestEntry) {
      problems.push(`symbols manifest is missing ${name}`)
      continue
    }
    if (!actualId) {
      problems.push(`packaged binary ${name} has no readable build/symbol ID`)
      continue
    }
    if (manifestEntry.id.toLowerCase() !== actualId.toLowerCase()) {
      problems.push(
        `${name} ID mismatch: packaged binary has ${actualId}, symbols manifest has ${manifestEntry.id}`
      )
    }
  }
  return { ok: problems.length === 0, problems }
}

// ---------------------------------------------------------------------------
// Storage planning, upload, and remote verification
// ---------------------------------------------------------------------------

export async function planPrivateSymbolsUpload({
  platform,
  filePath,
  manifestPath = null,
  releaseId,
  sourceCommit
}) {
  const prefix = privateSymbolsPrefix({ platform, releaseId, sourceCommit })
  if (!filePath || !existsSync(filePath)) {
    throw new Error(`symbols archive not found: ${filePath}`)
  }
  const filename = assertSymbolsArchiveFilename(platform, basename(filePath))
  const sizeBytes = statSync(filePath).size
  if (sizeBytes <= 0) {
    throw new Error(`symbols archive is empty: ${filePath}`)
  }
  const sha256 = await sha256FileStream(filePath)

  const resolvedManifestPath = manifestPath ?? join(dirname(filePath), SYMBOLS_MANIFEST_FILENAME)
  if (!existsSync(resolvedManifestPath)) {
    throw new Error(`symbols manifest not found: ${resolvedManifestPath}`)
  }
  const rawManifest = JSON.parse(readFileSync(resolvedManifestPath, 'utf8'))
  if (rawManifest.platform !== platform) {
    throw new Error(
      `symbols manifest platform ${rawManifest.platform} does not match --platform ${platform}`
    )
  }
  if (rawManifest.archive !== filename) {
    throw new Error(`symbols manifest archive ${rawManifest.archive} does not match ${filename}`)
  }
  if (rawManifest.archiveSha256 !== sha256 || rawManifest.archiveSizeBytes !== sizeBytes) {
    throw new Error(`symbols archive ${filename} does not match symbols-manifest.json digest/size`)
  }
  const stampedManifest = buildSymbolsManifest({
    ...rawManifest,
    releaseId,
    sourceCommit
  })
  const manifestBody = Buffer.from(`${JSON.stringify(stampedManifest, null, 2)}\n`, 'utf8')
  const sidecarBody = Buffer.from(`${sha256}  ${filename}\n`, 'utf8')

  const archiveKey = assertPrivateSymbolsObjectKey(`${prefix}/${filename}`, {
    platform,
    releaseId,
    sourceCommit
  })
  const sidecarKey = assertPrivateSymbolsObjectKey(`${prefix}/${filename}.sha256`, {
    platform,
    releaseId,
    sourceCommit
  })
  const manifestKey = assertPrivateSymbolsObjectKey(`${prefix}/${SYMBOLS_MANIFEST_FILENAME}`, {
    platform,
    releaseId,
    sourceCommit
  })
  return {
    platform,
    releaseId,
    sourceCommit,
    prefix,
    filename,
    manifest: stampedManifest,
    artifacts: [
      {
        label: 'symbols-archive',
        objectKey: archiveKey,
        path: filePath,
        sha256,
        sizeBytes,
        contentType: CONTENT_TYPES[platform],
        immutable: true
      },
      {
        label: 'symbols-sha256',
        objectKey: sidecarKey,
        body: sidecarBody,
        sha256: sha256Buffer(sidecarBody),
        sizeBytes: sidecarBody.length,
        contentType: SHA256_TYPE,
        immutable: true
      },
      {
        label: 'symbols-manifest',
        objectKey: manifestKey,
        body: manifestBody,
        sha256: sha256Buffer(manifestBody),
        sizeBytes: manifestBody.length,
        contentType: JSON_TYPE,
        immutable: true
      }
    ]
  }
}

export function formatPrivateSymbolsPlan(plan, originsInfo) {
  const lines = [
    `Private ${plan.platform} debug symbols for ${plan.releaseId} (commit ${plan.sourceCommit}, never public)`
  ]
  const origins = originsInfo.origins ?? []
  if (originsInfo.error) lines.push(`origins: none configured here (${originsInfo.error})`)
  for (const [index, origin] of origins.entries()) {
    lines.push(
      `origin ${index + 1}/${origins.length}: ${origin.name}${origin.primary ? ' (primary, last)' : ' (mirror)'} s3://${origin.bucket} at ${origin.endpointHost}`
    )
  }
  for (const entry of plan.manifest.entries) {
    lines.push(`  binary ${entry.binary}: ${entry.idKind}=${entry.id} (${entry.symbolFile})`)
  }
  for (const artifact of plan.artifacts) {
    lines.push(
      `PUT once (immutable, private) ${artifact.objectKey}  ${artifact.sizeBytes} bytes  sha256 ${artifact.sha256}  ${artifact.contentType}`
    )
  }
  return lines
}

export async function publishPrivateSymbols({
  plan,
  targets,
  transportFor = () => null,
  verifyAfterPut = true,
  onPublished = () => {},
  publishPhases = publishReleaseUploadPhases
}) {
  for (const artifact of plan.artifacts) {
    assertPrivateSymbolsObjectKey(artifact.objectKey, plan)
  }
  if (!targets.length) throw new Error('no release origin to archive symbols to')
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

export async function verifyPrivateSymbols({
  plan,
  targets,
  transportFor = () => null,
  inspect = inspectReleaseUploadArtifact
}) {
  for (const artifact of plan.artifacts) {
    assertPrivateSymbolsObjectKey(artifact.objectKey, plan)
  }
  if (!targets.length) throw new Error('no release origin to verify symbols on')
  const findings = []
  for (const target of targets) {
    for (const artifact of plan.artifacts) {
      const inspection = await inspect({
        artifact,
        config: target.config,
        transport: transportFor(target)
      })
      findings.push({
        target: target.name,
        objectKey: artifact.objectKey,
        state: inspection.state
      })
    }
  }
  const bad = findings.filter((entry) => entry.state !== 'identical')
  if (bad.length > 0) {
    throw new Error(
      `private symbols verification failed:\n- ${bad.map((e) => `${e.target} ${e.objectKey}: ${e.state}`).join('\n- ')}`
    )
  }
  return findings
}
