#!/usr/bin/env node
// Plan 280: permanently archives split GPUI release symbols (`.dSYM`, `.debug`,
// or `.pdb` archives) in private release storage under
// `symbols/<platform>/<releaseId>/<sourceCommit>/...` — never under public
// `releases/`, `updates/`, or `changelog/`.
//
//   pnpm release:symbols:upload -- --platform macos|windows|linux \
//     --file <symbols-archive> --release-id <releaseId> --source-commit <40-hex-sha> \
//     [--dry-run | --fake-target DIR | --verify | --upload --confirm-release-id <releaseId>]

import { resolve } from 'node:path'

import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import {
  formatPrivateSymbolsPlan,
  planPrivateSymbolsUpload,
  publishPrivateSymbols,
  verifyPrivateSymbols
} from './lib/gpui-release-symbols.mjs'
import { describeGpuiUploadOrigins } from './lib/gpui-release-upload.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'

const USAGE = [
  'pnpm release:symbols:upload -- --platform macos|windows|linux --file <archive> [--manifest <symbols-manifest.json>] --release-id <id> --source-commit <sha> [mode]',
  'mode: --dry-run (default) | --fake-target DIR | --verify [--fake-target DIR] | --upload --confirm-release-id <id>',
  'also: --json'
].join('\n')

const VALUE_FLAGS = [
  '--platform',
  '--file',
  '--manifest',
  '--release-id',
  '--source-commit',
  '--fake-target',
  '--confirm-release-id'
]

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (VALUE_FLAGS.includes(arg)) {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      const key = arg.slice(2)
      if (options[key] !== undefined) throw new Error(`${arg} is given twice`)
      options[key] = argv[++index]
    } else if (arg === '--dry-run') options.dryRun = true
    else if (arg === '--upload') options.upload = true
    else if (arg === '--verify') options.verify = true
    else if (arg === '--json') options.json = true
    else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

const envFlag = (value) => ['1', 'true', 'yes', 'on'].includes(value?.trim().toLowerCase() ?? '')

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(USAGE)
    return
  }
  const modes = [
    options.dryRun && '--dry-run',
    options.upload && '--upload',
    options.verify && '--verify',
    options['fake-target'] && !options.verify && '--fake-target'
  ].filter(Boolean)
  if (modes.length > 1) throw new Error(`${modes.join(' and ')} are different modes: pick one`)
  if (options['confirm-release-id'] && !options.upload) {
    throw new Error('--confirm-release-id goes with --upload')
  }
  if (options.upload && options['confirm-release-id'] !== options['release-id']) {
    throw new Error(
      `--confirm-release-id ${options['confirm-release-id'] ?? '(missing)'} must equal --release-id ${options['release-id']}`
    )
  }
  if (!options.platform || !options.file || !options['release-id'] || !options['source-commit']) {
    throw new Error(`--platform, --file, --release-id, and --source-commit are required\n${USAGE}`)
  }

  const plan = await planPrivateSymbolsUpload({
    platform: options.platform,
    filePath: resolve(options.file),
    manifestPath: options.manifest ? resolve(options.manifest) : null,
    releaseId: options['release-id'],
    sourceCommit: options['source-commit']
  })
  const fake = options['fake-target'] ? createFakeS3Target(options['fake-target']) : null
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

  if (options.json && !options.upload && !options.verify && !fake) {
    console.log(JSON.stringify({ plan, origins: originsInfo }, null, 2))
    return
  }
  for (const line of formatPrivateSymbolsPlan(plan, originsInfo)) {
    console.log(`[release:symbols:upload] ${line}`)
  }
  if (!options.upload && !options.verify && !fake) {
    console.log('[release:symbols:upload] dry run complete (nothing sent)')
    return
  }

  let targets
  if (fake) {
    targets = [{ name: `fake:${fake.root}`, config: fake.config }]
  } else {
    const originPlan = await planReleaseUploadOrigins({
      allowMirrorOnly: envFlag(process.env.VIDEORC_RELEASE_ALLOW_MIRROR_ONLY)
    })
    targets = originPlan.reachable
    for (const blocked of originPlan.blocked) {
      console.warn(
        `[release:symbols:upload] WARNING skipping unreachable origin ${blocked.name} (${blocked.reason})`
      )
    }
  }
  const transportFor = () => fake?.transport ?? null

  if (options.verify) {
    const findings = await verifyPrivateSymbols({ plan, targets, transportFor })
    if (options.json) console.log(JSON.stringify({ verified: findings }, null, 2))
    else console.log(`[release:symbols:upload] VERIFIED (${findings.length} private objects)`)
    return
  }

  const published = await publishPrivateSymbols({
    plan,
    targets,
    transportFor,
    onPublished: ({ target, artifact, result }) =>
      console.log(
        `[release:symbols:upload] ${target}: ${result.action} ${artifact.objectKey} (${artifact.sizeBytes} bytes)`
      )
  })
  if (options.json) console.log(JSON.stringify({ published }, null, 2))
  else console.log('[release:symbols:upload] PASS (private symbols archived permanently)')
}

main().catch((error) => {
  console.error(`[release:symbols:upload] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
})
