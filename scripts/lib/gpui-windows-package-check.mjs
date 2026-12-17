// Gaps B6: `pnpm check:gpui-packaged-app` for the GPUI Windows package. Reads
// a staged `win-unpacked` folder (or an installed `%LOCALAPPDATA%\Programs\
// Videorc`) back and fails unless:
// - the layout is whole: the app, the backend, the MCP bridge, the WER helper,
//   the version file and the bundled FFmpeg (`FFMPEG_REQUIRED_FILES`): a
//   package without FFmpeg cannot record;
// - `resources/version.txt` is the expected version;
// - every PE in it (found by its MZ/PE header, not its extension) passes the
//   W199 import rules (`windows-pe-imports.mjs`);
// - every .exe/.dll is a real PE image (no placeholder slips past the
//   signature check);
// - every PE is signed (unless --allow-unsigned; a signed check needs
//   --publisher): it carries an Authenticode
//   certificate table (a WIN_CERTIFICATE of type PKCS_SIGNED_DATA, read from
//   the file, so any OS can tell), and on Windows Get-AuthenticodeSignature
//   also says Valid, timestamped and by the expected publisher.

import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

import {
  BACKEND,
  BRIDGE,
  EXECUTABLE,
  FFMPEG_DIR,
  FFMPEG_REQUIRED_FILES,
  OWN_BINARIES,
  VERSION_FILE,
  WER_HELPER
} from './gpui-windows-bundle.mjs'
import { gpuiWindowsPeRules, parsePe, runtimeProblems } from './windows-pe-imports.mjs'

/** What every GPUI Windows package must carry, relative to its root. */
export const GPUI_WINDOWS_REQUIRED_FILES = Object.freeze([
  EXECUTABLE,
  BACKEND,
  BRIDGE,
  WER_HELPER,
  VERSION_FILE,
  'resources/icon.ico',
  ...FFMPEG_REQUIRED_FILES.map((file) => `${FFMPEG_DIR}/${file}`)
])

const SECURITY_DIRECTORY = 4
const WIN_CERT_REVISION_2_0 = 0x0200
const WIN_CERT_TYPE_PKCS_SIGNED_DATA = 0x0002

/** Whether a buffer starts like a PE image (MZ, then `PE\0\0` at e_lfanew). */
export function looksLikePe(buffer) {
  if (buffer.length < 64 || buffer[0] !== 0x4d || buffer[1] !== 0x5a) return false
  const peOffset = buffer.readUInt32LE(0x3c)
  return peOffset >= 64 && peOffset + 4 <= buffer.length && buffer.readUInt32LE(peOffset) === 0x4550
}

/**
 * The Authenticode certificate table of a PE image: present when the
 * security data directory points at a WIN_CERTIFICATE (revision 2.0,
 * PKCS_SIGNED_DATA) inside the file. Its offset is a file offset, not an RVA.
 * This proves a signature is embedded, not that it is valid.
 * @returns {{ embedded: boolean, reason?: string }}
 */
export function embeddedSignature(buffer) {
  if (!looksLikePe(buffer)) return { embedded: false, reason: 'not a PE image' }
  const coff = buffer.readUInt32LE(0x3c) + 4
  if (coff + 20 > buffer.length) return { embedded: false, reason: 'truncated header' }
  const optionalSize = buffer.readUInt16LE(coff + 16)
  const optional = coff + 20
  if (optional + 2 > buffer.length) return { embedded: false, reason: 'truncated header' }
  const magic = buffer.readUInt16LE(optional)
  if (magic !== 0x10b && magic !== 0x20b) return { embedded: false, reason: 'unknown header' }
  const pe32Plus = magic === 0x20b
  const countAt = optional + (pe32Plus ? 108 : 92)
  const directoriesAt = optional + (pe32Plus ? 112 : 96)
  const entryEnd = directoriesAt + (SECURITY_DIRECTORY + 1) * 8
  if (countAt + 4 > buffer.length || entryEnd > optional + optionalSize || entryEnd > buffer.length)
    return { embedded: false, reason: 'no certificate table entry' }
  if (buffer.readUInt32LE(countAt) <= SECURITY_DIRECTORY)
    return { embedded: false, reason: 'no certificate table entry' }
  const offset = buffer.readUInt32LE(directoriesAt + SECURITY_DIRECTORY * 8)
  const size = buffer.readUInt32LE(directoriesAt + SECURITY_DIRECTORY * 8 + 4)
  if (offset === 0 || size === 0) return { embedded: false, reason: 'no certificate table' }
  if (size < 8 || offset + size > buffer.length)
    return { embedded: false, reason: 'certificate table outside the file' }
  const length = buffer.readUInt32LE(offset)
  const revision = buffer.readUInt16LE(offset + 4)
  const type = buffer.readUInt16LE(offset + 6)
  if (length < 8 || length > size) return { embedded: false, reason: 'malformed certificate' }
  if (revision !== WIN_CERT_REVISION_2_0 || type !== WIN_CERT_TYPE_PKCS_SIGNED_DATA)
    return { embedded: false, reason: 'not an Authenticode certificate' }
  return { embedded: true }
}

function walk(dir, base = dir) {
  const files = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) files.push(...walk(full, base))
    else if (entry.isFile()) files.push(path.relative(base, full).split(path.sep).join('/'))
  }
  return files.sort()
}

/** Every PE image under `root`, by content (an extension can lie). */
export function findPeFiles(root) {
  return walk(root).filter((relative) => {
    const file = path.join(root, ...relative.split('/'))
    const handle = fs.openSync(file, 'r')
    try {
      const head = Buffer.alloc(Math.min(4096, fs.fstatSync(handle).size))
      fs.readSync(handle, head, 0, head.length, 0)
      return looksLikePe(head)
    } finally {
      fs.closeSync(handle)
    }
  })
}

/**
 * Windows only: Get-AuthenticodeSignature on every file, in one PowerShell.
 * @returns {Map<string, { status: string, publisher: string | null }>} by relative path
 */
export function authenticodeStatuses(root, relatives, run = spawnSync) {
  const statuses = new Map()
  if (relatives.length === 0) return statuses
  const script = [
    '$ErrorActionPreference = "Stop"',
    '[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)',
    '$paths = $env:VIDEORC_PACKAGE_CHECK_PATHS | ConvertFrom-Json',
    '@($paths | ForEach-Object {',
    '  $s = Get-AuthenticodeSignature -LiteralPath $_',
    '  $p = if ($s.SignerCertificate) { $s.SignerCertificate.GetNameInfo([System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false) } else { $null }',
    '  [PSCustomObject]@{ path = $_; status = [string]$s.Status; publisher = $p; timestamped = [bool]$s.TimeStamperCertificate }',
    '}) | ConvertTo-Json -Compress -Depth 3'
  ].join('\n')
  const absolute = relatives.map((relative) => path.join(root, ...relative.split('/')))
  const result = run('pwsh', ['-NoProfile', '-NonInteractive', '-Command', script], {
    env: { ...process.env, VIDEORC_PACKAGE_CHECK_PATHS: JSON.stringify(absolute) },
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
    windowsHide: true
  })
  if (result.error || result.status !== 0) {
    throw new Error(
      `Get-AuthenticodeSignature failed: ${result.error?.message ?? `${result.stderr ?? ''}`.trim()}`
    )
  }
  const answers = [JSON.parse(result.stdout)].flat()
  answers.forEach((answer, index) => {
    statuses.set(relatives[index], {
      status: answer.status,
      publisher: answer.publisher ?? null,
      timestamped: answer.timestamped === true
    })
  })
  return statuses
}

/**
 * Checks a GPUI Windows package folder.
 * @param {string} root the staged `win-unpacked` or installed folder
 * @param {{ version: string, allowUnsigned?: boolean, publisher?: string,
 *   authenticode?: (root: string, relatives: string[]) => Map<string, { status: string, publisher: string | null, timestamped?: boolean }> }} options
 *   `authenticode`: the OS check (Windows); left out elsewhere, so only the
 *   embedded certificate table is read.
 */
export function checkGpuiWindowsPackage(
  root,
  { version, allowUnsigned = false, publisher, authenticode } = {}
) {
  const problems = []
  if (!fs.existsSync(root) || !fs.statSync(root).isDirectory()) {
    return { problems: [`${root} is not a folder`], report: { checked: root } }
  }
  const present = new Set(walk(root))
  for (const file of GPUI_WINDOWS_REQUIRED_FILES) {
    if (!present.has(file)) {
      problems.push(
        file.startsWith(`${FFMPEG_DIR}/`)
          ? `${file} is missing: without the bundled FFmpeg the app cannot record`
          : `${file} is missing`
      )
    }
  }

  let staged = null
  if (present.has(VERSION_FILE)) {
    staged = fs.readFileSync(path.join(root, ...VERSION_FILE.split('/')), 'utf8').trim()
    if (version && staged !== version)
      problems.push(`${VERSION_FILE} says ${staged}, expected ${version}`)
  }

  const peFiles = findPeFiles(root)
  // Review: a placeholder named .exe/.dll (an empty file, a text stub) is not
  // a PE, so the signature check would never see it. Every .exe/.dll must be
  // a real PE image, the required binaries included.
  for (const relative of present) {
    if (/\.(?:exe|dll)$/i.test(relative) && !peFiles.includes(relative))
      problems.push(`${relative} is not a Windows PE binary`)
  }
  const rulesFor = gpuiWindowsPeRules({ executable: EXECUTABLE, ownBinaries: OWN_BINARIES })
  const unsigned = []
  for (const relative of peFiles) {
    const buffer = fs.readFileSync(path.join(root, ...relative.split('/')))
    try {
      problems.push(...runtimeProblems(relative, parsePe(buffer), rulesFor(relative)))
    } catch (error) {
      problems.push(`${relative}: ${error instanceof Error ? error.message : error}`)
    }
    const signature = embeddedSignature(buffer)
    if (!signature.embedded) unsigned.push({ relative, reason: signature.reason })
  }
  if (!allowUnsigned) {
    // Review: a signed check says whose signature it wants. Without a
    // publisher any valid certificate would pass.
    if (!publisher)
      problems.push(
        'the signed check needs --publisher (the expected Authenticode signer); pass --allow-unsigned for an unsigned build'
      )
    for (const { relative, reason } of unsigned)
      problems.push(`${relative} is not signed (${reason})`)
    // Without a publisher there is nothing to judge the signer by: the
    // refusal above stands alone.
    if (authenticode && publisher) {
      const embedded = peFiles.filter((relative) => !unsigned.some((u) => u.relative === relative))
      const statuses = authenticode(root, embedded)
      for (const relative of embedded) {
        const answer = statuses.get(relative)
        if (!answer || answer.status !== 'Valid') {
          problems.push(`${relative}: Authenticode ${answer?.status ?? 'unknown'}, not Valid`)
        } else if (answer.publisher !== publisher) {
          problems.push(`${relative}: signed by ${answer.publisher}, expected ${publisher}`)
        } else if (answer.timestamped === false) {
          problems.push(`${relative}: the signature has no timestamp`)
        }
      }
    }
  }

  return {
    problems,
    report: {
      checked: root,
      version: staged,
      peFiles: peFiles.length,
      unsigned: unsigned.map((entry) => entry.relative),
      signature: allowUnsigned
        ? 'not required (--allow-unsigned)'
        : authenticode
          ? 'embedded + Authenticode'
          : 'embedded certificate table only (Authenticode is checked on Windows)',
      ffmpeg: FFMPEG_REQUIRED_FILES.every((file) => present.has(`${FFMPEG_DIR}/${file}`))
    }
  }
}
