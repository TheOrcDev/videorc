#!/usr/bin/env node
// Plan 260 S5.1a: the GPUI equivalent of `check-packaged-app.mjs`. Reads a
// packaged GPUI Videorc.app (or the one inside a DMG) back and fails unless:
// - the layout is whole: the app, the backend beside it, the bundled assets,
//   and the Electron-era MCP bridge link (`Contents/Resources/videorc-mcp ->
//   ../MacOS/videorc-mcp`) whenever `videorc-mcp` is present (and required with
//   `--release`);
// - Info.plist names the app, its version, the permission words and the
//   videorc:// scheme;
// - every code object has one architecture set;
// - every Mach-O needs no newer macOS than its bundle's LSMinimumSystemVersion
//   (`lib/macos-minos.mjs`; 0.38.4 shipped an ffmpeg with minos 26.0);
// - the bundle is signed (or --allow-unsigned): every code object signed by
//   one identity with the hardened runtime, and `codesign --verify --deep
//   --strict` passes;
// - entitlements: the app plist's keys on the main executable only (the
//   restricted camera keys only with the embedded profile), exactly the
//   inherit plist's keys on every helper;
// - an embedded Videorc Camera extension has the P0a shape (Electron's own
//   check, `camera-extension-bundle-check.mjs`);
// - with --release (review I8): no GPUI runtime_shaders development build,
//   and every code object signed by the Developer ID of the expected team
//   (the camera extension's teamId): ad hoc, another identity or team, or
//   --allow-unsigned fail it;
// - with --notarized (implies --release): Gatekeeper accepts the app (and a
//   given DMG) as notarised Developer ID code and each staple validates;
// - with --bridge-version X.Y.Z (the bridge release, plan 260 S5.5): the
//   bundle's version is a plain x.y.z above the bridge build's, or the bridge
//   would never be offered it (`lib/gpui-bridge-version.mjs`).
//
//   pnpm check:gpui-packaged-app [-- --app <Videorc.app|.dmg>] [--version X.Y.Z]
//                                  [--allow-unsigned] [--release] [--notarized]
//                                  [--bridge-version X.Y.Z]
//
// On Linux the same command checks the Linux package (the AppImage or its
// AppDir): `check-gpui-packaged-app-linux.mjs`, plan 260 S5.1c. On Windows, or
// with --windows on any OS, it checks the GPUI Windows package folder (every
// PE signed, the bundled FFmpeg present, the version):
// `check-gpui-packaged-app-windows.mjs`, gaps B6.

import { spawnSync } from 'node:child_process'
import { existsSync, lstatSync, mkdtempSync, readFileSync, readlinkSync, rmSync } from 'node:fs'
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
import { scanApp } from './check-macos-minos.mjs'
import { bridgeHandoffProblems } from './lib/gpui-bridge-version.mjs'
import { APP_NAME, BACKEND, EXECUTABLE } from './lib/gpui-macos-bundle.mjs'
import {
  GPUI_APP_ENTITLEMENTS_PATH,
  GPUI_INHERIT_ENTITLEMENTS_PATH,
  RUNTIME_SHADER_MARKER,
  entitlementProblems,
  gatekeeperFromSpctl,
  gpuiCodeTargets,
  gpuiLayoutProblems,
  infoPlistProblems,
  notarizationProblems,
  releaseSignatureProblems,
  runtimeShaderProblems,
  signatureFromDisplay,
  signatureProblems
} from './lib/gpui-macos-package.mjs'
import { minosProblems, minosSummary } from './lib/macos-minos.mjs'
import { findEmbeddedProfiles } from './lib/macos-release-artifact-validation.mjs'
import { inspectBundledOauthBinary, stripBundledOauthEnv } from './lib/release-bundled-oauth.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

function parseArgs(argv) {
  const options = { allowUnsigned: false, release: false, notarized: false }
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--app' || arg === '--version') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++index]
    } else if (arg === '--bridge-version') {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options.bridgeVersion = argv[++index]
    } else if (arg === '--allow-unsigned') options.allowUnsigned = true
    else if (arg === '--release') options.release = true
    else if (arg === '--notarized') {
      options.notarized = true
      options.release = true
    } else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

function read(command, args) {
  const result = spawnSync(command, args, {
    encoding: 'utf8',
    env: stripBundledOauthEnv(process.env),
    maxBuffer: 64 * 1024 * 1024
  })
  return {
    status: result.status ?? 1,
    text: `${result.stdout ?? ''}\n${result.stderr ?? ''}`,
    stdout: result.stdout ?? ''
  }
}

const plistKeys = (file) => entitlementKeysFromPlistXml(readFileSync(file, 'utf8'))

function check(appPath, options) {
  const baseLayout = gpuiLayoutProblems(appPath, {
    exists: existsSync,
    lstat: lstatSync,
    readlink: readlinkSync
  })
  const problems = [
    ...gpuiLayoutProblems(appPath, {
      exists: existsSync,
      lstat: lstatSync,
      readlink: readlinkSync,
      release: options.release
    })
  ]
  if (baseLayout.length > 0) return { problems, report: { app: appPath } }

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
  if (options.bridgeVersion !== undefined)
    problems.push(
      ...bridgeHandoffProblems({
        bridgeVersion: options.bridgeVersion,
        gpuiVersion: info.CFBundleShortVersionString
      })
    )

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

  const minosObjects = scanApp(appPath)
  problems.push(...minosProblems(minosObjects))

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
  const identifiers = loadCameraExtensionIdentifiers(root)
  problems.push(
    ...signatureProblems({
      signatures,
      verifyOk: verify.status === 0,
      // A release never allows an unsigned bundle (review I8).
      allowUnsigned: options.allowUnsigned && !options.release
    })
  )
  if (options.release)
    problems.push(
      ...releaseSignatureProblems({
        signatures,
        allowUnsigned: options.allowUnsigned,
        expectedTeamId: identifiers.teamId
      })
    )
  if (options.notarized) {
    const assess = (label, args) => {
      const shown = read('/usr/sbin/spctl', ['--assess', ...args, '--verbose'])
      return { label, gatekeeper: gatekeeperFromSpctl(shown.text, { exitCode: shown.status }) }
    }
    const staple = (label, file) => ({
      label,
      ok: read('/usr/bin/xcrun', ['stapler', 'validate', file]).status === 0
    })
    const assessments = [assess('the app', ['--type', 'execute', appPath])]
    const staples = [staple('the app', appPath)]
    if (options.dmg) {
      assessments.push(
        assess('the DMG', ['--type', 'open', '--context', 'context:primary-signature', options.dmg])
      )
      staples.push(staple('the DMG', options.dmg))
    }
    problems.push(...notarizationProblems({ assessments, staples }))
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

  let bundledOauth = null
  if (options.release) {
    const backendPath = path.join(appPath, 'Contents/MacOS', BACKEND)
    const oauth = inspectBundledOauthBinary({
      binary: existsSync(backendPath) ? readFileSync(backendPath) : null,
      binaryLabel: `Contents/MacOS/${BACKEND}`,
      env: process.env
    })
    problems.push(...oauth.problems)
    bundledOauth = oauth.summary
  }

  const executableSigned = signed.filter((entry) => entry.role !== 'library')
  return {
    problems,
    report: {
      app: appPath,
      version: info.CFBundleShortVersionString,
      arch: [...new Set(archs.values())].join(' / '),
      minimumSystemVersion: info.LSMinimumSystemVersion ?? null,
      minos: minosSummary(minosObjects),
      signature:
        signed.length === 0
          ? 'unsigned'
          : signed[0].signature.adhoc
            ? 'ad hoc'
            : signed[0].signature.authority,
      teamId: signed[0]?.signature.teamId ?? null,
      hardenedRuntime:
        executableSigned.length > 0 && executableSigned.every((entry) => entry.signature.runtime),
      codeObjects: targets.map((target) => target.label),
      cameraExtension: describeCameraExtensionLayout(layout, appSignature, identifiers),
      build: carriesShaderSource ? 'development (runtime_shaders)' : 'precompiled shaders',
      ...(bundledOauth ? { bundledOauth } : {})
    }
  }
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm check:gpui-packaged-app [-- --app <Videorc.app|.dmg>] [--version X.Y.Z] [--allow-unsigned] [--release] [--notarized] [--bridge-version X.Y.Z]'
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
    const { problems, report } = check(appPath, {
      ...options,
      dmg: given.endsWith('.dmg') ? given : null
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

if (process.platform === 'win32' || process.argv.includes('--windows')) {
  const { run } = await import('./check-gpui-packaged-app-windows.mjs')
  run(process.argv.slice(2))
} else if (process.platform === 'linux') {
  await import('./check-gpui-packaged-app-linux.mjs')
} else {
  try {
    main()
  } catch (error) {
    console.error(`check:gpui-packaged-app: ${error instanceof Error ? error.message : error}`)
    process.exitCode = 1
  }
}
