#!/usr/bin/env node
// Plan 260 S5.1a: the GPUI equivalent of `check-packaged-app.mjs`. Reads a
// packaged GPUI Videorc.app (or the one inside a DMG) back and fails unless:
// - the layout is whole: the app, the backend beside it, the bundled assets;
// - Info.plist names the app, its version, the permission words and the
//   videorc:// scheme;
// - every code object has one architecture set;
// - the bundle is signed (or --allow-unsigned): every code object signed by
//   one identity with the hardened runtime, and `codesign --verify --deep
//   --strict` passes;
// - entitlements: the app plist's keys on the main executable only (the
//   restricted camera keys only with the embedded profile), exactly the
//   inherit plist's keys on every helper;
// - an embedded Videorc Camera extension has the P0a shape (Electron's own
//   check, `camera-extension-bundle-check.mjs`);
// - with --release: no GPUI runtime_shaders development build, no
//   --allow-unsigned, no ad hoc signatures, Developer ID Application authority
//   matching the expected team id, and Gatekeeper + notarisation staple checks.
//
//   pnpm check:gpui-packaged-app [-- --app <Videorc.app|.dmg>] [--version X.Y.Z]
//                                  [--team-id <TEAM_ID>] [--allow-unsigned] [--release]

import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  appSignatureFromCodesignDisplay,
  cameraExtensionLayout,
  cameraExtensionLayoutProblems,
  cameraExtensionSignedShapeProblems,
  describeCameraExtensionLayout,
  isCameraExtensionEmbedded
} from './lib/camera-extension-bundle-check.mjs'
import {
  entitlementKeysFromPlistXml,
  loadCameraExtensionIdentifiers,
  restrictedCameraEntitlementKeys
} from './lib/camera-extension-identifiers.mjs'
import { APP_NAME, EXECUTABLE } from './lib/gpui-macos-bundle.mjs'
import {
  GPUI_APP_ENTITLEMENTS_PATH,
  GPUI_INHERIT_ENTITLEMENTS_PATH,
  RUNTIME_SHADER_MARKER,
  entitlementProblems,
  gpuiCodeTargets,
  gpuiLayoutProblems,
  infoPlistProblems,
  notarizationProblems,
  runtimeShaderProblems,
  signatureFromDisplay,
  signatureProblems
} from './lib/gpui-macos-package.mjs'
import { findEmbeddedProfiles } from './lib/macos-release-artifact-validation.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

function parseArgs(argv) {
  const options = { allowUnsigned: false, release: false }
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--app' || arg === '--version' || arg === '--team-id') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      const key = arg === '--team-id' ? 'teamId' : arg.slice(2)
      options[key] = argv[++index]
    } else if (arg === '--allow-unsigned') options.allowUnsigned = true
    else if (arg === '--release') options.release = true
    else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

function read(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 })
  return {
    status: result.status ?? 1,
    text: `${result.stdout ?? ''}\n${result.stderr ?? ''}`,
    stdout: result.stdout ?? ''
  }
}

const plistKeys = (file) => entitlementKeysFromPlistXml(readFileSync(file, 'utf8'))

function check(appPath, options, { dmgPath = null } = {}) {
  const problems = [...gpuiLayoutProblems(appPath, { exists: existsSync })]
  if (problems.length > 0) return { problems, report: { app: appPath } }

  const identifiers = loadCameraExtensionIdentifiers(root)
  const expectedTeamId = options.teamId ?? identifiers.teamId

  const info = JSON.parse(
    read('/usr/bin/plutil', [
      '-convert',
      'json',
      '-o',
      '-',
      path.join(appPath, 'Contents/Info.plist')
    ]).stdout
  )
  const version =
    options.version ??
    JSON.parse(readFileSync(path.join(root, 'apps/desktop/package.json'), 'utf8')).version
  problems.push(...infoPlistProblems(info, { version }))

  const targets = gpuiCodeTargets(appPath, { exists: existsSync })
  const fileOf = (target) =>
    target.role === 'app' ? path.join(appPath, 'Contents/MacOS', EXECUTABLE) : target.path
  const archs = new Map(
    targets.map((target) => [
      target.label,
      read('/usr/bin/lipo', ['-archs', fileOf(target)]).stdout.trim()
    ])
  )
  if (new Set(archs.values()).size !== 1)
    problems.push(
      `the code objects disagree on architecture: ${JSON.stringify(Object.fromEntries(archs))}`
    )

  const signatures = targets.map((target) => {
    const shown = read('/usr/bin/codesign', ['-dv', '--verbose=4', target.path])
    return { ...target, signature: signatureFromDisplay(shown.text, { exitCode: shown.status }) }
  })
  const verify = read('/usr/bin/codesign', [
    '--verify',
    '--deep',
    '--strict',
    '--verbose=2',
    appPath
  ])
  problems.push(
    ...signatureProblems({
      signatures,
      verifyOk: verify.status === 0,
      allowUnsigned: options.allowUnsigned,
      release: options.release,
      expectedTeamId
    })
  )

  let spctlOk = true
  let staplerOk = true
  if (options.release) {
    spctlOk =
      read('/usr/sbin/spctl', ['--assess', '--type', 'execute', '--verbose', appPath]).status === 0
    const appStapled = read('/usr/bin/xcrun', ['stapler', 'validate', appPath]).status === 0
    const dmgStapled = dmgPath
      ? read('/usr/bin/xcrun', ['stapler', 'validate', dmgPath]).status === 0
      : true
    staplerOk = appStapled && dmgStapled
    problems.push(
      ...notarizationProblems({
        release: true,
        spctlOk,
        staplerOk,
        targetLabel: dmgPath ? `${path.basename(dmgPath)} / ${APP_NAME}.app` : `${APP_NAME}.app`
      })
    )
  }

  const restrictedKeys = restrictedCameraEntitlementKeys(identifiers)
  const entitlementKeys = (file) =>
    entitlementKeysFromPlistXml(
      read('/usr/bin/codesign', ['-d', '--entitlements', ':-', file]).text
    )
  const signed = signatures.filter((entry) => entry.signature.signed)
  const entries = signed.map((entry) => ({
    label: entry.label,
    role: entry.role,
    keys: entitlementKeys(entry.path)
  }))
  const profileEmbedded = existsSync(path.join(appPath, 'Contents/embedded.provisionprofile'))
  if (signed.length > 0)
    problems.push(
      ...entitlementProblems({
        entries,
        appKeys: plistKeys(path.join(root, GPUI_APP_ENTITLEMENTS_PATH)),
        inheritKeys: plistKeys(path.join(root, GPUI_INHERIT_ENTITLEMENTS_PATH)),
        restrictedKeys,
        profileEmbedded
      })
    )

  const appShown = read('/usr/bin/codesign', ['-dv', '--verbose=4', appPath])
  const appSignature = appSignatureFromCodesignDisplay(appShown.text, { exitCode: appShown.status })
  const layout = cameraExtensionLayout(appPath, { identifiers, exists: existsSync })
  problems.push(...cameraExtensionLayoutProblems(layout, { identifiers, signature: appSignature }))
  if (isCameraExtensionEmbedded(layout)) {
    const packageType = read('/usr/bin/plutil', [
      '-extract',
      'CFBundlePackageType',
      'raw',
      '-o',
      '-',
      layout.paths.infoPlist
    ])
    problems.push(
      ...cameraExtensionSignedShapeProblems(
        {
          extensionEntitlementKeys: entitlementKeys(layout.paths.extension),
          extensionSignatureOk:
            read('/usr/bin/codesign', [
              '--verify',
              '--strict',
              '--verbose=2',
              layout.paths.extension
            ]).status === 0,
          packageType: packageType.status === 0 ? packageType.stdout.trim() : null,
          appEntitlementKeys: entries.find((entry) => entry.role === 'app')?.keys ?? [],
          nestedEntitlements: entries.filter((entry) => entry.role !== 'app'),
          embeddedProfiles: findEmbeddedProfiles(appPath)
        },
        { identifiers }
      )
    )
  }

  const carriesShaderSource =
    read('/usr/bin/grep', [
      '-a',
      '-c',
      '-F',
      RUNTIME_SHADER_MARKER,
      path.join(appPath, 'Contents/MacOS', EXECUTABLE)
    ]).stdout.trim() !== '0'
  problems.push(...runtimeShaderProblems({ carriesShaderSource, release: options.release }))

  return {
    problems,
    report: {
      app: appPath,
      version: info.CFBundleShortVersionString,
      arch: [...new Set(archs.values())].join(' / '),
      signature:
        signed.length === 0
          ? 'unsigned'
          : signed[0].signature.adhoc
            ? 'ad hoc'
            : signed[0].signature.authority,
      teamId: signed.length === 0 ? null : signed[0].signature.teamId,
      hardenedRuntime: signed.length > 0 && signed.every((entry) => entry.signature.runtime),
      ...(options.release ? { notarization: { gatekeeper: spctlOk, stapled: staplerOk } } : {}),
      codeObjects: targets.map((target) => target.label),
      cameraExtension: describeCameraExtensionLayout(layout, appSignature, identifiers),
      build: carriesShaderSource ? 'development (runtime_shaders)' : 'precompiled shaders'
    }
  }
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm check:gpui-packaged-app [-- --app <Videorc.app|.dmg>] [--version X.Y.Z] [--team-id <TEAM_ID>] [--allow-unsigned] [--release]'
    )
    return
  }
  if (process.platform !== 'darwin') throw new Error('the macOS package is checked on macOS')
  const given = path.resolve(
    options.app ?? path.join(root, 'target/gpui-package/macos/Videorc.app')
  )
  let mount = null
  let appPath = given
  if (given.endsWith('.dmg')) {
    mount = mkdtempSync(path.join(tmpdir(), 'videorc-gpui-check-'))
    const attach = read('/usr/bin/hdiutil', [
      'attach',
      '-nobrowse',
      '-readonly',
      '-mountpoint',
      mount,
      given
    ])
    if (attach.status !== 0) throw new Error(`could not mount ${given}: ${attach.text.trim()}`)
    appPath = path.join(mount, `${APP_NAME}.app`)
  }
  try {
    const { problems, report } = check(appPath, options, {
      dmgPath: given.endsWith('.dmg') ? given : null
    })
    console.log(JSON.stringify({ ...report, checked: given }, null, 2))
    if (problems.length > 0) {
      for (const problem of problems) console.error(`check:gpui-packaged-app: ${problem}`)
      process.exitCode = 1
      return
    }
    console.log(`check:gpui-packaged-app: OK (${report.signature}, ${report.build})`)
  } finally {
    if (mount) {
      read('/usr/bin/hdiutil', ['detach', mount, '-quiet'])
      rmSync(mount, { recursive: true, force: true })
    }
  }
}

try {
  main()
} catch (error) {
  console.error(`check:gpui-packaged-app: ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
