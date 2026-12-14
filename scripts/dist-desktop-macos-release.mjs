#!/usr/bin/env node
// Plan 262 B3: selects the macOS Electron release script by version so every
// release from 0.39.0 on builds the GPUI bridge (`dist:release:bridge`) while
// any pre-0.39.0 hotfix (e.g. 0.38.5) keeps plain `dist:release`. Both scripts
// sign, notarize, and run `apps/desktop/scripts/staple-dmg.mjs`.

import { spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { macosDesktopReleaseScript } from './lib/gpui-bridge-version.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const desktopPackage = JSON.parse(
  readFileSync(join(repoRoot, 'apps', 'desktop', 'package.json'), 'utf8')
)
const script = macosDesktopReleaseScript(desktopPackage.version)
const pnpmCommand = process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm'
const result = spawnSync(pnpmCommand, ['--filter', '@videorc/desktop', script], {
  cwd: repoRoot,
  stdio: 'inherit'
})

if (result.error) {
  console.error(`dist-desktop-macos-release: failed to run pnpm: ${result.error.message}`)
  process.exit(1)
}
process.exit(result.status ?? 1)
