#!/usr/bin/env node
// W280: the GPUI Linux AppImage's public download, without a hand copy.
// `release-linux-alpha.yml app=gpui` stores the candidate privately under
// candidates/linux-alpha/<id>/<commit>/gpui/; this copies it create-only to
// releases/linux-<channel>/<id>/ (alpha or beta, from the id; the AppImage, its .sha256, then release.json with
// the committed acceptance record) and reads every object back. The logic and
// the key layout are `scripts/lib/linux-public-release.mjs`; the order is the
// release guide's (`.claude/skills/videorc-release/gpui.md`, "Linux Beta (from
// 0.39.2)"; "The Linux switch" for the Alpha).
//
//   pnpm release:publish:gpui:linux-download -- --release-id X.Y.Z-beta.N [mode]
//   (X.Y.Z-alpha.N for an Alpha; Linux is a Beta from 0.39.2-beta.1 on)
//
//   mode, one of:
//     (none) or --dry-run           read the candidate, download and hash it, check
//                                   the record and every public key; write nothing
//                                   (names any unreachable origin it could not check)
//     --fake-target DIR             publish into a local fake origin that already
//                                   holds the candidate (rehearsals and tests)
//     --verify [--fake-target DIR]  read every public object back, no writes
//     --upload --confirm-release-id <releaseId>
//                                   OWNER ONLY: every reachable origin, mirrors first
//   and:
//     --record-commit SHA   the record commit the public release.json pins
//                           (default: the newest commit on --record-ref that touched
//                           docs/acceptance/linux-<channel>/<id>.json)
//     --record-ref REF      where the record must be merged (default origin/main)
//     --repo DIR            the git checkout the record is read from (default this one)
//     --work-dir DIR        where the AppImage is downloaded
//                           (default apps/desktop/release/linux-public/<id>)
//     --json                stdout is the public release.json only, printed after every
//                           check of the mode passed; status lines go to stderr
//
// --verify fails when a configured origin is unreachable, unless
// VIDEORC_RELEASE_ALLOW_MIRROR_ONLY=1; then it names the origins it skipped.
//
// The candidate's source commit comes from the record. Never prints credentials.
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { createFakeS3Target } from './lib/fake-s3-target.mjs'
import {
  assertStoredSymbolsForPublish,
  inspectStoredSymbolsForDryRun,
  releaseRequiresStoredSymbols
} from './lib/gpui-release-symbols.mjs'
import {
  buildLinuxPublicManifest,
  fetchLinuxCandidateAppImage,
  formatLinuxPublicPlan,
  planLinuxPublicRelease,
  preflightLinuxPublicRelease,
  publishLinuxPublicRelease,
  readLinuxAcceptanceRecordAtCommit,
  readLinuxCandidate,
  summarizeLinuxPublicVerify,
  verifyLinuxPublicRelease
} from './lib/linux-public-release.mjs'
import { planReleaseUploadOrigins } from './lib/release-upload-origins.mjs'
import { createReleaseUploadS3Transport } from './lib/release-upload-s3.mjs'
import { readRemoteTextObject } from './lib/windows-release-publication.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const USAGE = [
  'pnpm release:publish:gpui:linux-download -- --release-id X.Y.Z-beta.N (or X.Y.Z-alpha.N) [mode]',
  'mode: --dry-run (default) | --fake-target DIR | --verify [--fake-target DIR] | --upload --confirm-release-id <id>',
  'also: --record-commit SHA, --record-ref REF (default origin/main), --repo DIR, --work-dir DIR, --json'
].join('\n')

const VALUE_FLAGS = [
  '--release-id',
  '--repo',
  '--record-commit',
  '--record-ref',
  '--work-dir',
  '--fake-target',
  '--confirm-release-id'
]
const BOOLEAN_FLAGS = {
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
      const value = argv[++index]
      // An empty shell variable must never turn a flag off: an empty
      // --fake-target would otherwise fall through to the real origins.
      if (value.trim() === '') throw new Error(`${arg} is empty`)
      options[key] = value
    } else if (BOOLEAN_FLAGS[arg]) options[BOOLEAN_FLAGS[arg]] = true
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
  // With --json, stdout carries the public release.json only; status goes to stderr.
  const log = (line) =>
    (options.json ? console.error : console.log)(`[release:publish:gpui:linux-download] ${line}`)
  const releaseId = options['release-id']
  if (!releaseId) throw new Error(`--release-id is required\n${USAGE}`)
  const modes = [
    options.dryRun && '--dry-run',
    options.upload && '--upload',
    options.verify && '--verify',
    options['fake-target'] !== undefined && !options.verify && '--fake-target'
  ].filter(Boolean)
  if (modes.length > 1) throw new Error(`${modes.join(' and ')} are different modes: pick one`)
  if (options['confirm-release-id'] !== undefined && !options.upload) {
    throw new Error('--confirm-release-id goes with --upload')
  }
  if (options.upload && options['confirm-release-id'] !== releaseId) {
    throw new Error(
      `--confirm-release-id ${options['confirm-release-id'] ?? '(missing)'} is not ${releaseId}`
    )
  }
  const allowSkipped = envFlag(process.env.VIDEORC_RELEASE_ALLOW_MIRROR_ONLY)

  // 1. The record, from merged git history. It names the candidate's commit.
  const { record, recordCommit, path } = readLinuxAcceptanceRecordAtCommit({
    recordCommit: options['record-commit'] ?? null,
    recordRef: options['record-ref'] ?? 'origin/main',
    releaseId,
    repoRoot: resolve(options.repo ?? repoRoot)
  })
  log(`record ${path} at ${recordCommit} (${record.status ?? record.kind})`)

  // 2. The origins: a fake folder, or every reachable configured origin.
  const fake =
    options['fake-target'] !== undefined ? createFakeS3Target(options['fake-target']) : null
  let targets
  let blocked = []
  if (fake) targets = [{ name: `fake:${fake.root}`, config: fake.config }]
  else {
    const originPlan = await planReleaseUploadOrigins({
      allowMirrorOnly: options.upload ? allowSkipped : true
    })
    targets = originPlan.reachable
    blocked = originPlan.blocked
    for (const origin of blocked) {
      log(`WARNING origin ${origin.name} is unreachable and is skipped (${origin.reason})`)
    }
  }
  const skipped = blocked.map((origin) => origin.name)
  const transports = new Map()
  const transportFor = (target) => {
    if (fake) return fake.transport
    if (!transports.has(target.name)) {
      transports.set(target.name, createReleaseUploadS3Transport({ config: target.config }))
    }
    return transports.get(target.name)
  }

  try {
    // 3. The stored candidate, checked against the record.
    const { candidate, missing, prefix, source } = await readLinuxCandidate({
      readText: readRemoteTextObject,
      releaseId,
      sourceCommit: record.sourceCommit,
      targets,
      transportFor
    })
    if (missing.length)
      log(`the candidate is not on ${missing.join(', ')} (read from ${source.name})`)
    const { acceptanceStatus, manifest } = buildLinuxPublicManifest({
      candidate,
      record,
      recordCommit
    })

    // 4. The AppImage bytes, downloaded and hashed against release.json.
    const workDir = resolve(
      options['work-dir'] ?? join(repoRoot, 'apps', 'desktop', 'release', 'linux-public', releaseId)
    )
    const appImage = await fetchLinuxCandidateAppImage({
      candidate,
      prefix,
      source,
      transport: transportFor(source),
      workDir
    })
    log(
      `${appImage.reused ? 'reusing' : 'downloaded'} ${appImage.path} (sha256 matches release.json)`
    )

    const plan = await planLinuxPublicRelease({
      acceptanceStatus,
      appImagePath: appImage.path,
      manifest
    })
    for (const line of formatLinuxPublicPlan({ plan, prefix, recordCommit, source, targets }))
      log(line)
    // Printed only once every check of the chosen mode has passed.
    const printJson = () => {
      if (options.json) process.stdout.write(plan.manifestText)
    }

    if (options.verify) {
      const checks = await verifyLinuxPublicRelease({
        plan,
        readText: readRemoteTextObject,
        targets,
        transportFor
      })
      for (const check of checks) log(`verify [${check.target}] ${check.objectKey}: ${check.state}`)
      log(
        summarizeLinuxPublicVerify({
          allowSkipped,
          checks,
          skipped,
          verified: targets.map((target) => target.name)
        })
      )
      printJson()
      return
    }

    if (!fake && !options.upload) {
      // 5. Every public key on every reachable origin; nothing is written.
      const states = await preflightLinuxPublicRelease({ plan, targets, transportFor })
      for (const state of states) log(`now [${state.target}] ${state.objectKey}: ${state.state}`)
      const symDryRun = await inspectStoredSymbolsForDryRun({
        platform: 'linux',
        version: manifest.bundleVersion,
        releaseId,
        sourceCommit: record.sourceCommit,
        artifactSha256: manifest.sha256,
        targets: [source],
        transportFor
      })
      log(symDryRun.summary)
      log(
        `DRY RUN: nothing was written${skipped.length ? `; NOT checked on ${skipped.join(', ')} (unreachable)` : ''}. The owner publishes with --upload --confirm-release-id ${releaseId}`
      )
      printJson()
      return
    }

    // A fake target, or OWNER ONLY from here (--upload). For 0.39.12+ builds,
    // verify stored private symbols match the candidate AppImage's SHA-256
    // before the first write (runs on both --fake-target and --upload; never
    // skippable, and runs natively on the release Mac without unpacking).
    if (releaseRequiresStoredSymbols(manifest.bundleVersion)) {
      const symCheck = await assertStoredSymbolsForPublish({
        platform: 'linux',
        version: manifest.bundleVersion,
        releaseId,
        sourceCommit: record.sourceCommit,
        artifactSha256: manifest.sha256,
        targets: [source],
        transportFor
      })
      log(
        `verified stored private symbols on ${source.name} (${symCheck.prefix}, AppImage sha256 matches)`
      )
    }
    await publishLinuxPublicRelease({
      onPublished: ({ target, artifact, result }) =>
        log(`[${target}] ${result.action} ${artifact.objectKey} ${artifact.sizeBytes} bytes`),
      plan,
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    if (fake) {
      log(`FAKE TARGET: published into ${fake.root} (nothing left this machine)`)
    } else {
      if (skipped.length) {
        log(
          `WARNING published WITHOUT ${skipped.join(', ')}. Run the same command again once it answers: identical objects are reused.`
        )
      }
      log(
        `PASS: ${releaseId} on ${targets.map((target) => target.name).join(', ')}, every object read back. Next: the download settings (gpui.md, Linux Beta (from 0.39.2), step 4).`
      )
    }
    printJson()
  } finally {
    for (const transport of transports.values()) transport.close()
  }
}

main().catch((error) => {
  console.error(
    `[release:publish:gpui:linux-download] FAIL (${error instanceof Error ? error.message : error})`
  )
  process.exitCode = 1
})
