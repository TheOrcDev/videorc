#!/usr/bin/env node
// Plan 260 S5.1a: signs a GPUI Videorc.app (`pnpm package:gpui:macos`) the
// way the Electron build is signed (`sign-macos-local-app.mjs`, plan 214
// P0a): inside out, never --deep, the hardened runtime everywhere.
//
//   pnpm sign:gpui:macos:local [-- --app <Videorc.app>] [--identity <name|hash>]
//
// 1. every nested code object (the backend and the bridge beside the app,
//    FFmpeg in Resources, anything else Electron's walk finds) with the
//    inherit plist: the five keys and nothing more;
// 2. the Videorc Camera extension with its own two keys, when the app
//    profile (VIDEORC_MACOS_PROFILE_APP) is set and a real identity signs;
// 3. the app last, with the app plist (plus the restricted
//    system-extension key and the app group only with the profile).
//
// The identity defaults to ad hoc (`-`): a local build that launches, never
// signed as anyone. Signing with the Developer ID, notarising and stapling
// are the owner's release steps and are not run here.

import { spawnSync } from 'node:child_process'
import { existsSync, lstatSync, readdirSync, readFileSync, readlinkSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  collectNestedCodePaths,
  embedCameraExtension,
  isMachOFile,
  localSignPlan
} from './lib/camera-extension-packaging.mjs'
import { EXECUTABLE } from './lib/gpui-macos-bundle.mjs'
import {
  GPUI_APP_ENTITLEMENTS_PATH,
  GPUI_GENERATED_APP_ENTITLEMENTS_PATH,
  GPUI_INHERIT_ENTITLEMENTS_PATH,
  MACOS_HELPERS,
  gpuiLayoutProblems,
  gpuiNestedCodePaths,
  signingIdentity
} from './lib/gpui-macos-package.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const log = (line) => console.log(`[sign-gpui-macos] ${line}`)

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--app' || arg === '--identity') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++index]
    } else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

function run(command, args, { capture = false } = {}) {
  const result = spawnSync(command, args, {
    cwd: root,
    encoding: 'utf8',
    stdio: capture ? 'pipe' : 'inherit'
  })
  if (result.status !== 0) {
    const output = [result.stdout, result.stderr].filter(Boolean).join('\n').trim()
    throw new Error(`${command} ${args.join(' ')} failed${output ? `:\n${output}` : ''}`)
  }
  return result
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log('pnpm sign:gpui:macos:local [-- --app <Videorc.app>] [--identity <name|hash>]')
    return
  }
  if (process.platform !== 'darwin') throw new Error('signing runs on macOS')
  const appPath = path.resolve(
    options.app ?? path.join(root, 'target/gpui-package/macos/Videorc.app')
  )
  const layout = gpuiLayoutProblems(appPath, {
    exists: existsSync,
    lstat: lstatSync,
    readlink: readlinkSync
  })
  if (layout.length > 0) throw new Error(`not a GPUI Videorc.app:\n- ${layout.join('\n- ')}`)

  const identity = signingIdentity(options.identity)
  const adhoc = identity === '-'
  const infoPlist = path.join(appPath, 'Contents/Info.plist')
  const read = (key) =>
    run('/usr/bin/plutil', ['-extract', key, 'raw', '-o', '-', infoPlist], {
      capture: true
    }).stdout.trim()
  const version = read('CFBundleShortVersionString')

  // The extension needs the profile and a real identity; ad hoc never embeds it.
  const camera = await embedCameraExtension({
    appPath,
    repoRoot: root,
    env: process.env,
    version,
    buildVersion: read('CFBundleVersion'),
    identity: adhoc ? null : identity,
    unsignedReason: adhoc
      ? 'ad hoc signing (the extension needs the Developer ID and its profile)'
      : null,
    log,
    baseEntitlementsPath: GPUI_APP_ENTITLEMENTS_PATH,
    generatedEntitlementsPath: GPUI_GENERATED_APP_ENTITLEMENTS_PATH
  })

  const helpersPresent = MACOS_HELPERS.map((helper) => helper.name).filter((name) => {
    const file = path.join(appPath, 'Contents/MacOS', name)
    return existsSync(file) && isMachOFile(file)
  })
  const strays = readdirSync(path.join(appPath, 'Contents/MacOS')).filter(
    (name) => name !== EXECUTABLE && !helpersPresent.includes(name)
  )
  if (strays.length > 0) throw new Error(`unexpected files in Contents/MacOS: ${strays.join(', ')}`)

  const nested = gpuiNestedCodePaths({
    appPath,
    walked: collectNestedCodePaths(appPath),
    helpersPresent
  })
  const plan = localSignPlan({
    appPath,
    identity,
    nestedCodePaths: nested,
    appEntitlementsPath: camera.appEntitlementsPath ?? path.join(root, GPUI_APP_ENTITLEMENTS_PATH),
    inheritEntitlementsPath: path.join(root, GPUI_INHERIT_ENTITLEMENTS_PATH),
    extensionPath: camera.embedded ? camera.extensionPath : null,
    extensionEntitlementsPath: camera.embedded ? camera.extensionEntitlementsPath : null
  })
  log(`signing ${plan.length} code objects inside out ${adhoc ? 'ad hoc' : `as ${identity}`}`)
  for (const step of plan) run('/usr/bin/codesign', step.args, { capture: true })
  run('/usr/bin/codesign', ['--verify', '--deep', '--strict', '--verbose=2', appPath], {
    capture: true
  })
  // The app plist the main executable got, for the record.
  const appPlist = readFileSync(
    camera.appEntitlementsPath ?? path.join(root, GPUI_APP_ENTITLEMENTS_PATH),
    'utf8'
  )
  log(
    `signed ${appPath}${camera.embedded ? ' with the Videorc Camera extension' : ' (no Videorc Camera extension)'}`
  )
  log(
    `app entitlements: ${(appPlist.match(/<key>[^<]+<\/key>/g) ?? []).map((key) => key.slice(5, -6)).join(', ')}`
  )
  log('check it: pnpm check:gpui-packaged-app -- --app <Videorc.app>')
}

main().catch((error) => {
  console.error(`[sign-gpui-macos] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
})
