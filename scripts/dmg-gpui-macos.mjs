#!/usr/bin/env node
// Plan 260 S5.1a: the GPUI Videorc.app in a DMG: the app and a link to
// /Applications on a compressed, read-only volume, as Electron's DMG holds.
//
//   pnpm dmg:gpui:macos [-- --app <Videorc.app>] [--out DIR]
//
// The DMG is not signed or notarised here; for a release the owner's steps
// sign and staple it after notarisation (Electron's `staple-dmg.mjs`).

import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import { APP_NAME } from './lib/gpui-macos-bundle.mjs'
import { dmgCreateArgs, dmgFileName } from './lib/gpui-macos-package.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const log = (line) => console.log(`[dmg-gpui-macos] ${line}`)

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--app' || arg === '--out') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++index]
    } else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

function capture(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf8' })
  if (result.status !== 0)
    throw new Error(
      `${command} ${args.join(' ')} failed: ${(result.stderr || result.stdout).trim()}`
    )
  return result.stdout.trim()
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log('pnpm dmg:gpui:macos [-- --app <Videorc.app>] [--out DIR]')
    return
  }
  if (process.platform !== 'darwin') throw new Error('a DMG is made on macOS')
  const appPath = path.resolve(
    options.app ?? path.join(root, 'target/gpui-package/macos/Videorc.app')
  )
  if (!existsSync(path.join(appPath, 'Contents/Info.plist')))
    throw new Error(`no app at ${appPath}`)
  const out = path.resolve(options.out ?? path.dirname(appPath))
  const version = capture('/usr/bin/plutil', [
    '-extract',
    'CFBundleShortVersionString',
    'raw',
    '-o',
    '-',
    path.join(appPath, 'Contents/Info.plist')
  ])
  const arch = capture('/usr/bin/lipo', ['-archs', path.join(appPath, 'Contents/MacOS', APP_NAME)])
    .split(/\s+/)
    .join('-')
  const output = path.join(out, dmgFileName({ version, arch }))

  const staging = mkdtempSync(path.join(tmpdir(), 'videorc-gpui-dmg-'))
  try {
    // ditto keeps the bundle as signed: symlinks, modes and extended attributes.
    capture('/usr/bin/ditto', [appPath, path.join(staging, `${APP_NAME}.app`)])
    symlinkSync('/Applications', path.join(staging, 'Applications'))
    capture(
      '/usr/bin/hdiutil',
      dmgCreateArgs({ stagingDir: staging, volumeName: `${APP_NAME} ${version}`, output })
    )
  } finally {
    rmSync(staging, { recursive: true, force: true })
  }
  capture('/usr/bin/hdiutil', ['verify', output])
  log(`${output}`)
}

try {
  main()
} catch (error) {
  console.error(`[dmg-gpui-macos] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
