#!/usr/bin/env node
// Plan 280: pre-publish symbol gate. Reads the build/symbol IDs out of the
// final packaged or signed binaries (ELF GNU Build ID, Mach-O LC_UUID, or
// Windows PE CodeView RSDS GUID+age) and compares them against the stored
// private `symbols-manifest.json` (and verifies the archive object exists in
// private storage when checking origins). Refuses to publish on any missing
// or mismatched ID.
//
//   pnpm release:symbols:verify -- --platform macos|linux|windows \
//     --app <Videorc.app|AppDir|win-unpacked> \
//     [--manifest <local symbols-manifest.json> | --release-id <id> --source-commit <sha> [--fake-target DIR]]

import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import {
  EXPECTED_SYMBOL_BINARIES,
  SYMBOLS_MANIFEST_FILENAME,
  parseElfGnuBuildIdFromReadelf,
  parseMachoUuidFromDwarfdump,
  parsePeCodeviewId,
  privateSymbolsPrefix,
  verifyBinariesMatchSymbolsManifest
} from './lib/gpui-release-symbols.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'
import { inspectReleaseUploadArtifact } from './lib/release-upload-s3.mjs'
import { readRemoteTextObject } from './lib/windows-release-publication.mjs'

const USAGE = [
  'pnpm release:symbols:verify -- --platform macos|linux|windows --app <Videorc.app|AppDir|win-unpacked>',
  '  --manifest <symbols-manifest.json> | --release-id <id> --source-commit <sha> [--fake-target DIR]'
].join('\n')

function parseArgs(argv) {
  const options = {}
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '--') continue
    if (
      [
        '--platform',
        '--app',
        '--manifest',
        '--release-id',
        '--source-commit',
        '--fake-target'
      ].includes(arg)
    ) {
      if (i + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++i]
    } else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

function readPackagedBinaryIds(platform, appPath) {
  const ids = {}
  const binaries = EXPECTED_SYMBOL_BINARIES[platform]
  if (!binaries) throw new Error(`unsupported platform ${platform}`)

  for (const name of binaries) {
    const file =
      platform === 'macos' ? join(appPath, 'Contents', 'MacOS', name) : join(appPath, name)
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

async function loadManifestAndVerifyRemote(options) {
  if (options.manifest) {
    return JSON.parse(readFileSync(resolve(options.manifest), 'utf8'))
  }
  if (!options['release-id'] || !options['source-commit']) {
    throw new Error(`--manifest or (--release-id and --source-commit) is required\n${USAGE}`)
  }
  const prefix = privateSymbolsPrefix({
    platform: options.platform,
    releaseId: options['release-id'],
    sourceCommit: options['source-commit']
  })
  const manifestKey = `${prefix}/${SYMBOLS_MANIFEST_FILENAME}`
  const fake = options['fake-target'] ? createFakeS3Target(options['fake-target']) : null
  const targets = fake
    ? [{ name: `fake:${fake.root}`, config: fake.config }]
    : (await planReleaseUploadOrigins({ allowMirrorOnly: false })).reachable
  if (!targets.length) throw new Error('no release origin configured to verify stored symbols')

  let loaded = null
  for (const target of targets) {
    const transport = fake?.transport ?? null
    const text = await readRemoteTextObject({
      config: target.config,
      objectKey: manifestKey,
      transport
    })
    if (text === null) {
      throw new Error(`stored symbols manifest missing on ${target.name}: ${manifestKey}`)
    }
    const manifest = JSON.parse(text)
    const archiveKey = `${prefix}/${manifest.archive}`
    const inspection = await inspectReleaseUploadArtifact({
      artifact: {
        label: 'symbols-archive',
        immutable: true,
        contentType: options.platform === 'windows' ? 'application/zip' : 'application/gzip',
        objectKey: archiveKey,
        sha256: manifest.archiveSha256,
        sizeBytes: manifest.archiveSizeBytes
      },
      config: target.config,
      transport
    })
    if (inspection.state !== 'identical') {
      throw new Error(
        `stored symbols archive check failed on ${target.name} (${archiveKey}): ${inspection.state}`
      )
    }
    loaded = manifest
  }
  return loaded
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(USAGE)
    return
  }
  if (!options.platform || !options.app) {
    throw new Error(`--platform and --app are required\n${USAGE}`)
  }
  const appPath = resolve(options.app)
  if (!existsSync(appPath)) throw new Error(`packaged app not found: ${appPath}`)

  const manifest = await loadManifestAndVerifyRemote(options)
  const binaryIds = readPackagedBinaryIds(options.platform, appPath)
  const verdict = verifyBinariesMatchSymbolsManifest({
    manifest,
    binaryIds,
    expectedPlatform: options.platform,
    expectedReleaseId: options['release-id'] ?? null,
    expectedSourceCommit: options['source-commit'] ?? null
  })
  if (!verdict.ok) {
    throw new Error(`symbol verification failed:\n- ${verdict.problems.join('\n- ')}`)
  }
  for (const [name, id] of Object.entries(binaryIds)) {
    console.log(`[release:symbols:verify] OK ${name}: ${id}`)
  }
  console.log('[release:symbols:verify] PASS (final binaries match stored private symbols)')
}

main().catch((error) => {
  console.error(`[release:symbols:verify] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
})
