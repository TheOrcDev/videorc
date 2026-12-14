#!/usr/bin/env node
// Fails when a Mach-O needs a newer macOS than Videorc says it runs on
// (`lib/macos-minos.mjs` explains why).
//
//   node scripts/check-macos-minos.mjs --print-target
//       prints the deployment target the native builds compile for
//   node scripts/check-macos-minos.mjs [--floor X.Y] FILE...
//       checks binaries, dylibs or static archives against X.Y (default the
//       deployment target); the ffmpeg, OpenSSL and libsrt builds run this
//   node scripts/check-macos-minos.mjs --app Videorc.app
//       checks every Mach-O in a bundle against its bundle's
//       LSMinimumSystemVersion (nested bundles against their own)

import { spawnSync } from 'node:child_process'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

import {
  MACOS_MINIMUM_SYSTEM_VERSION,
  minosFromOtool,
  minosProblems,
  minosSummary,
  scanBundleMinos
} from './lib/macos-minos.mjs'

function run(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 })
  if (result.status !== 0) {
    // A spawn failure (no otool, say) has a null status and only `error`.
    const why = [result.error?.message, (result.stderr ?? '').trim()].filter(Boolean).join('; ')
    throw new Error(`${command} ${args.join(' ')} failed: ${why || `exit ${result.status}`}`)
  }
  return result.stdout
}

/** `otool -arch all -l` for a file. */
export function readOtool(file) {
  return run('/usr/bin/otool', ['-arch', 'all', '-l', file])
}

/** A plist's LSMinimumSystemVersion, or null. */
export function readMinimum(plist) {
  const result = spawnSync(
    '/usr/bin/plutil',
    ['-extract', 'LSMinimumSystemVersion', 'raw', '-o', '-', plist],
    { encoding: 'utf8' }
  )
  return result.status === 0 ? result.stdout.trim() : null
}

/** Objects for an `.app` bundle scan. */
export function scanApp(appPath) {
  return scanBundleMinos(appPath, { readOtool, readMinimum })
}

function main(argv) {
  const files = []
  let floor = MACOS_MINIMUM_SYSTEM_VERSION
  let app = null
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--print-target') {
      console.log(MACOS_MINIMUM_SYSTEM_VERSION)
      return
    }
    if (arg === '--floor' || arg === '--app') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      if (arg === '--floor') floor = argv[++index]
      else app = argv[++index]
    } else if (arg.startsWith('-')) {
      throw new Error(`unknown argument ${arg}`)
    } else {
      files.push(arg)
    }
  }
  if (!app && files.length === 0) throw new Error('give --app <bundle> or one or more files')

  const objects = app
    ? scanApp(path.resolve(app))
    : files.map((file) => ({ label: file, floor, slices: minosFromOtool(readOtool(file)) }))
  if (app && objects.length === 0) throw new Error(`no Mach-O files under ${app}`)
  for (const [label, minos] of Object.entries(minosSummary(objects))) {
    console.log(`check-macos-minos: ${label}: minos ${minos}`)
  }
  const problems = minosProblems(objects)
  for (const problem of problems) console.error(`check-macos-minos: ${problem}`)
  if (problems.length > 0) {
    process.exitCode = 1
    return
  }
  console.log(`check-macos-minos: OK (${objects.length} objects)`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  try {
    main(process.argv.slice(2))
  } catch (error) {
    console.error(`check-macos-minos: ${error instanceof Error ? error.message : error}`)
    process.exitCode = 1
  }
}
