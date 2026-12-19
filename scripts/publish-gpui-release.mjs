#!/usr/bin/env node
// Plan 262 B8: the GPUI app's public download and changelog. The feed itself is
// `release:upload:gpui:macos` (`updates/gpui/macos/` only); this publishes what
// the download page and the in-app notices read. The logic and the key layout are
// `scripts/lib/gpui-download-publish.mjs`; the order is the release guide's
// (`.claude/skills/videorc-release/gpui.md`, "Publishing").
//
//   pnpm release:publish:gpui:macos -- --record <gpui-release.json> --dmg <Videorc-X.Y.Z-mac-arm64.dmg>
//        --release-id X.Y.Z-beta.N                                   dry run (the default; --dry-run says so)
//   pnpm release:publish:gpui:linux-changelog -- --release-id X.Y.Z-beta.N (or X.Y.Z-alpha.N)
//                                                                     the Linux entry in changelog.json only
//   pnpm release:publish:gpui:windows -- --candidate <dir> --release-id X.Y.Z-beta.N [--source-commit SHA]
//                                                                     the Windows download, its manifest and
//                                                                     changelog (gaps B1); <dir> is the GPUI
//                                                                     signing job's artifact
//
//   either, plus one of:
//     --dry-run                     print every key and body; no network (the default)
//     --remote-changelog FILE       dry run: merge into this copy of the published changelog
//     --fake-target DIR             publish into a local fake origin through the real path
//     --verify [--fake-target DIR]  read every object back on every origin, no writes
//     --upload --confirm-release-id <releaseId>
//                                   OWNER ONLY: every configured origin, mirrors first
//   and --changelog-dir DIR (default changelog/), --allow-unnotarized (rehearsals), --json.
//
// The dry run sends nothing and reads no origin: its changelog body is this
// release's entry merged into --remote-changelog (or an empty document). A real
// run reads every reachable origin's changelog first, keeps every entry on any of
// them, adds this release's entry (which must list the platform) and withholds
// other platforms' unpublished entries. Electron's download manifests
// (`releases/macos/latest/release.json`, `releases/windows/latest/release.json`,
// `releases/windows/pilot/release.json`) and every update feed are refused.
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { loadChangelogEntries } from './lib/changelog.mjs'
import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import {
  dmgNotarization,
  formatGpuiPublishPlan,
  planGpuiLinuxChangelog,
  planGpuiMacosDownload,
  planGpuiWindowsDownload,
  prepareGpuiChangelog,
  publishGpuiDownload,
  readPublishedChangelogs,
  verifyGpuiDownload,
  withChangelog
} from './lib/gpui-download-publish.mjs'
import { describeGpuiUploadOrigins } from './lib/gpui-release-upload.mjs'
import { authenticodeReader } from './lib/gpui-windows-release.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'
import { readRemoteTextObject } from './lib/windows-release-publication.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const USAGE = [
  'pnpm release:publish:gpui:macos -- --record <gpui-release.json> --dmg <dmg> --release-id X.Y.Z-beta.N [mode]',
  'pnpm release:publish:gpui:linux-changelog -- --release-id X.Y.Z-beta.N (or X.Y.Z-alpha.N) [mode]',
  'pnpm release:publish:gpui:windows -- --candidate <dir> --release-id X.Y.Z-beta.N [--source-commit SHA] [mode]',
  'mode: --dry-run (default) [--remote-changelog FILE] | --fake-target DIR | --verify [--fake-target DIR] | --upload --confirm-release-id <id>',
  'also: --changelog-dir DIR, --allow-unnotarized, --json'
].join('\n')

const VALUE_FLAGS = [
  '--platform',
  '--record',
  '--dmg',
  '--candidate',
  '--source-commit',
  '--release-id',
  '--fake-target',
  '--confirm-release-id',
  '--remote-changelog',
  '--changelog-dir'
]
const BOOLEAN_FLAGS = {
  '--allow-unnotarized': 'allowUnnotarized',
  '--dry-run': 'dryRun',
  '--json': 'json',
  '--upload': 'upload',
  '--verify': 'verify'
}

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
    } else if (BOOLEAN_FLAGS[arg]) options[BOOLEAN_FLAGS[arg]] = true
    else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

const envFlag = (value) => ['1', 'true', 'yes', 'on'].includes(value?.trim().toLowerCase() ?? '')

async function main() {
  const options = parseArgs(process.argv.slice(2))
  const platform = options.platform
  const log = (line) => console.log(`[release:publish:gpui:${platform ?? '?'}] ${line}`)
  if (options.help) {
    console.log(USAGE)
    return
  }
  if (!options['release-id']) throw new Error(`--release-id is required\n${USAGE}`)
  const modes = [
    options.dryRun && '--dry-run',
    options.upload && '--upload',
    options.verify && '--verify',
    options['fake-target'] && !options.verify && '--fake-target'
  ].filter(Boolean)
  if (modes.length > 1) throw new Error(`${modes.join(' and ')} are different modes: pick one`)
  if (options['remote-changelog'] && modes.length && modes[0] !== '--dry-run') {
    throw new Error('--remote-changelog is for the dry run: a real run reads each origin')
  }
  if (options.upload && options.allowUnnotarized) {
    throw new Error('--allow-unnotarized is for rehearsals: a real upload is always checked')
  }
  if (options['confirm-release-id'] && !options.upload) {
    throw new Error('--confirm-release-id goes with --upload')
  }

  let plan
  if (platform === 'macos') {
    if (!options.record || !options.dmg) throw new Error(`macOS needs --record and --dmg\n${USAGE}`)
    if (options.candidate || options['source-commit']) {
      throw new Error('--candidate and --source-commit are for Windows')
    }
    plan = await planGpuiMacosDownload({
      dmgPath: resolve(options.dmg),
      recordPath: resolve(options.record),
      releaseId: options['release-id']
    })
    if (options.allowUnnotarized) {
      log('WARNING --allow-unnotarized: the DMG was not checked for a ticket')
    } else if (process.platform !== 'darwin') {
      if (options.upload)
        throw new Error('a real upload checks the DMG with stapler: run it on the release Mac')
      log(
        'WARNING not macOS: the DMG notarisation is not checked here (the record binds its bytes)'
      )
    } else {
      const verdict = dmgNotarization(plan.artifacts[0].path)
      if (!verdict.stapled || !verdict.notarized) {
        throw new Error(
          `${plan.dmgFilename} is not stapled and notarised (stapled ${verdict.stapled}, Gatekeeper ${verdict.source ?? 'rejected'}): run pnpm notarize:gpui:macos -- --dmg`
        )
      }
      log(`the DMG is stapled; Gatekeeper: ${verdict.source}`)
    }
  } else if (platform === 'windows') {
    if (options.record || options.dmg) {
      throw new Error(
        'Windows reads a GPUI candidate folder: --candidate <dir>, not --record or --dmg'
      )
    }
    if (!options.candidate) throw new Error(`Windows needs --candidate <dir>\n${USAGE}`)
    if (options.allowUnnotarized) throw new Error('--allow-unnotarized is a macOS flag')
    plan = planGpuiWindowsDownload({
      candidateDir: resolve(options.candidate),
      readSignature: authenticodeReader(),
      releaseId: options['release-id'],
      sourceCommit: options['source-commit'] ?? null
    })
    log(
      process.platform === 'win32'
        ? "the installer's Authenticode signature was re-read here: Valid, timestamped, the manifest's publisher"
        : "WARNING not Windows: Authenticode is not re-read here (the signing job's record, bound by SHA-256, says Valid)"
    )
  } else if (platform === 'linux') {
    if (options.candidate || options['source-commit']) {
      throw new Error('--candidate and --source-commit are for Windows')
    }
    if (options.record || options.dmg) {
      throw new Error(
        'Linux publishes the changelog only: the AppImage and its release.json are pnpm release:publish:gpui:linux-download'
      )
    }
    plan = planGpuiLinuxChangelog({ releaseId: options['release-id'] })
  } else {
    throw new Error(`--platform is macos, linux or windows\n${USAGE}`)
  }

  const entries = await loadChangelogEntries(
    resolve(options['changelog-dir'] ?? join(repoRoot, 'changelog'))
  )

  const fake = options['fake-target'] ? createFakeS3Target(options['fake-target']) : null
  const transportFor = () => fake?.transport ?? null
  const isDryRun = !fake && !options.upload && !options.verify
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

  let targets = []
  let blocked = []
  if (fake) targets = [{ name: `fake:${fake.root}`, config: fake.config }]
  else if (options.verify)
    targets = (await planReleaseUploadOrigins({ allowMirrorOnly: true })).reachable
  else if (options.upload) {
    if (options['confirm-release-id'] !== plan.releaseId) {
      throw new Error(
        `--confirm-release-id ${options['confirm-release-id'] ?? '(missing)'} is not ${plan.releaseId}`
      )
    }
    const originPlan = await planReleaseUploadOrigins({
      allowMirrorOnly: envFlag(process.env.VIDEORC_RELEASE_ALLOW_MIRROR_ONLY)
    })
    targets = originPlan.reachable
    blocked = originPlan.blocked
    for (const origin of blocked) {
      log(`WARNING origin ${origin.name} is unreachable and is skipped (${origin.reason})`)
    }
  }

  const remotes = isDryRun
    ? options['remote-changelog']
      ? [
          {
            name: options['remote-changelog'],
            document: JSON.parse(readFileSync(resolve(options['remote-changelog']), 'utf8'))
          }
        ]
      : []
    : await readPublishedChangelogs({ readText: readRemoteTextObject, targets, transportFor })
  const changelog = prepareGpuiChangelog({
    entries,
    generatedAt: new Date().toISOString(),
    platform,
    releaseId: plan.releaseId,
    remotes
  })
  plan = withChangelog(plan, changelog)

  if (options.json) {
    console.log(
      JSON.stringify(
        {
          ...plan,
          artifacts: plan.artifacts.map(({ body, path, ...rest }) => ({
            ...rest,
            ...(path ? { file: path } : { body: body.toString('utf8') })
          })),
          origins: originsInfo
        },
        null,
        2
      )
    )
  }
  for (const line of formatGpuiPublishPlan(plan, originsInfo)) log(line)

  if (options.verify) {
    const checks = await verifyGpuiDownload({
      plan,
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    for (const check of checks) log(`verify [${check.target}] ${check.objectKey}: ${check.state}`)
    if (checks.some((check) => !['identical', 'lists-release'].includes(check.state))) {
      throw new Error('an object is missing or differs, or the changelog does not list the release')
    }
    log('VERIFY: every object matches and the changelog lists the release')
    return
  }

  if (isDryRun) {
    log(
      `DRY RUN: nothing was sent and no origin was read${options['remote-changelog'] ? '' : ' (the changelog body merges into an empty document; a real run keeps every published entry)'}. The owner publishes with --upload --confirm-release-id ${plan.releaseId}`
    )
    return
  }

  // A fake target, or OWNER ONLY from here (--upload).
  const onPublished = ({ target, artifact, result }) =>
    log(`[${target}] ${result.action} ${artifact.objectKey} ${artifact.sizeBytes} bytes`)
  await publishGpuiDownload({ plan, targets, transportFor, onPublished })
  if (fake) {
    log(`FAKE TARGET: published into ${fake.root} (nothing left this machine)`)
    return
  }
  if (blocked.length) {
    log(
      `WARNING published WITHOUT ${blocked.map((origin) => origin.name).join(', ')}. Run the same command again once it answers: immutable objects are reused, pointers skipped where they match.`
    )
  }
  log(
    `PASS: ${plan.releaseId} on ${targets.map((origin) => origin.name).join(', ')}.${platform === 'macos' ? ' The download page serves it once videorc-web reads releases/macos/gpui/latest/release.json (B4).' : platform === 'windows' ? ' The Windows download page serves it only once videorc-web reads releases/windows/gpui/latest/release.json and accepts a -beta.N id.' : ''}`
  )
}

main().catch((error) => {
  console.error(`[release:publish:gpui] FAIL (${error instanceof Error ? error.message : error})`)
  process.exitCode = 1
})
