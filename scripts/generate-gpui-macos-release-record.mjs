#!/usr/bin/env node
// generate-gpui-macos-release-record (plan 260 S5.5): the GPUI release's own record,
// `gpui-release.json`, for a candidate that passed `release:validate:macos --app gpui`.
// Electron's `release.json` (generate-macos-beta-manifest.mjs) is never touched and
// never written here. No uploading, publishing or signing: the validation runs first
// and nothing is written unless every check passes.
//
//   pnpm release:record:gpui:macos -- --app <Videorc.app> --dmg <Videorc-X.Y.Z-mac-arm64.dmg>
//        --feed-dir <dir feed:gpui wrote> --version X.Y.Z
//        [--bridge-version V --bridge-commit <40-hex sha>] [--gpui-commit <40-hex sha>]
//        [--out <dir>] [--force]
//
// `--gpui-commit` defaults to this checkout's HEAD; the bridge's commit is the one the
// Electron bridge build was cut at (the guide records two source commits).
import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, readFile, stat, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { sha256File } from './lib/beta-release-manifest.mjs'
import { loadCameraExtensionIdentifiers } from './lib/camera-extension-identifiers.mjs'
import {
  GPUI_RECORD_FILE,
  buildGpuiMacosReleaseRecord,
  parseRecordArgs
} from './lib/gpui-release-record.mjs'
import { parseGpuiMacFeed } from './lib/gpui-release-validation.mjs'
import { MACOS_FEED_FILE } from './lib/gpui-update-feed.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

async function main() {
  const options = parseRecordArgs(process.argv.slice(2))
  if (process.platform !== 'darwin') {
    throw new Error('the GPUI release record is made on macOS (it validates the signed app first).')
  }
  const app = resolve(options.app)
  const dmg = resolve(options.dmg)
  const feedDir = resolve(options.feedDir)

  const validation = spawnSync(
    process.execPath,
    [
      join(repoRoot, 'scripts', 'validate-macos-release-artifact.mjs'),
      '--app',
      'gpui',
      '--version',
      options.version,
      ...(options.bridgeVersion === undefined ? [] : ['--bridge-version', options.bridgeVersion]),
      '--feed-dir',
      feedDir,
      app,
      dmg
    ],
    { encoding: 'utf8' }
  )
  process.stdout.write(validation.stdout ?? '')
  process.stderr.write(validation.stderr ?? '')
  if (validation.status !== 0) {
    throw new Error(
      'the candidate did not pass release:validate:macos --app gpui; no record written'
    )
  }

  const feed = parseGpuiMacFeed(await readFile(join(feedDir, MACOS_FEED_FILE), 'utf8'))
  const record = buildGpuiMacosReleaseRecord({
    version: options.version,
    bridgeVersion: options.bridgeVersion,
    bridgeCommit: options.bridgeCommit,
    gpuiCommit: options.gpuiCommit ?? headCommit(),
    teamId: loadCameraExtensionIdentifiers(repoRoot).teamId,
    feed,
    feedSha256: await sha256File(join(feedDir, MACOS_FEED_FILE)),
    dmg: {
      filename: dmg.slice(dmg.lastIndexOf('/') + 1),
      sha256: await sha256File(dmg),
      sizeBytes: (await stat(dmg)).size
    }
  })

  const outDir = resolve(options.out ?? feedDir)
  const recordPath = join(outDir, GPUI_RECORD_FILE)
  if (existsSync(recordPath) && !options.force) {
    throw new Error(`${recordPath} exists; pass --force to replace it`)
  }
  await mkdir(outDir, { recursive: true })
  await writeFile(recordPath, `${JSON.stringify(record, null, 2)}\n`)
  console.log(`gpui-release-record: wrote ${recordPath}`)
  console.log(`gpui-release-record: ${record.version} ${record.dmg.filename} ${record.update.zip}`)
}

function headCommit() {
  const result = spawnSync('git', ['rev-parse', 'HEAD'], { cwd: repoRoot, encoding: 'utf8' })
  if (result.status !== 0) throw new Error('pass --gpui-commit: this is not a git checkout')
  return result.stdout.trim()
}

main().catch((error) => {
  console.error(`gpui-release-record: FAIL (${error?.message ?? 'unexpected error'})`)
  process.exit(1)
})
