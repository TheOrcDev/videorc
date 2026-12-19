#!/usr/bin/env node
// Gaps B6: `pnpm check:gpui-packaged-app` on Windows (or with --windows on any
// OS): checks a GPUI Windows package folder, the staged `win-unpacked` or an
// installed `%LOCALAPPDATA%\Programs\Videorc`. Fails unless every required
// file is there (the bundled FFmpeg included), the version matches, every PE
// passes the W199 import rules, and every PE is signed. The rules are in
// `lib/gpui-windows-package-check.mjs`.
//
//   pnpm check:gpui-packaged-app [-- --windows] [--app DIR] [--version X.Y.Z]
//                                  [--allow-unsigned] [--publisher NAME]
//
// --app             the folder (default target/gpui-package/windows/win-unpacked)
// --version         expected version (default apps/desktop/package.json's)
// --allow-unsigned  the unsigned staging or CI build: layout, FFmpeg, version
//                   and imports are still checked
// --publisher       the Authenticode signer every PE must have; required
//                   unless --allow-unsigned (Authenticode is read on Windows)
//
// Off Windows the signature check reads each file's embedded certificate
// table; Get-AuthenticodeSignature (Valid, timestamped, by --publisher) runs
// only on Windows.

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import { authenticodeStatuses, checkGpuiWindowsPackage } from './lib/gpui-windows-package-check.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

function parseArgs(argv) {
  const options = { allowUnsigned: false }
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--' || arg === '--windows') continue
    if (arg === '--app' || arg === '--version' || arg === '--publisher') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++index]
    } else if (arg === '--allow-unsigned') options.allowUnsigned = true
    else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

/**
 * The signature check a run uses when none is passed: Get-AuthenticodeSignature
 * on Windows, none elsewhere (the embedded certificate table is still read).
 */
export function defaultAuthenticode(platform = process.platform) {
  return platform === 'win32' ? authenticodeStatuses : undefined
}

function main(argv, authenticode) {
  const options = parseArgs(argv)
  if (options.help) {
    console.log(
      'pnpm check:gpui-packaged-app [-- --windows] [--app DIR] [--version X.Y.Z] [--allow-unsigned] [--publisher NAME]'
    )
    return
  }
  const app = path.resolve(
    options.app ?? path.join(root, 'target/gpui-package/windows/win-unpacked')
  )
  const version =
    options.version ??
    JSON.parse(fs.readFileSync(path.join(root, 'apps/desktop/package.json'), 'utf8')).version
  const { problems, report } = checkGpuiWindowsPackage(app, {
    version,
    allowUnsigned: options.allowUnsigned,
    publisher: options.publisher,
    authenticode
  })
  console.log(JSON.stringify(report, null, 2))
  if (problems.length > 0) {
    for (const problem of problems) console.error(`check:gpui-packaged-app: ${problem}`)
    process.exitCode = 1
    return
  }
  console.log(
    `check:gpui-packaged-app: OK (Windows, ${report.peFiles} PE files, ${report.signature})`
  )
}

/**
 * Runs the check and sets the exit code. `authenticode` replaces the OS
 * signature check; only the tests pass one (a stub, since their synthetic
 * PEs carry a certificate table Windows can't verify). There is no flag or
 * environment variable for it, so a release run always gets the default.
 */
export function run(argv, { authenticode = defaultAuthenticode() } = {}) {
  try {
    main(argv, authenticode)
  } catch (error) {
    console.error(`check:gpui-packaged-app: ${error instanceof Error ? error.message : error}`)
    process.exitCode = 1
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  run(process.argv.slice(2))
}
