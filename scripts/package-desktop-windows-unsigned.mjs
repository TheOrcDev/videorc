#!/usr/bin/env node
// Windows gaps B2/B3: selects the Windows Electron unsigned package script by
// version, as `dist-desktop-macos-release.mjs` does for macOS. At or above
// `WINDOWS_BRIDGE_FLOOR_VERSION` the package is the GPUI bridge
// (`package:windows:unsigned:bridge`, the marker in `resources\`), and the
// live GPUI feed's `latest.yml` must be strictly below the version first (the
// version rule, `gpui-bridge-version.mjs`). Below the floor, and while no
// floor is set (today), it is the ordinary `package:windows:unsigned` and the
// GPUI feed is never read.
//
// `--dry-run` prints the choice and the feed check and builds nothing.
// `--version <x.y.z>` and `--floor <x.y.z>` stand in for the package version
// and the floor in a dry run only, to show what a bridge release would do.

import { spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  WINDOWS_BRIDGE_FLOOR_VERSION,
  evaluateWindowsBridgeFeedPreflight,
  windowsDesktopPackageScript
} from './lib/gpui-bridge-version.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const argv = process.argv.slice(2)
const dryRun = argv.includes('--dry-run')
const flag = (name) => {
  const at = argv.indexOf(name)
  return at >= 0 ? argv[at + 1] : undefined
}
if (!dryRun && (flag('--version') !== undefined || flag('--floor') !== undefined)) {
  throw new Error('--version and --floor are for --dry-run only.')
}

const desktopPackage = JSON.parse(
  readFileSync(join(repoRoot, 'apps', 'desktop', 'package.json'), 'utf8')
)
const version = flag('--version') ?? desktopPackage.version
const floor = flag('--floor') ?? WINDOWS_BRIDGE_FLOOR_VERSION
const script = windowsDesktopPackageScript(version, floor)
const tag = 'package-desktop-windows-unsigned'
console.log(`${tag}: version ${version}, Windows bridge floor ${floor ?? 'not set'} -> ${script}`)

const feed = await evaluateWindowsBridgeFeedPreflight({ version, floorVersion: floor })
if (feed.note) console.log(`${tag}: GPUI feed: ${feed.note}`)
if (feed.liveGpuiVersion) {
  console.log(`${tag}: GPUI feed: ${feed.url} serves ${feed.liveGpuiVersion}`)
}
if (!feed.ok) {
  for (const problem of feed.problems) console.error(`${tag}: ${problem}`)
  process.exit(1)
}
if (dryRun) {
  console.log(`${tag}: dry run, would run: pnpm --filter @videorc/desktop ${script}`)
  process.exit(0)
}

// Plain `pnpm` through the shell on Windows, as smoke-windows-encoded-bridge.mjs
// does: the shell finds pnpm.cmd (npm, Corepack) or a standalone pnpm.exe. The
// arguments are fixed words, so the shell adds no quoting risk.
const result = spawnSync('pnpm', ['--filter', '@videorc/desktop', script], {
  cwd: repoRoot,
  stdio: 'inherit',
  shell: process.platform === 'win32'
})
if (result.error) {
  console.error(`${tag}: failed to run pnpm: ${result.error.message}`)
  process.exit(1)
}
process.exit(result.status ?? 1)
