#!/usr/bin/env node
// Plan 280: single release-Mac command for Windows debug symbols.
// Decrypts `Videorc-<V>-win-x64-symbols.zip.enc` using the private key file
// named in `VIDEORC_SYMBOLS_PRIVATE_KEY_FILE`, verifies the decrypted zip's
// SHA-256 and size against `symbols-manifest.json`, archives it permanently
// into private release storage (`symbols/windows/<releaseId>/<sourceCommit>/`),
// and deletes the temporary plaintext zip automatically.
//
//   VIDEORC_SYMBOLS_PRIVATE_KEY_FILE=/path/to/private.pem \
//     pnpm release:symbols:decrypt-upload -- --platform windows \
//       --encrypted <dir>/Videorc-<V>-win-x64-symbols.zip.enc \
//       --manifest <dir>/symbols-manifest.json \
//       --release-id <V>-beta.<N> --source-commit <sha> \
//       [--dry-run | --fake-target DIR | --upload --confirm-release-id <V>-beta.<N>]

import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import { describeGpuiUploadOrigins } from './lib/gpui-release-upload.mjs'
import {
  assertSymbolsArchiveFilename,
  formatPrivateSymbolsPlan,
  planPrivateSymbolsUpload,
  publishPrivateSymbols,
  verifyPrivateSymbols
} from './lib/gpui-release-symbols.mjs'
import {
  SYMBOLS_PRIVATE_KEY_ENV,
  decryptSymbolsArchive
} from './lib/gpui-release-symbols-crypto.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'

const USAGE = [
  'VIDEORC_SYMBOLS_PRIVATE_KEY_FILE=<private.pem> pnpm release:symbols:decrypt-upload -- \\',
  '  --platform windows --encrypted <symbols.zip.enc> --manifest <symbols-manifest.json> \\',
  '  --release-id <X.Y.Z-beta.N> --source-commit <40-char-sha> \\',
  '  [--dry-run | --fake-target DIR | --verify | --upload --confirm-release-id <id>]'
].join('\n')

function parseArgs(argv) {
  const options = { platform: 'windows' }
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '--') continue
    if (
      [
        '--platform',
        '--encrypted',
        '--manifest',
        '--release-id',
        '--source-commit',
        '--fake-target',
        '--confirm-release-id'
      ].includes(arg)
    ) {
      if (i + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++i]
    } else if (arg === '--dry-run') options.dryRun = true
    else if (arg === '--upload') options.upload = true
    else if (arg === '--verify') options.verify = true
    else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(USAGE)
    return
  }
  for (const required of ['encrypted', 'manifest', 'release-id', 'source-commit']) {
    if (!options[required]) throw new Error(`--${required} is required\n${USAGE}`)
  }
  const modes = [
    options.dryRun && '--dry-run',
    options.upload && '--upload',
    options.verify && '--verify',
    options['fake-target'] && !options.verify && '--fake-target'
  ].filter(Boolean)
  if (modes.length > 1) throw new Error(`${modes.join(' and ')} are different modes: pick one`)
  if (options.upload && options['confirm-release-id'] !== options['release-id']) {
    throw new Error(
      `--confirm-release-id ${options['confirm-release-id'] ?? '(missing)'} is not ${options['release-id']}`
    )
  }

  const privateKeyPath = process.env[SYMBOLS_PRIVATE_KEY_ENV]?.trim()
  if (!privateKeyPath) {
    throw new Error(
      `set ${SYMBOLS_PRIVATE_KEY_ENV} to the release Mac private key file path (never pass key material on the command line)`
    )
  }
  const manifestPath = resolve(options.manifest)
  if (!existsSync(manifestPath)) throw new Error(`symbols manifest not found: ${manifestPath}`)
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'))
  if (!manifest.archive || !manifest.archiveSha256 || !manifest.archiveSizeBytes) {
    throw new Error(`symbols manifest ${manifestPath} is missing archive digest metadata`)
  }
  const archiveFilename = assertSymbolsArchiveFilename(options.platform, manifest.archive)

  const scratchDir = mkdtempSync(join(tmpdir(), 'videorc-symbols-decrypt-'))
  try {
    const decryptedPath = join(scratchDir, archiveFilename)
    const decrypted = await decryptSymbolsArchive({
      inputPath: resolve(options.encrypted),
      outputPath: decryptedPath,
      privateKeyPath: resolve(privateKeyPath),
      expectedSha256: manifest.archiveSha256,
      expectedSizeBytes: manifest.archiveSizeBytes
    })
    console.log(
      `[release:symbols:decrypt-upload] decrypted & verified ${manifest.archive} (${decrypted.sizeBytes} bytes, sha256 ${decrypted.sha256})`
    )

    const plan = await planPrivateSymbolsUpload({
      platform: options.platform,
      filePath: decryptedPath,
      manifestPath,
      releaseId: options['release-id'],
      sourceCommit: options['source-commit']
    })

    const fake = options['fake-target'] ? createFakeS3Target(options['fake-target']) : null
    const fakeTargets = fake ? [{ name: `fake:${fake.root}`, config: fake.config }] : null
    const transportFor = () => fake?.transport ?? null
    const originsInfo = fake
      ? {
          origins: [
            {
              name: `fake:${fake.root}`,
              bucket: 'fake-target',
              endpointHost: 'local folder',
              primary: true
            }
          ]
        }
      : describeGpuiUploadOrigins()

    for (const line of formatPrivateSymbolsPlan(plan, originsInfo)) {
      console.log(`[release:symbols:decrypt-upload] ${line}`)
    }

    if (options.verify) {
      const targets =
        fakeTargets ?? (await planReleaseUploadOrigins({ allowMirrorOnly: false })).reachable
      await verifyPrivateSymbols({ plan, targets, transportFor })
      console.log('[release:symbols:decrypt-upload] VERIFY: all private symbol objects match')
      return
    }
    if (fake) {
      await publishPrivateSymbols({
        plan,
        targets: fakeTargets,
        transportFor,
        onPublished: ({ target, artifact, result }) =>
          console.log(
            `[release:symbols:decrypt-upload] [${target}] ${result.action} ${artifact.objectKey}`
          )
      })
      console.log(`[release:symbols:decrypt-upload] FAKE TARGET: archived into ${fake.root}`)
      return
    }
    if (!options.upload) {
      console.log(
        `[release:symbols:decrypt-upload] DRY RUN: decrypted archive verified; nothing uploaded. Publish with --upload --confirm-release-id ${plan.releaseId}`
      )
      return
    }
    const originPlan = await planReleaseUploadOrigins({ allowMirrorOnly: false })
    await publishPrivateSymbols({
      plan,
      targets: originPlan.reachable,
      onPublished: ({ target, artifact, result }) =>
        console.log(
          `[release:symbols:decrypt-upload] [${target}] ${result.action} ${artifact.objectKey} ${artifact.sizeBytes} bytes`
        )
    })
    console.log(
      `[release:symbols:decrypt-upload] PASS: archived privately under ${plan.prefix}/ on ${originPlan.reachable.map((o) => o.name).join(', ')}`
    )
  } finally {
    rmSync(scratchDir, { recursive: true, force: true })
  }
}

main().catch((error) => {
  console.error(
    `[release:symbols:decrypt-upload] FAIL (${error instanceof Error ? error.message : error})`
  )
  process.exitCode = 1
})
