#!/usr/bin/env node
// Plan 260 S5.5: the GPUI app's macOS update files to `updates/gpui/macos/` on
// every release origin: the counterpart of `release:upload:macos` (Electron's
// `updates/macos/`). The logic is `scripts/lib/gpui-release-upload.mjs`; the
// order is the release guide's (`.claude/skills/videorc-release/gpui.md`).
//
//   pnpm release:upload:gpui:macos -- --dir <feed dir>                    dry run (default)
//   pnpm release:upload:gpui:macos -- --dir <feed dir> --fake-target DIR  publish into a local fake origin
//   pnpm release:upload:gpui:macos -- --dir <feed dir> --verify [--fake-target DIR]
//                                                                         read each object back, no writes
//   pnpm release:upload:gpui:macos -- --dir <feed dir> --upload --confirm-version X.Y.Z
//                                                                         OWNER ONLY: every configured origin
//
// <feed dir> is what `pnpm feed:gpui` wrote: `latest-mac.yml` and the zip it
// names. Every run checks the pair (digest, size, the zipped app's version) and
// that the zipped app is stapled and notarised (`--allow-unnotarized` skips that
// for a rehearsal stand-in, and is refused with --upload).
//
// The default sends nothing: it prints the plan and the configured origins
// (names, buckets, hosts; never a credential). --fake-target runs the real
// publishing path (signed requests, immutable zip, conditional pointer, read-back)
// into a folder that can then be served as a loopback feed. --upload is the
// owner's: it needs the release upload credentials of the release skill in the
// environment and --confirm-version equal to the feed's version.
//
// Windows (gaps B1): `pnpm release:upload:gpui:windows -- --dir <candidate dir>`
// (the same as `--platform windows`), with the same modes. <candidate dir> is the
// GPUI signing job's workflow artifact (`gpui-windows-release.mjs`): the signed
// installer, `latest.yml`, `release.json`, its `.sha256` and the signing job's
// record, all checked against each other before a plan is made. It writes
// `updates/gpui/windows/` only. Authenticode is re-read when this runs on
// Windows; elsewhere the signing job's record, bound by SHA-256, stands for it.
import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'

import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import { GPUI_RECORD_FILE } from './lib/gpui-release-record.mjs'
import {
  assertStoredSymbolsForPublish,
  inspectStoredSymbolsForDryRun,
  releaseRequiresStoredSymbols,
  storedSymbolsPrefix
} from './lib/gpui-release-symbols.mjs'
import {
  describeGpuiUploadOrigins,
  formatGpuiUploadPlan,
  planGpuiMacUpload,
  planGpuiWindowsUpload,
  publishGpuiMacUpload,
  verifyGpuiMacUpload,
  zippedAppNotarization
} from './lib/gpui-release-upload.mjs'
import { authenticodeReader } from './lib/gpui-windows-release.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'

let tag = 'release:upload:gpui:macos'
const log = (line) => console.log(`[${tag}] ${line}`)
const USAGE = [
  'pnpm release:upload:gpui:macos -- --dir <feed dir> [--fake-target DIR] [--verify] [--upload --confirm-version X.Y.Z] [--allow-unnotarized] [--json]',
  'pnpm release:upload:gpui:windows -- --dir <candidate dir> [--release-id X.Y.Z-beta.N] [--fake-target DIR] [--verify] [--upload --confirm-version X.Y.Z] [--json]'
].join('\n')

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (
      ['--dir', '--fake-target', '--confirm-version', '--platform', '--release-id'].includes(arg)
    ) {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      if (options[arg.slice(2)] !== undefined) throw new Error(`${arg} is given twice`)
      options[arg.slice(2)] = argv[++index]
    } else if (arg === '--upload') options.upload = true
    else if (arg === '--verify') options.verify = true
    else if (arg === '--allow-unnotarized') options.allowUnnotarized = true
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
  const platform = options.platform ?? 'macos'
  if (!['macos', 'windows'].includes(platform)) {
    throw new Error(`--platform is macos or windows\n${USAGE}`)
  }
  tag = `release:upload:gpui:${platform}`
  if (!options.dir) throw new Error(`--dir is required\n${USAGE}`)
  if (platform === 'windows' && options.allowUnnotarized) {
    throw new Error('--allow-unnotarized is a macOS flag: a Windows candidate has no ticket')
  }
  if (options.upload && options['fake-target']) {
    throw new Error('--upload and --fake-target are different targets: pick one')
  }
  if (options.upload && options.allowUnnotarized) {
    throw new Error('--allow-unnotarized is for rehearsals: a real upload is always checked')
  }
  if (options.upload && options.verify)
    throw new Error('--verify reads back; run it after --upload')

  const plan =
    platform === 'windows'
      ? await planGpuiWindowsUpload({
          dir: path.resolve(options.dir),
          expect: { releaseId: options['release-id'] },
          readSignature: authenticodeReader()
        })
      : await planGpuiMacUpload({ dir: path.resolve(options.dir) })
  if (platform === 'windows') {
    log(
      process.platform === 'win32'
        ? `the installer's Authenticode signature was re-read here: Valid, timestamped, the manifest's publisher`
        : `WARNING not Windows: Authenticode is not re-read here (the signing job's record, bound by SHA-256, says Valid)`
    )
  } else if (options.allowUnnotarized) {
    log('WARNING --allow-unnotarized: the zipped app was not checked for a ticket')
  } else {
    const zip = plan.artifacts[0].path
    const verdict = zippedAppNotarization(zip)
    if (!verdict.stapled || !verdict.notarized) {
      throw new Error(
        `the app in ${path.basename(zip)} is not stapled and notarised (stapled ${verdict.stapled}, Gatekeeper ${verdict.source ?? 'rejected'}): run pnpm notarize:gpui:macos before pnpm feed:gpui`
      )
    }
    log(`the zipped app is stapled; Gatekeeper: ${verdict.source}`)
  }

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

  if (options.json) {
    console.log(
      JSON.stringify(
        {
          ...plan,
          artifacts: plan.artifacts.map(({ path: file, ...rest }) => ({ ...rest, file })),
          origins: originsInfo
        },
        null,
        2
      )
    )
  }
  for (const line of formatGpuiUploadPlan(plan, originsInfo)) log(line)

  if (options.verify) {
    const targets =
      fakeTargets ?? (await planReleaseUploadOrigins({ allowMirrorOnly: true })).reachable
    const checks = await verifyGpuiMacUpload({ plan, targets, transportFor })
    for (const check of checks) log(`verify [${check.target}] ${check.objectKey}: ${check.state}`)
    if (checks.some((check) => check.state !== 'identical')) {
      throw new Error('an object is missing or differs from the local file')
    }
    log('VERIFY: every object matches')
    return
  }

  const resolveSymbolCoords = () => {
    const dir = path.resolve(options.dir)
    if (platform === 'windows') {
      const manifest = JSON.parse(readFileSync(path.join(dir, 'release.json'), 'utf8'))
      return {
        releaseId: options['release-id'] ?? manifest.releaseId,
        releaseIdDefaulted: false,
        sourceCommit: manifest.sourceCommit,
        binaryIds: manifest.binaryIds ?? null
      }
    }
    const recordPath = path.join(dir, GPUI_RECORD_FILE)
    if (!existsSync(recordPath)) {
      throw new Error(
        `refusing to publish macOS ${plan.version} without ${GPUI_RECORD_FILE} in ${dir} (needed to verify stored private symbols by sourceCommit)`
      )
    }
    const record = JSON.parse(readFileSync(recordPath, 'utf8'))
    return {
      releaseId: options['release-id'] ?? `${plan.version}-beta.1`,
      releaseIdDefaulted: !options['release-id'],
      sourceCommit: record?.gpui?.sourceCommit ?? null,
      binaryIds: null
    }
  }

  const enforceStoredSymbols = async (targets) => {
    if (!releaseRequiresStoredSymbols(plan.version)) return
    const { releaseId, releaseIdDefaulted, sourceCommit, binaryIds } = resolveSymbolCoords()
    const check = await assertStoredSymbolsForPublish({
      platform,
      version: plan.version,
      releaseId,
      releaseIdDefaulted,
      sourceCommit,
      artifactPath: platform === 'macos' ? plan.artifacts[0].path : null,
      binaryIds,
      targets,
      transportFor
    })
    log(
      `verified stored private symbols (${check.prefix}, ${Object.keys(check.binaryIds).length} binaries match)`
    )
  }

  if (fake) {
    await enforceStoredSymbols(fakeTargets)
    await publishGpuiMacUpload({
      plan,
      targets: fakeTargets,
      transportFor,
      onPublished: ({ target, artifact, result }) =>
        log(`[${target}] ${result.action} ${artifact.objectKey}`)
    })
    log(
      `FAKE TARGET: published into ${fake.root} (serve it as the feed root; nothing left this computer)`
    )
    return
  }

  if (!options.upload) {
    if (releaseRequiresStoredSymbols(plan.version)) {
      try {
        const { releaseId, releaseIdDefaulted, sourceCommit, binaryIds } = resolveSymbolCoords()
        if ((originsInfo.origins ?? []).length > 0) {
          const originPlan = await planReleaseUploadOrigins({ allowMirrorOnly: true })
          const symDryRun = await inspectStoredSymbolsForDryRun({
            platform,
            version: plan.version,
            releaseId,
            releaseIdDefaulted,
            sourceCommit,
            artifactPath: platform === 'macos' ? plan.artifacts[0].path : null,
            binaryIds,
            targets: originPlan.reachable,
            transportFor
          })
          log(symDryRun.summary)
        } else {
          const prefix =
            releaseId && sourceCommit
              ? storedSymbolsPrefix({ platform, releaseId, sourceCommit })
              : '(missing releaseId/sourceCommit)'
          log(
            `symbols: required for ${plan.version} (unchecked: no origins configured; expected ${prefix})`
          )
        }
      } catch (error) {
        log(`symbols: NOT READY (${error instanceof Error ? error.message : error})`)
      }
    }
    log(
      `DRY RUN: nothing was uploaded. The owner publishes with --upload --confirm-version ${plan.version}`
    )
    return
  }

  // OWNER ONLY from here.
  if (options['confirm-version'] !== plan.version) {
    throw new Error(
      `--confirm-version ${options['confirm-version'] ?? '(missing)'} is not the feed's version ${plan.version}`
    )
  }
  const originPlan = await planReleaseUploadOrigins({
    allowMirrorOnly: envFlag(process.env.VIDEORC_RELEASE_ALLOW_MIRROR_ONLY)
  })
  for (const origin of originPlan.blocked) {
    log(`WARNING origin ${origin.name} is unreachable and is skipped (${origin.reason})`)
  }
  await enforceStoredSymbols(originPlan.reachable)
  await publishGpuiMacUpload({
    plan,
    targets: originPlan.reachable,
    onPublished: ({ target, artifact, result }) =>
      log(`[${target}] ${result.action} ${artifact.objectKey} ${artifact.sizeBytes} bytes`)
  })
  if (originPlan.blocked.length) {
    log(
      `WARNING published WITHOUT ${originPlan.blocked.map((origin) => origin.name).join(', ')}. Run the same command again once it answers: the ${platform === 'windows' ? 'installer' : 'zip'} is reused where it is, the feed file skipped where it matches.`
    )
  }
  log(
    `PASS: ${plan.version} is under ${plan.prefix}/ on ${originPlan.reachable.map((origin) => origin.name).join(', ')}. ${platform === 'windows' ? 'With VIDEORC_GPUI_UPDATE_FEED on, every GPUI Windows install reads it at its next check.' : 'The feed stays dark until VIDEORC_GPUI_UPDATE_FEED is on.'}`
  )
}

main().catch((error) => {
  console.error(`[${tag}] FAIL (${error instanceof Error ? error.message : error})`)
  process.exitCode = 1
})
