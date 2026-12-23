#!/usr/bin/env node
// Plan 280: verifies Windows GPUI `.pdb` symbols contain no bundled OAuth
// secrets (public-repo Actions handoff guard), extracts PE CodeView RSDS
// (GUID+age) from each staged `.exe`, and writes `symbols-manifest.json` plus
// the archive `.sha256` sidecar beside `Videorc-<version>-win-x64-symbols.zip`.
//
// Note: Cargo writes MSVC PDBs with underscores for hyphenated binary names
// (`videorc_backend.pdb`, `videorc_mcp.pdb`, and `Videorc.pdb`); keep those
// exact filenames so debuggers match the PDB path embedded in each `.exe`.

import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { basename, dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  SYMBOLS_MANIFEST_FILENAME,
  buildSymbolsManifest,
  parsePeCodeviewId,
  resolveBuildSourceCommit,
  scanFilesForBundledSecrets,
  sha256FileStream
} from './lib/gpui-release-symbols.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

export const WINDOWS_PDB_BINARIES = Object.freeze([
  { binary: 'Videorc.exe', pdb: 'Videorc.pdb' },
  { binary: 'videorc-backend.exe', pdb: 'videorc_backend.pdb' },
  { binary: 'videorc-mcp.exe', pdb: 'videorc_mcp.pdb' }
])

function parseArgs(argv) {
  const options = { requireOauthEnv: false }
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '--') continue
    if (
      ['--binaries', '--staged', '--archive', '--out', '--version', '--source-commit'].includes(arg)
    ) {
      if (i + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++i]
    } else if (arg === '--require-oauth-env') {
      options.requireOauthEnv = true
    } else {
      throw new Error(`unknown argument ${arg}`)
    }
  }
  return options
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  for (const key of ['binaries', 'staged', 'archive', 'out', 'version']) {
    if (!options[key]) throw new Error(`--${key} is required`)
  }
  const binariesDir = resolve(options.binaries)
  const stagedDir = resolve(options.staged)
  const archivePath = resolve(options.archive)
  const outDir = resolve(options.out)
  const sourceCommit = resolveBuildSourceCommit({
    explicit: options['source-commit'] ?? null,
    repoRoot
  })
  if (!sourceCommit) {
    throw new Error('source commit is required (pass --source-commit or run inside a git checkout)')
  }

  if (!existsSync(archivePath)) throw new Error(`symbols archive missing: ${archivePath}`)
  const pdbPaths = WINDOWS_PDB_BINARIES.map(({ pdb }) => join(binariesDir, pdb))
  for (const pdbPath of pdbPaths) {
    if (!existsSync(pdbPath)) throw new Error(`missing Windows PDB: ${pdbPath}`)
  }

  // Public-repo guard: fail closed if any compiled-in OAuth secret leaked into
  // a PDB (and in release jobs fail closed if the 7 OAuth env vars are absent).
  const secretScan = await scanFilesForBundledSecrets({
    files: pdbPaths,
    requireAllOauthEnv: options.requireOauthEnv
  })
  if (!secretScan.ok) {
    throw new Error(
      `refusing to hand off Windows symbols (secret scan failed):\n- ${secretScan.findings.join('\n- ')}`
    )
  }

  const entries = []
  for (const { binary, pdb } of WINDOWS_PDB_BINARIES) {
    const exePath = join(stagedDir, binary)
    if (!existsSync(exePath)) throw new Error(`missing staged Windows binary: ${exePath}`)
    const id = parsePeCodeviewId(readFileSync(exePath))
    if (!id) throw new Error(`could not read PE CodeView RSDS GUID+age from ${exePath}`)
    const pdbPath = join(binariesDir, pdb)
    entries.push({
      binary,
      symbolFile: pdb,
      idKind: 'pe-pdb-guid-age',
      id,
      sizeBytes: statSync(pdbPath).size,
      sha256: await sha256FileStream(pdbPath)
    })
  }

  const archiveSha256 = await sha256FileStream(archivePath)
  const archiveSizeBytes = statSync(archivePath).size
  const manifest = buildSymbolsManifest({
    platform: 'windows',
    version: options.version,
    sourceCommit,
    archive: basename(archivePath),
    archiveSha256,
    archiveSizeBytes,
    entries
  })

  const manifestPath = join(outDir, SYMBOLS_MANIFEST_FILENAME)
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`)
  writeFileSync(`${archivePath}.sha256`, `${archiveSha256}  ${basename(archivePath)}\n`)
  console.log(
    `[windows-symbols] wrote ${manifestPath} (${entries.length} PDBs, commit ${sourceCommit}, secret scan checked ${secretScan.checkedEnvCount} OAuth vars: clean)`
  )
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(`[windows-symbols] ${error instanceof Error ? error.message : error}`)
    process.exitCode = 1
  })
}
