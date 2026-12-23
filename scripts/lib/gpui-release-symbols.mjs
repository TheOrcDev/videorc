// Plan 280: permanent private archival and pre-publish verification of split
// GPUI release debug symbols (`.dSYM`, `.debug`, `.pdb` archives), strictly
// outside every public download, update-feed, and changelog prefix.
//
// Keys written (and nothing else, enforced by `assertPrivateSymbolsObjectKey`):
//
//   macOS / Windows:
//     symbols/<platform>/<releaseId>/<sourceCommit>/<archive>               immutable
//     symbols/<platform>/<releaseId>/<sourceCommit>/<archive>.sha256        immutable
//     symbols/<platform>/<releaseId>/<sourceCommit>/symbols-manifest.json   immutable
//   Linux (stored by `release-linux-alpha.yml` candidate upload):
//     candidates/linux-alpha/<releaseId>/<sourceCommit>/gpui/symbols/<archive>
//     candidates/linux-alpha/<releaseId>/<sourceCommit>/gpui/symbols/symbols-manifest.json
//
// Never writes under `releases/`, `updates/`, `changelog/`, or any `latest*.yml`
// or `release.json` key. `videorc-web` only presigns `releases/...` and
// `updates/...`, so symbols stay permanently private and immutable.

import { execFileSync, spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  chmodSync,
  copyFileSync,
  createReadStream,
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { createInterface } from 'node:readline'

import { linuxCandidatePrefix } from './linux-release-candidate.mjs'
import { RELEASE_BUNDLED_OAUTH_ENV } from './release-bundled-oauth.mjs'
import { inspectReleaseUploadArtifact, publishReleaseUploadPhases } from './release-upload-s3.mjs'
import { readRemoteTextObject } from './windows-release-publication.mjs'

const RELEASE_ID_PATTERN = Object.freeze({
  macos: /^(\d+\.\d+\.\d+)-beta\.([1-9]\d*)$/,
  windows: /^(\d+\.\d+\.\d+)-beta\.([1-9]\d*)$/,
  linux: /^(\d+\.\d+\.\d+)-(?:alpha|beta)\.([1-9]\d*)$/
})
const RELEASE_ID_HINT = Object.freeze({
  macos: 'X.Y.Z-beta.N',
  windows: 'X.Y.Z-beta.N',
  linux: 'X.Y.Z-alpha.N or X.Y.Z-beta.N'
})

function parseSymbolReleaseId(platform, releaseId) {
  if (!SYMBOLS_PLATFORMS.includes(platform)) {
    throw new Error(`unsupported platform ${String(platform)}`)
  }
  const match = RELEASE_ID_PATTERN[platform].exec(String(releaseId ?? ''))
  if (!match) {
    throw new Error(
      `${releaseId} is not a GPUI ${platform} release id (${RELEASE_ID_HINT[platform]})`
    )
  }
  return { version: match[1], number: Number(match[2]) }
}

export const SYMBOLS_STORAGE_ROOT = 'symbols'
export const SYMBOLS_MANIFEST_FILENAME = 'symbols-manifest.json'
export const SYMBOLS_MANIFEST_SCHEMA_VERSION = 1
export const SYMBOLS_PLATFORMS = Object.freeze(['macos', 'windows', 'linux'])

/**
 * First numeric version whose release publishers refuse to publish without
 * matching private symbols stored and verified. Releases `0.39.11` and older
 * predate symbol splitting and are exempted by version (never a skip flag).
 */
export const SYMBOLS_REQUIRED_FROM_VERSION = '0.39.12'

export const EXPECTED_SYMBOL_BINARIES = Object.freeze({
  macos: Object.freeze(['Videorc', 'videorc-backend', 'videorc-mcp']),
  linux: Object.freeze(['Videorc', 'videorc-backend', 'videorc-mcp']),
  windows: Object.freeze(['Videorc.exe', 'videorc-backend.exe', 'videorc-mcp.exe'])
})

/**
 * Plain ASCII crate-name substrings present in both demangled and mangled
 * (legacy `_ZN...` and v0 `_RN...`) Rust text symbols for each Videorc binary.
 * Used to confirm our own crates carry DWARF line info (not merely `std`).
 */
export const OWN_CRATE_SYMBOL_NEEDLES = Object.freeze({
  Videorc: Object.freeze(['videorc_app_core', 'videorc_app', 'Videorc']),
  'videorc-backend': Object.freeze(['videorc_backend']),
  'videorc-mcp': Object.freeze(['videorc_mcp'])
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

function parseVersionTriple(version) {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/.exec(String(version ?? '').trim())
  if (!match) return null
  return [Number(match[1]), Number(match[2]), Number(match[3])]
}

/**
 * Returns `true` when `version` is `>= SYMBOLS_REQUIRED_FROM_VERSION` (0.39.12).
 * Builds at `0.39.11` and older predate split symbols and are exempted cleanly
 * by version rather than a skip flag.
 */
export function releaseRequiresStoredSymbols(version) {
  const actual = parseVersionTriple(version)
  const floor = parseVersionTriple(SYMBOLS_REQUIRED_FROM_VERSION)
  if (!actual) {
    throw new Error(`cannot check symbol policy for invalid version ${JSON.stringify(version)}`)
  }
  for (let i = 0; i < 3; i += 1) {
    if (actual[i] !== floor[i]) return actual[i] > floor[i]
  }
  return true
}

/** Resolves the 40-char lowercase Git SHA of `repoRoot` when available. */
export function resolveBuildSourceCommit({ explicit = null, env = process.env, repoRoot = null }) {
  const candidates = [explicit, env.VIDEORC_RELEASE_SOURCE_COMMIT, env.GITHUB_SHA]
  for (const candidate of candidates) {
    if (typeof candidate === 'string' && SOURCE_COMMIT.test(candidate.trim())) {
      return candidate.trim()
    }
  }
  if (repoRoot) {
    try {
      const sha = execFileSync('git', ['rev-parse', 'HEAD'], {
        cwd: repoRoot,
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'ignore']
      }).trim()
      if (SOURCE_COMMIT.test(sha)) return sha
    } catch {
      // Not a git checkout.
    }
  }
  return null
}

// ---------------------------------------------------------------------------
// Binary / symbol identifier parsers (pure)
// ---------------------------------------------------------------------------

/** Extracts the lowercase hex GNU Build ID from `readelf -n` output. */
export function parseElfGnuBuildIdFromReadelf(output) {
  const match = /Build ID:\s*([0-9a-fA-F]{16,})/.exec(String(output ?? ''))
  return match ? match[1].toLowerCase() : null
}

/**
 * Extracts the `.debug_line` section size in bytes from `readelf -S -W` output
 * (`0` when absent or empty). Used to fail closed when an ELF `.debug` file
 * lacks DWARF line tables.
 */
export function parseElfDebugLineSizeFromReadelf(output) {
  for (const line of String(output ?? '').split(/\r?\n/)) {
    const match = /\.debug_line\s+PROGBITS\s+[0-9a-fA-F]+\s+[0-9a-fA-F]+\s+([0-9a-fA-F]+)\b/.exec(
      line
    )
    if (match) {
      const size = Number.parseInt(match[1], 16)
      return Number.isSafeInteger(size) && size > 0 ? size : 0
    }
  }
  return 0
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
 * Extracts the `(__DWARF, __debug_line)` section size in bytes from macOS
 * `otool -l <dSYM DWARF binary>` output (`0` when absent or empty). Fails
 * closed when `dsymutil` wrote a UUID-only stub dSYM because `.o` files were
 * missing or unreadable.
 */
export function parseMachoDebugLineSizeFromOtool(output) {
  let inDebugLineSection = false
  let hasDwarfSeg = false
  for (const rawLine of String(output ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (line === 'Section') {
      inDebugLineSection = false
      hasDwarfSeg = false
      continue
    }
    if (line.startsWith('sectname ')) {
      inDebugLineSection = line.slice('sectname '.length).trim() === '__debug_line'
      continue
    }
    if (inDebugLineSection && line.startsWith('segname ')) {
      hasDwarfSeg = line.slice('segname '.length).trim() === '__DWARF'
      continue
    }
    if (inDebugLineSection && hasDwarfSeg && line.startsWith('size ')) {
      const rawSize = line.slice('size '.length).trim()
      const size = rawSize.startsWith('0x')
        ? Number.parseInt(rawSize.slice(2), 16)
        : Number.parseInt(rawSize, 10)
      return Number.isSafeInteger(size) && size > 0 ? size : 0
    }
  }
  return 0
}

const OWN_RS_PATH_WITH_LINE = /(?:^|[\\/])((?:apps|crates)[\\/][^:'"()\s]+\.rs):([1-9]\d*)\b/
const ATOS_FULL_PATH_WITH_LINE =
  /\(([^()]*?(?:^|[\\/])((?:apps|crates)[\\/][^()':"\s]+\.rs):([1-9]\d*))\)/

function isExcludedToolchainPath(text) {
  const normalized = String(text ?? '').replaceAll('\\', '/')
  return (
    normalized.includes('/.cargo/') ||
    normalized.includes('/.rustup/') ||
    normalized.includes('/rustc/') ||
    normalized.includes('/library/')
  )
}

/**
 * Parses one line of `nm` output and returns `{ addr, symbol }` when it is a
 * text symbol (`T` or `t`) belonging to one of our crates (`needles`).
 */
export function parseOwnTextSymbolFromNmLine(line, needles) {
  const match = /^([0-9a-fA-F]{8,16})\s+[Tt]\s+(\S.*)$/.exec(String(line ?? '').trim())
  if (!match) return null
  const symbol = match[2]
  if (!needles.some((needle) => symbol.includes(needle))) return null
  return { addr: `0x${match[1].toLowerCase()}`, symbol }
}

/**
 * Deterministically picks up to `limit` evenly spaced items across `items` so
 * sampling covers the entire symbol table instead of clustering at the start
 * where `nm` lists monomorphized `std` wrappers first.
 */
export function selectEvenlySpaced(items, limit) {
  if (!Array.isArray(items) || items.length === 0 || limit <= 0) return []
  if (items.length <= limit) return items.slice()
  const picked = []
  const step = (items.length - 1) / (limit - 1)
  for (let i = 0; i < limit; i += 1) {
    picked.push(items[Math.round(i * step)])
  }
  return picked
}

/**
 * Streams `nm` over a `.debug` or `.dSYM` DWARF binary (avoiding multi-tens-of-MB
 * stdout buffering) and returns at most `limit` unique text-symbol addresses
 * belonging to our own crates, evenly spread across the full symbol table so
 * monomorphized `std` wrappers at the front cannot crowd out our own source
 * files.
 */
export async function findOwnTextSymbolAddressesFromNm({
  nmCommand = 'nm',
  filePath,
  binaryName,
  limit = 128
}) {
  const needles = OWN_CRATE_SYMBOL_NEEDLES[binaryName]
  if (!needles) {
    throw new Error(`no own-crate symbol needles defined for ${binaryName}`)
  }
  return new Promise((resolve, reject) => {
    const child = spawn(nmCommand, [filePath], { stdio: ['ignore', 'pipe', 'pipe'] })
    const allAddresses = []
    const seen = new Set()
    let stderr = ''

    child.stderr.on('data', (chunk) => {
      if (stderr.length < 4096) stderr += chunk.toString('utf8')
    })
    child.on('error', (error) => reject(error))

    const rl = createInterface({ input: child.stdout, crlfDelay: Infinity })
    rl.on('line', (line) => {
      const hit = parseOwnTextSymbolFromNmLine(line, needles)
      if (!hit || seen.has(hit.addr)) return
      seen.add(hit.addr)
      allAddresses.push(hit.addr)
    })
    child.on('close', (code) => {
      if (code !== 0 && allAddresses.length === 0) {
        reject(new Error(`${nmCommand} failed (${code}): ${stderr.trim()}`))
        return
      }
      resolve(selectEvenlySpaced(allAddresses, limit))
    })
  })
}

/**
 * Verifies that `addr2line` output contains at least one Videorc source file
 * (`apps/...` or `crates/...`) with a positive line number (never `:?`, `:0`,
 * `/library/...`, `/.cargo/...`, or `/rustc/...` paths). Returns `file:line`
 * or `null`.
 */
export function parseOwnSourceLocationFromAddr2line(output) {
  for (const rawLine of String(output ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (!line || isExcludedToolchainPath(line)) continue
    const match = OWN_RS_PATH_WITH_LINE.exec(line)
    if (match) return `${match[1]}:${match[2]}`
  }
  return null
}

/**
 * Verifies that macOS `atos -fullPath -o <dSYM DWARF binary> <addrs...>` output
 * contains at least one Videorc source file (`apps/...` or `crates/...`) with
 * a positive line number (never `:0`, `/library/...`, `/.cargo/...`, or
 * `/rustc/...`). Returns `file:line` or `null`.
 */
export function parseOwnSourceLocationFromAtos(output) {
  for (const rawLine of String(output ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (!line) continue
    const match = ATOS_FULL_PATH_WITH_LINE.exec(line)
    if (!match) continue
    const fullPath = match[1]
    if (isExcludedToolchainPath(fullPath)) continue
    return `${match[2]}:${match[3]}`
  }
  return null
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
// Secret-leak guard for short-lived Actions handoff artifacts
// ---------------------------------------------------------------------------

/**
 * Verifies that none of the `VIDEORC_BUNDLED_*` OAuth secret values present
 * in `env` appear in any of `files`. When `requireAllOauthEnv` is true (release
 * jobs), missing any of the 7 required OAuth env vars is itself a failure so
 * the scan can never silently pass with `checkedEnvCount === 0`.
 */
export async function scanFilesForBundledSecrets({
  files,
  env = process.env,
  requireAllOauthEnv = false
}) {
  const needles = []
  const missingEnv = []
  for (const name of RELEASE_BUNDLED_OAUTH_ENV) {
    const value = env[name]?.trim()
    if (value && value.length >= 4) {
      needles.push({ name, bytes: Buffer.from(value, 'utf8') })
    } else if (requireAllOauthEnv) {
      missingEnv.push(name)
    }
  }
  const findings = []
  if (missingEnv.length > 0) {
    for (const name of missingEnv) {
      findings.push(
        `required OAuth env ${name} is missing or empty; cannot run release secret scan`
      )
    }
    return { ok: false, checkedEnvCount: needles.length, findings }
  }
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
  parseSymbolReleaseId(platform, releaseId)
  if (!SOURCE_COMMIT.test(sourceCommit ?? '')) {
    throw new Error(`sourceCommit must be a 40-char lowercase SHA, got ${String(sourceCommit)}`)
  }
  return `${SYMBOLS_STORAGE_ROOT}/${platform}/${releaseId}/${sourceCommit}`
}

/**
 * The private storage prefix where stored symbols live for `platform`:
 * - Linux GPUI releases store symbols automatically under the private candidate
 *   prefix `candidates/linux-alpha/<releaseId>/<sourceCommit>/gpui/symbols`.
 * - macOS and Windows store symbols under `symbols/<platform>/<releaseId>/<sourceCommit>`.
 */
export function storedSymbolsPrefix({ platform, releaseId, sourceCommit }) {
  if (platform === 'linux') {
    return `${linuxCandidatePrefix({ app: 'gpui', releaseId, sourceCommit })}/symbols`
  }
  return privateSymbolsPrefix({ platform, releaseId, sourceCommit })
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
  sourceCommit = null,
  artifactSha256 = null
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
  if (sourceCommit !== null && !SOURCE_COMMIT.test(sourceCommit)) {
    throw new Error(`invalid sourceCommit: ${String(sourceCommit)}`)
  }
  if (artifactSha256 !== null && !/^[a-f0-9]{64}$/.test(artifactSha256)) {
    throw new Error(`invalid artifactSha256: ${String(artifactSha256)}`)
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
    ...(artifactSha256 ? { artifactSha256 } : {}),
    archive,
    archiveSha256,
    archiveSizeBytes,
    entries: normalized
  }
}

/**
 * Pure pre-publish verification: compares either IDs read from the final
 * packaged/signed binaries (`binaryIds`), or a build-time verified packaged
 * artifact digest (`expectedArtifactSha256`, used for Linux AppImages when
 * publishing from the release Mac), against the stored `symbols-manifest.json`.
 */
export function verifyBinariesMatchSymbolsManifest({
  manifest,
  binaryIds = null,
  expectedPlatform,
  expectedVersion = null,
  expectedReleaseId = null,
  expectedSourceCommit = null,
  expectedArtifactSha256 = null,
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
  if (expectedVersion && manifest.version !== expectedVersion) {
    problems.push(
      `symbols manifest version is ${JSON.stringify(manifest.version)}, expected ${JSON.stringify(expectedVersion)}`
    )
  }
  if (expectedReleaseId && manifest.releaseId && manifest.releaseId !== expectedReleaseId) {
    problems.push(
      `symbols manifest releaseId is ${JSON.stringify(manifest.releaseId)}, expected ${JSON.stringify(expectedReleaseId)}`
    )
  }
  if (expectedSourceCommit && manifest.sourceCommit !== expectedSourceCommit) {
    problems.push(
      `symbols manifest sourceCommit is ${JSON.stringify(manifest.sourceCommit)}, expected ${JSON.stringify(expectedSourceCommit)}`
    )
  }
  if (expectedArtifactSha256) {
    if (!manifest.artifactSha256) {
      problems.push(
        'symbols manifest is missing artifactSha256 (must be bound to the finished AppImage at pack time)'
      )
    } else if (manifest.artifactSha256.toLowerCase() !== expectedArtifactSha256.toLowerCase()) {
      problems.push(
        `artifact SHA-256 mismatch: candidate has ${expectedArtifactSha256}, symbols manifest has ${manifest.artifactSha256}`
      )
    }
  }
  const byBinary = new Map((manifest.entries ?? []).map((entry) => [entry.binary, entry]))
  const required = requiredBinaries ?? EXPECTED_SYMBOL_BINARIES[expectedPlatform] ?? []
  for (const name of required) {
    const manifestEntry = byBinary.get(name)
    if (!manifestEntry || !manifestEntry.id) {
      problems.push(`symbols manifest is missing ${name}`)
      continue
    }
    if (binaryIds !== null) {
      const actualId = binaryIds?.[name] ?? null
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
  }
  if (binaryIds === null && !expectedArtifactSha256) {
    problems.push('neither binaryIds nor expectedArtifactSha256 was provided for verification')
  }
  return { ok: problems.length === 0, problems }
}

// ---------------------------------------------------------------------------
// Packaged binary ID inspection (supports dirs, .app, .zip, .AppImage, .exe)
// ---------------------------------------------------------------------------

function readBinaryIdsFromDir(platform, dir) {
  const ids = {}
  const binaries = EXPECTED_SYMBOL_BINARIES[platform]
  if (!binaries) throw new Error(`unsupported platform ${platform}`)
  for (const name of binaries) {
    const file = platform === 'macos' ? join(dir, 'Contents', 'MacOS', name) : join(dir, name)
    if (!existsSync(file)) {
      ids[name] = null
      continue
    }
    if (platform === 'linux') {
      const out = execFileSync('readelf', ['-n', file], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe']
      })
      ids[name] = parseElfGnuBuildIdFromReadelf(out)
    } else if (platform === 'macos') {
      const out = execFileSync('/usr/bin/dwarfdump', ['--uuid', file], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe']
      })
      ids[name] = parseMachoUuidFromDwarfdump(out)
    } else {
      ids[name] = parsePeCodeviewId(readFileSync(file))
    }
  }
  return ids
}

/**
 * Reads the build/symbol IDs out of a local packaged artifact:
 * - macOS: `.app` bundle or update `.zip` (extracted with `/usr/bin/ditto -x -k`)
 * - Linux: AppDir folder or `.AppImage` (extracted on Linux with `--appimage-extract` + `readelf`)
 * - Windows: unpacked folder (`win-unpacked`, parsed directly with pure-JS PE CodeView reader)
 */
export function readPackagedBinaryIds(platform, artifactPath) {
  if (!existsSync(artifactPath)) {
    throw new Error(`packaged artifact not found: ${artifactPath}`)
  }
  if (statSync(artifactPath).isDirectory()) {
    return readBinaryIdsFromDir(platform, artifactPath)
  }
  const scratch = mkdtempSync(join(tmpdir(), `videorc-sym-check-${platform}-`))
  try {
    if (platform === 'macos' && artifactPath.endsWith('.zip')) {
      execFileSync('/usr/bin/ditto', ['-x', '-k', artifactPath, scratch], { stdio: 'pipe' })
      return readBinaryIdsFromDir('macos', join(scratch, 'Videorc.app'))
    }
    if (platform === 'linux' && artifactPath.endsWith('.AppImage')) {
      // Downloaded candidate AppImages are written 0644; copy into scratch and
      // mark executable before extracting without mutating the caller's file.
      const execCopy = join(scratch, basename(artifactPath))
      copyFileSync(artifactPath, execCopy)
      chmodSync(execCopy, 0o755)
      execFileSync(execCopy, ['--appimage-extract'], { cwd: scratch, stdio: 'pipe' })
      return readBinaryIdsFromDir('linux', join(scratch, 'squashfs-root'))
    }
    if (platform === 'windows' && artifactPath.endsWith('.exe')) {
      throw new Error(
        `cannot unpack Windows NSIS installer ${basename(artifactPath)} directly; pass win-unpacked (--app) or the signed candidate's release.json (--release-manifest)`
      )
    }
    throw new Error(`unsupported ${platform} artifact for symbol verification: ${artifactPath}`)
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}

// ---------------------------------------------------------------------------
// Storage planning, upload, and enforced pre-publish verification
// ---------------------------------------------------------------------------

export async function planPrivateSymbolsUpload({
  platform,
  filePath,
  manifestPath = null,
  releaseId,
  sourceCommit
}) {
  const prefix = privateSymbolsPrefix({ platform, releaseId, sourceCommit })
  const { version: releaseVersion } = parseSymbolReleaseId(platform, releaseId)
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
  if (rawManifest.version !== releaseVersion) {
    throw new Error(
      `symbols manifest version ${JSON.stringify(rawManifest.version)} does not match --release-id ${releaseId} (version ${releaseVersion})`
    )
  }
  if (!rawManifest.sourceCommit || !SOURCE_COMMIT.test(rawManifest.sourceCommit)) {
    throw new Error(
      `symbols manifest is missing a valid build-time sourceCommit (rebuild with a git checkout or --source-commit)`
    )
  }
  if (rawManifest.sourceCommit !== sourceCommit) {
    throw new Error(
      `symbols manifest sourceCommit ${rawManifest.sourceCommit} does not match --source-commit ${sourceCommit}`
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

/**
 * Whether the stored archive is the one its manifest names. `inspect` downloads
 * and hashes the whole object. The Linux archive is stored by
 * `upload-linux-alpha-release.mjs`, which writes neither the
 * `x-amz-meta-videorc-sha256` header nor a storage checksum, so `inspect` calls
 * the right bytes "different". For Linux alone, headers that are absent are
 * judged by the downloaded bytes; a header that is present and wrong still
 * refuses.
 */
function storedSymbolsArchiveMatches({ platform, inspection, manifest }) {
  if (inspection.state === 'identical') return true
  return (
    platform === 'linux' &&
    inspection.state === 'different' &&
    inspection.metadataSha256 === null &&
    inspection.checksumSha256 === null &&
    inspection.contentType === CONTENT_TYPES.linux &&
    inspection.sha256 === manifest.archiveSha256 &&
    inspection.sizeBytes === manifest.archiveSizeBytes
  )
}

/**
 * Enforced pre-publish symbol gate called directly by the macOS, Windows, and
 * Linux GPUI publishers before their first write (on both `--upload` and
 * `--fake-target`). Exempts `0.39.11` and older by version
 * (`SYMBOLS_REQUIRED_FROM_VERSION`), never by a skip flag.
 *
 * Host compatibility when publishing all three platforms from the release Mac:
 * - macOS: reads Mach-O `LC_UUID` out of the signed update `.zip` via `ditto` + `dwarfdump`.
 * - Windows: compares signed PE CodeView IDs recorded in `release.json` (`binaryIds`)
 *   by `gpui-sign` against the stored `symbols-manifest.json` (no NSIS unpacking).
 * - Linux: compares the candidate AppImage's SHA-256 (`artifactSha256`) against
 *   the build-time verified `symbols-manifest.json` stored beside the candidate
 *   (no AppImage execution or `readelf` on macOS).
 */
export async function assertStoredSymbolsForPublish({
  platform,
  version,
  releaseId,
  releaseIdDefaulted = false,
  sourceCommit,
  artifactPath = null,
  artifactSha256 = null,
  binaryIds = null,
  targets,
  transportFor = () => null,
  readText = readRemoteTextObject,
  inspect = inspectReleaseUploadArtifact,
  readIds = readPackagedBinaryIds
}) {
  if (!releaseRequiresStoredSymbols(version)) {
    return { required: false, reason: `version ${version} < ${SYMBOLS_REQUIRED_FROM_VERSION}` }
  }
  if (!releaseId || !sourceCommit) {
    throw new Error(
      `refusing to publish ${platform} ${version} without releaseId and sourceCommit to verify stored private symbols`
    )
  }
  if (!targets.length) {
    throw new Error(
      `refusing to publish ${platform} ${releaseId}: no storage origin to verify stored symbols`
    )
  }
  const prefix = storedSymbolsPrefix({ platform, releaseId, sourceCommit })
  const manifestKey = `${prefix}/${SYMBOLS_MANIFEST_FILENAME}`

  let resolvedIds = binaryIds
  let expectedArtifactSha256 = artifactSha256
  if (platform === 'linux') {
    if (!expectedArtifactSha256 && artifactPath) {
      expectedArtifactSha256 = await sha256FileStream(artifactPath)
    }
    if (!expectedArtifactSha256 && !resolvedIds) {
      throw new Error(
        `refusing to publish linux ${releaseId}: missing candidate AppImage SHA-256 to verify stored symbols`
      )
    }
  } else if (platform === 'windows') {
    if (!resolvedIds) {
      if (artifactPath && existsSync(artifactPath) && statSync(artifactPath).isDirectory()) {
        resolvedIds = readIds('windows', artifactPath)
      } else {
        throw new Error(
          `refusing to publish windows ${releaseId}: release.json is missing signed binaryIds (rebuild with gpui-sign --staged win-unpacked)`
        )
      }
    }
  } else if (!resolvedIds) {
    resolvedIds = readIds(platform, artifactPath)
  }

  const macBetaHint =
    platform === 'macos' && releaseIdDefaulted
      ? ` (defaulted to ${releaseId}; pass --release-id ${version}-beta.N for a later beta)`
      : ''

  let verifiedManifest = null
  for (const target of targets) {
    const transport = transportFor(target)
    const text = await readText({
      config: target.config,
      objectKey: manifestKey,
      transport
    })
    if (text === null) {
      const remedy =
        platform === 'linux'
          ? 'Rebuild the Linux GPUI candidate with release-linux-alpha.yml.'
          : 'Archive symbols first with pnpm release:symbols:upload.'
      throw new Error(
        `refusing to publish ${platform} ${releaseId}: stored symbols manifest missing on ${target.name} (${manifestKey})${macBetaHint}. ${remedy}`
      )
    }
    const manifest = JSON.parse(text)
    const verdict = verifyBinariesMatchSymbolsManifest({
      manifest,
      binaryIds: resolvedIds,
      expectedPlatform: platform,
      expectedVersion: version,
      expectedReleaseId: platform === 'linux' ? null : releaseId,
      expectedSourceCommit: sourceCommit,
      expectedArtifactSha256
    })
    if (!verdict.ok) {
      throw new Error(
        `refusing to publish ${platform} ${releaseId}: stored symbols on ${target.name} do not match final binaries${macBetaHint}:\n- ${verdict.problems.join('\n- ')}`
      )
    }
    // The name comes from storage: one that is not a symbols archive (a path into
    // public release space, an installer) never becomes a key.
    assertSymbolsArchiveFilename(platform, manifest.archive)
    const archiveKey = `${prefix}/${manifest.archive}`
    const inspection = await inspect({
      artifact: {
        label: 'symbols-archive',
        immutable: true,
        contentType: CONTENT_TYPES[platform],
        objectKey: archiveKey,
        sha256: manifest.archiveSha256,
        sizeBytes: manifest.archiveSizeBytes
      },
      config: target.config,
      transport
    })
    if (!storedSymbolsArchiveMatches({ platform, inspection, manifest })) {
      throw new Error(
        `refusing to publish ${platform} ${releaseId}: stored symbols archive check failed on ${target.name} (${archiveKey}): ${inspection.state}`
      )
    }
    verifiedManifest = manifest
  }
  return {
    required: true,
    manifest: verifiedManifest,
    binaryIds: resolvedIds,
    artifactSha256: expectedArtifactSha256,
    prefix
  }
}

/**
 * Non-throwing status check for publisher dry runs so a dry run always reports
 * whether stored private symbols are ready or whether `--upload` would refuse.
 */
export async function inspectStoredSymbolsForDryRun(options) {
  if (!releaseRequiresStoredSymbols(options.version)) {
    return {
      required: false,
      ok: true,
      summary: `symbols: not required for ${options.version} (< ${SYMBOLS_REQUIRED_FROM_VERSION})`
    }
  }
  try {
    const result = await assertStoredSymbolsForPublish(options)
    const detail = result.binaryIds
      ? `${Object.keys(result.binaryIds).length} binaries match`
      : `AppImage sha256 matches`
    return {
      required: true,
      ok: true,
      prefix: result.prefix,
      summary: `symbols: OK (${result.prefix}, ${detail})`
    }
  } catch (error) {
    return {
      required: true,
      ok: false,
      summary: `symbols: NOT READY (${error instanceof Error ? error.message : error})`
    }
  }
}
