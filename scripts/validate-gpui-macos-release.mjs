#!/usr/bin/env node
// `release:validate:macos --app gpui` (plan 260 S5.5): validates a GPUI release candidate.
// The Electron validator dispatches here and imports nothing of this: Electron's
// capture-decay (D3) gate lists every script it depends on as sensitive, and the GPUI
// packaging libraries must not become part of that list.
//
//   pnpm release:validate:macos -- --app gpui --version X.Y.Z [--bridge-version V]
//        [--feed-dir <dir feed:gpui wrote>] [<Videorc.app> <Videorc.dmg> ...]
//
// Nothing is published, signed or uploaded.
import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { loadChangelogEntries } from './lib/changelog.mjs'
import {
  checkGpuiFeedDir,
  gpuiMacosChangelogEntry,
  gpuiPackagedAppArgs,
  parseValidateArgs
} from './lib/gpui-release-validation.mjs'
import {
  artifactKindFromPath,
  formatArtifactPath,
  formatReleaseArtifactValidationReport,
  sanitizeReleaseValidationOutput
} from './lib/macos-release-artifact-validation.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

async function main() {
  const options = parseValidateArgs(process.argv.slice(2))
  if (options.app !== 'gpui') throw new Error('this script validates --app gpui')
  if (process.platform !== 'darwin') {
    throw new Error('macOS release artifact validation must run on macOS.')
  }
  process.exit((await validateGpuiRelease(options)) ? 0 : 1)
}

// The release being validated is `--version` (V-prime), so its changelog entry is
// looked up by that version, not by Electron's release manifest, and must list
// `macos` (a Linux-only `-alpha.1` entry at the same version does not count). Fail closed;
// VIDEORC_RELEASE_SKIP_CHANGELOG=1 downgrades a missing entry to a warning, as
// Electron's gate does.
async function validateChangelogGate(version) {
  const skip = ['1', 'true', 'yes', 'on'].includes(
    process.env.VIDEORC_RELEASE_SKIP_CHANGELOG?.trim().toLowerCase() ?? ''
  )
  const fail = (message) => {
    if (!skip) {
      console.error('macos-release-artifact: FAIL changelog')
      console.error(`[fail] ${message}`)
      return false
    }
    console.warn(`[warn] ${message} (VIDEORC_RELEASE_SKIP_CHANGELOG set)`)
    return true
  }
  let entries
  try {
    entries = await loadChangelogEntries(join(repoRoot, 'changelog'))
  } catch (error) {
    return fail(`changelog entries failed validation: ${error.message}`)
  }
  const { entry, problem } = gpuiMacosChangelogEntry(entries, version)
  if (entry) {
    console.log(`[ok] changelog entry ${entry.version} (${entry.title}) lists macos`)
    return true
  }
  return fail(`${problem}, or set VIDEORC_RELEASE_SKIP_CHANGELOG=1`)
}

// The app and the DMG are checked by `check-gpui-packaged-app --release --notarized`;
// the update pair `feed:gpui` wrote by `checkGpuiFeedDir`.
async function validateGpuiRelease(options) {
  if (!(await validateChangelogGate(options.version))) {
    return false
  }
  let allPassed = true
  for (const path of options.paths.map((entry) => resolve(entry))) {
    allPassed = validateGpuiArtifact(path, options) && allPassed
  }
  if (options.feedDir) {
    allPassed = (await validateGpuiFeed(resolve(options.feedDir), options)) && allPassed
  }
  return allPassed
}

function validateGpuiArtifact(artifactPath, options) {
  const artifactLabel = formatArtifactPath(artifactPath, context())
  if (!existsSync(artifactPath)) {
    console.error(`macos-release-artifact: FAIL ${artifactLabel}`)
    console.error('[fail] artifact exists')
    return false
  }
  const artifactKind = artifactKindFromPath(artifactPath)
  if (!artifactKind) {
    console.error(`macos-release-artifact: FAIL ${artifactLabel}`)
    console.error('[fail] unsupported artifact type; expected .app or .dmg')
    return false
  }
  const args = gpuiPackagedAppArgs({
    path: artifactPath,
    version: options.version,
    bridgeVersion: options.bridgeVersion
  })
  const result = spawnSync(
    process.execPath,
    [join(repoRoot, 'scripts', 'check-gpui-packaged-app.mjs'), ...args],
    {
      encoding: 'utf8'
    }
  )
  const output = sanitizeReleaseValidationOutput(
    [result.stdout, result.stderr].filter(Boolean).join('\n'),
    context()
  )
  const sizeFlag = artifactKind === 'dmg' ? '--package' : '--dir'
  const sizeResult = spawnSync(
    process.execPath,
    [
      join(repoRoot, 'scripts', 'check-gpui-package-size.mjs'),
      '--platform',
      'macos',
      sizeFlag,
      artifactPath
    ],
    {
      encoding: 'utf8'
    }
  )
  const sizeOutput = sanitizeReleaseValidationOutput(
    [sizeResult.stdout, sizeResult.stderr].filter(Boolean).join('\n'),
    context()
  )
  return reportGpui(artifactLabel, [
    {
      label: `check:gpui-packaged-app ${args.slice(2).join(' ')}`,
      ok: result.status === 0,
      output
    },
    {
      label: `check:package-size --platform macos ${sizeFlag}`,
      ok: sizeResult.status === 0,
      output: sizeOutput
    }
  ])
}

async function validateGpuiFeed(feedDir, options) {
  const { problems, feed } = await checkGpuiFeedDir({
    dir: feedDir,
    version: options.version,
    bridgeVersion: options.bridgeVersion
  })
  const label = formatArtifactPath(feedDir, context())
  return reportGpui(label, [
    {
      label: `update feed ${feed ? `${feed.file.name} (${feed.version})` : 'latest-mac.yml'}`,
      ok: problems.length === 0,
      output: sanitizeReleaseValidationOutput(problems.join('\n'), context())
    }
  ])
}

function reportGpui(artifactLabel, results) {
  const report = formatReleaseArtifactValidationReport({ artifactLabel, results })
  if (results.every((result) => result.ok)) {
    console.log(report)
    return true
  }
  console.error(report)
  return false
}

function context() {
  return { repoRoot, homeDir: homedir() }
}

main().catch((error) => {
  console.error(`macos-release-artifact: FAIL (${error?.message ?? 'unexpected error'})`)
  process.exit(1)
})
