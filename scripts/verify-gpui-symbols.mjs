#!/usr/bin/env node
// Plan 280: pre-publish symbol gate. Reads the build/symbol IDs out of the
// final packaged or signed binaries (ELF GNU Build ID, Mach-O LC_UUID, or
// Windows PE CodeView RSDS GUID+age) and compares them against the stored
// private `symbols-manifest.json` (and verifies the archive object exists in
// private storage when checking origins). Refuses to publish on any missing
// or mismatched ID.
//
//   pnpm release:symbols:verify -- --platform macos|linux|windows \
//     [--app <Videorc.app|.zip|AppDir|.AppImage|win-unpacked> | --release-manifest <candidate/release.json>] \
//     [--manifest <local symbols-manifest.json> | --release-id <id> --source-commit <sha> [--fake-target DIR]]

import { existsSync, readFileSync, statSync } from 'node:fs'
import { resolve } from 'node:path'

import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import {
  SYMBOLS_MANIFEST_FILENAME,
  readPackagedBinaryIds,
  sha256FileStream,
  storedSymbolsPrefix,
  verifyBinariesMatchSymbolsManifest
} from './lib/gpui-release-symbols.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'
import { inspectReleaseUploadArtifact } from './lib/release-upload-s3.mjs'
import { readRemoteTextObject } from './lib/windows-release-publication.mjs'

const USAGE = [
  'pnpm release:symbols:verify -- --platform macos|linux|windows [--app <Videorc.app|.zip|AppDir|.AppImage|win-unpacked> | --release-manifest <release.json>]',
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
        '--release-manifest',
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

async function loadManifestAndVerifyRemote(options) {
  if (options.manifest) {
    return JSON.parse(readFileSync(resolve(options.manifest), 'utf8'))
  }
  if (!options['release-id'] || !options['source-commit']) {
    throw new Error(`--manifest or (--release-id and --source-commit) is required\n${USAGE}`)
  }
  const prefix = storedSymbolsPrefix({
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
  if (!options.platform || (!options.app && !options['release-manifest'])) {
    throw new Error(`--platform and (--app or --release-manifest) are required\n${USAGE}`)
  }
  if (options.app && options['release-manifest']) {
    throw new Error(`pass either --app or --release-manifest, not both\n${USAGE}`)
  }

  const manifest = await loadManifestAndVerifyRemote(options)
  let binaryIds = null
  let expectedArtifactSha256 = null

  if (options['release-manifest']) {
    const releaseManifestPath = resolve(options['release-manifest'])
    if (!existsSync(releaseManifestPath)) {
      throw new Error(`release manifest not found: ${releaseManifestPath}`)
    }
    const releaseManifest = JSON.parse(readFileSync(releaseManifestPath, 'utf8'))
    if (options.platform === 'windows') {
      if (!releaseManifest.binaryIds) {
        throw new Error(`${releaseManifestPath} has no binaryIds (rebuild with gpui-sign --staged)`)
      }
      binaryIds = releaseManifest.binaryIds
    } else if (options.platform === 'linux') {
      if (!releaseManifest.sha256) {
        throw new Error(`${releaseManifestPath} has no AppImage sha256`)
      }
      expectedArtifactSha256 = releaseManifest.sha256
    } else {
      throw new Error('--release-manifest is supported for windows and linux; pass --app for macos')
    }
  } else {
    const appPath = resolve(options.app)
    if (!existsSync(appPath)) throw new Error(`packaged app not found: ${appPath}`)
    const isLinuxAppImage =
      options.platform === 'linux' &&
      !statSync(appPath).isDirectory() &&
      appPath.endsWith('.AppImage')
    if (isLinuxAppImage) {
      expectedArtifactSha256 = await sha256FileStream(appPath)
      // On Linux extract and verify every ELF GNU Build ID too; on macOS/other
      // hosts verify by build-time bound artifactSha256 without running AppImage.
      if (process.platform === 'linux') {
        binaryIds = readPackagedBinaryIds('linux', appPath)
      }
    } else {
      binaryIds = readPackagedBinaryIds(options.platform, appPath)
    }
  }

  const verdict = verifyBinariesMatchSymbolsManifest({
    manifest,
    binaryIds,
    expectedPlatform: options.platform,
    expectedVersion: manifest.version ?? null,
    expectedReleaseId: options.platform === 'linux' ? null : (options['release-id'] ?? null),
    expectedSourceCommit: options['source-commit'] ?? null,
    expectedArtifactSha256
  })
  if (!verdict.ok) {
    throw new Error(`symbol verification failed:\n- ${verdict.problems.join('\n- ')}`)
  }
  if (binaryIds) {
    for (const [name, id] of Object.entries(binaryIds)) {
      console.log(`[release:symbols:verify] OK ${name}: ${id}`)
    }
  }
  if (expectedArtifactSha256) {
    console.log(`[release:symbols:verify] OK artifactSha256: ${expectedArtifactSha256}`)
  }
  console.log('[release:symbols:verify] PASS (final binaries match stored private symbols)')
}

main().catch((error) => {
  console.error(`[release:symbols:verify] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
})
