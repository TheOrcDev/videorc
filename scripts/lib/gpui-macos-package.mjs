// Plan 260 S5.1a: the GPUI app's macOS package past the unsigned bundle
// (`package-gpui-macos.mjs`): what is signed and how, the DMG, and the
// checks a packaged GPUI app must pass (`check-gpui-packaged-app.mjs`, the
// GPUI equivalent of `check-packaged-app.mjs`). Pure: the scripts take the
// readings (codesign, plutil, the files) and these decide.
//
// Signing mirrors Electron's (`sign-macos-local-app.mjs`, plan 214 P0a):
// inside out, never --deep, the hardened runtime on every code object, the
// five-key inherit plist on every helper, the app plist on the main
// executable only, and the Videorc Camera extension with its own two keys
// when the app profile is there. One difference: Electron keeps every helper
// in Contents/Resources and only its main executable in Contents/MacOS; the
// GPUI app keeps the backend and Connect an agent's bridge beside its main
// executable, where `main.rs` looks, so they are signed as helpers from there.

import path from 'node:path'

import { orderNestedCodePaths } from './camera-extension-packaging.mjs'
import {
  BACKEND,
  BRIDGE,
  BRIDGE_COMPAT_LINK,
  BUNDLE_ID,
  EXECUTABLE,
  URL_SCHEME,
  USAGE_DESCRIPTIONS
} from './gpui-macos-bundle.mjs'

/**
 * The GPUI app's own entitlements: Electron's less V8's JIT keys
 * (`apps/videorc/packaging/macos/`), and where the signer writes the app
 * plist it signs with (plus the camera keys with the profile).
 */
export const GPUI_APP_ENTITLEMENTS_PATH = 'apps/videorc/packaging/macos/entitlements.mac.plist'
export const GPUI_INHERIT_ENTITLEMENTS_PATH =
  'apps/videorc/packaging/macos/entitlements.mac.inherit.plist'
export const GPUI_GENERATED_APP_ENTITLEMENTS_PATH = 'target/gpui-package/entitlements.mac.app.plist'

/** The helpers beside the main executable: the backend is required, the bridge optional. */
export const MACOS_HELPERS = [
  { name: BACKEND, required: true },
  { name: BRIDGE, required: false }
]

/** The bundled FFmpeg (`Contents/Resources/ffmpeg`), optional in a local bundle. */
export const FFMPEG_TOOLS = ['ffmpeg/bin/ffmpeg', 'ffmpeg/bin/ffprobe']

/** The bundled SRT library (`Contents/Resources/libsrt`), optional in a local bundle. */
export const LIBSRT_LIBRARY = 'libsrt/lib/libsrt.dylib'

/**
 * Files optional in local dev bundles but required in a macOS `--release`
 * bundle (plan 262 B6). `Contents/MacOS/videorc-mcp` and its Electron-era
 * `Contents/Resources/videorc-mcp` symlink are checked by the bridge rule in
 * [`gpuiLayoutProblems`] so they are not duplicated here.
 */
export const RELEASE_REQUIRED_FILES = Object.freeze([
  { relative: path.join('Resources', 'ffmpeg', 'bin', 'ffmpeg'), what: 'bundled ffmpeg' },
  { relative: path.join('Resources', 'ffmpeg', 'bin', 'ffprobe'), what: 'bundled ffprobe' },
  { relative: path.join('Resources', 'libsrt', 'lib', 'libsrt.dylib'), what: 'bundled libsrt' }
])

/** Codesign's `flags=` bit for the hardened runtime. */
const RUNTIME_FLAG = 0x10000

/**
 * Every code object the check reads, with its role: the main executable
 * (`app`, read through the bundle), each helper and FFmpeg tool (`helper`),
 * and any bundled dynamic library (`library`) present. `exists` is injected.
 */
export function gpuiCodeTargets(appPath, { exists }) {
  const contents = path.join(appPath, 'Contents')
  const targets = [{ label: `Contents/MacOS/${EXECUTABLE}`, path: appPath, role: 'app' }]
  for (const helper of MACOS_HELPERS) {
    const file = path.join(contents, 'MacOS', helper.name)
    if (exists(file))
      targets.push({ label: `Contents/MacOS/${helper.name}`, path: file, role: 'helper' })
  }
  for (const tool of FFMPEG_TOOLS) {
    const file = path.join(contents, 'Resources', tool)
    if (exists(file))
      targets.push({ label: `Contents/Resources/${tool}`, path: file, role: 'helper' })
  }
  const libsrt = path.join(contents, 'Resources', ...LIBSRT_LIBRARY.split('/'))
  if (exists(libsrt)) {
    targets.push({ label: `Contents/Resources/${LIBSRT_LIBRARY}`, path: libsrt, role: 'library' })
  }
  return targets
}

function safeLstat(lstat, file) {
  try {
    return lstat(file)
  } catch {
    return null
  }
}

function safeReadlink(readlink, file) {
  try {
    return readlink(file)
  } catch {
    return null
  }
}

/**
 * Missing required files or broken bridge compatibility link, in words.
 * `exists`, `lstat`, and `readlink` are injected. When `release` is true,
 * `Contents/MacOS/videorc-mcp` (with its `Contents/Resources/videorc-mcp`
 * compatibility symlink for Electron-era MCP configs, plan 262), bundled
 * `ffmpeg`/`ffprobe`, and `libsrt.dylib` are required.
 */
export function gpuiLayoutProblems(appPath, { exists, lstat, readlink, release = false }) {
  const contents = path.join(appPath, 'Contents')
  const problems = []
  const required = [
    ['Info.plist', 'Info.plist'],
    [path.join('MacOS', EXECUTABLE), 'the app'],
    ...MACOS_HELPERS.filter((helper) => helper.required).map((helper) => [
      path.join('MacOS', helper.name),
      helper.name
    ]),
    [path.join('Resources', 'background-assets', 'bundled'), 'the bundled backgrounds']
  ]
  if (release) {
    for (const entry of RELEASE_REQUIRED_FILES) {
      required.push([entry.relative, entry.what])
    }
  }
  for (const [relative, what] of required) {
    if (!exists(path.join(contents, relative)))
      problems.push(`${what} is missing (Contents/${relative}).`)
  }

  const macosBridge = path.join(contents, ...BRIDGE_COMPAT_LINK.whenPresent.split('/'))
  const compatBridge = path.join(contents, ...BRIDGE_COMPAT_LINK.at.split('/'))
  const hasBridge = exists(macosBridge)
  if (release && !hasBridge) {
    problems.push(
      `${BRIDGE} is missing (Contents/${BRIDGE_COMPAT_LINK.whenPresent}): release bundles must ship it.`
    )
  }
  const compatStat = lstat ? safeLstat(lstat, compatBridge) : null
  if (hasBridge) {
    if (lstat) {
      if (!compatStat) {
        problems.push(
          `the Electron-era MCP bridge link is missing (Contents/${BRIDGE_COMPAT_LINK.at} -> ${BRIDGE_COMPAT_LINK.target}).`
        )
      } else if (!compatStat.isSymbolicLink()) {
        problems.push(
          `Contents/${BRIDGE_COMPAT_LINK.at} must be a relative symlink to ${BRIDGE_COMPAT_LINK.target}.`
        )
      } else if (readlink) {
        const target = safeReadlink(readlink, compatBridge)
        if (target !== BRIDGE_COMPAT_LINK.target) {
          problems.push(
            `Contents/${BRIDGE_COMPAT_LINK.at} points to ${JSON.stringify(target)}, expected ${JSON.stringify(BRIDGE_COMPAT_LINK.target)}.`
          )
        }
      }
    } else if (!exists(compatBridge)) {
      problems.push(
        `the Electron-era MCP bridge link is missing (Contents/${BRIDGE_COMPAT_LINK.at} -> ${BRIDGE_COMPAT_LINK.target}).`
      )
    }
  } else if (compatStat) {
    problems.push(
      `Contents/${BRIDGE_COMPAT_LINK.at} is present without Contents/${BRIDGE_COMPAT_LINK.whenPresent} (dangling link or stray file).`
    )
  }

  return problems
}

/**
 * The nested code to sign before the app, inside out: Electron's walk of
 * Contents (Resources, Frameworks, Library; never MacOS or the extension)
 * plus the helpers beside the main executable. Pure.
 */
export function gpuiNestedCodePaths({ appPath, walked, helpersPresent }) {
  const helpers = helpersPresent.map((name) => ({
    path: path.join(appPath, 'Contents', 'MacOS', name),
    kind: 'mach-o'
  }))
  return orderNestedCodePaths([...walked, ...helpers])
}

/** Ad hoc (`-`) unless an identity is named. The default never signs as anyone. */
export function signingIdentity(argument) {
  if (argument === undefined || argument === null || argument === '' || argument === '-') return '-'
  return String(argument)
}

/** The values Info.plist must hold, with what it holds instead. Pure. */
export function infoPlistProblems(values, { version }) {
  const problems = []
  const expect = (key, wanted) => {
    if (values?.[key] !== wanted)
      problems.push(
        `Info.plist ${key} is ${JSON.stringify(values?.[key])}, expected ${JSON.stringify(wanted)}.`
      )
  }
  expect('CFBundleIdentifier', BUNDLE_ID)
  expect('CFBundleExecutable', EXECUTABLE)
  expect('CFBundlePackageType', 'APPL')
  if (version) {
    expect('CFBundleShortVersionString', version)
    expect('CFBundleVersion', version)
  }
  for (const key of Object.keys(USAGE_DESCRIPTIONS)) {
    if (typeof values?.[key] !== 'string' || values[key].length === 0)
      problems.push(`Info.plist has no ${key}: the permission prompt would have no words.`)
  }
  const schemes = (values?.CFBundleURLTypes ?? []).flatMap((type) => type?.CFBundleURLSchemes ?? [])
  if (!schemes.includes(URL_SCHEME))
    problems.push(
      `Info.plist does not declare the ${URL_SCHEME}:// scheme (account sign-in links).`
    )
  return problems
}

/**
 * One code object's signature from `codesign -dv --verbose=4`: signed or
 * not, ad hoc or by whom, the hardened runtime. Pure.
 */
export function signatureFromDisplay(output, { exitCode = 0 } = {}) {
  const text = String(output ?? '')
  // The arm64 linker signs every binary ad hoc (`linker-signed`) so it can
  // run at all; that is no one's signature, and the bundle is still unsigned.
  if (
    exitCode !== 0 ||
    /code object is not signed at all/.test(text) ||
    /CodeDirectory[^\n]*flags=0x[0-9a-f]+\([^)]*linker-signed/i.test(text)
  ) {
    return { signed: false, adhoc: false, runtime: false, authority: null, teamId: null }
  }
  const flags = /flags=0x([0-9a-f]+)/i.exec(text)
  const authority = /^Authority=(.+)$/m.exec(text)?.[1]?.trim() ?? null
  const teamId = /^TeamIdentifier=(.+)$/m.exec(text)?.[1]?.trim() ?? null
  return {
    signed: true,
    adhoc: /Signature=adhoc/.test(text) || /flags=0x[0-9a-f]*\([^)]*adhoc/i.test(text),
    runtime: flags ? (Number.parseInt(flags[1], 16) & RUNTIME_FLAG) !== 0 : false,
    authority,
    teamId: teamId === 'not set' ? null : teamId
  }
}

/**
 * The signature problems of every code object. An unsigned bundle (the
 * local `package:gpui:macos` output) is one problem unless allowed; a
 * signed one must have the hardened runtime everywhere and verify strictly.
 */
export function signatureProblems({ signatures, verifyOk, allowUnsigned = false }) {
  const problems = []
  const unsigned = signatures.filter((entry) => !entry.signature.signed)
  if (unsigned.length === signatures.length) {
    if (!allowUnsigned)
      problems.push(
        'The app is unsigned: sign it (pnpm sign:gpui:macos:local) or pass --allow-unsigned.'
      )
    return problems
  }
  for (const { label } of unsigned)
    problems.push(`${label} is not signed: the signed app would not launch it.`)
  for (const { label, role, signature } of signatures) {
    // Dynamic libraries (.dylib) are loaded by the hardened executables and do
    // not carry the CS_RUNTIME flag on macOS; executables (app + helpers) must.
    if (role !== 'library' && signature.signed && !signature.runtime)
      problems.push(`${label} is signed without the hardened runtime (notarisation refuses it).`)
  }
  const authorities = new Set(
    signatures
      .filter((entry) => entry.signature.signed)
      .map((entry) => (entry.signature.adhoc ? 'ad hoc' : entry.signature.authority))
  )
  if (authorities.size > 1)
    problems.push(
      `The code objects are signed by different identities: ${[...authorities].join(', ')}.`
    )
  if (!verifyOk) problems.push('codesign --verify --deep --strict fails on the app.')
  return problems
}

/** The authority every release code object is signed by (`codesign -dv`'s first `Authority=`). */
export const DEVELOPER_ID_AUTHORITY_PREFIX = 'Developer ID Application:'

/**
 * Review I8: what `--release` adds to [`signatureProblems`]. A release is
 * signed by the Developer ID of the expected team on every code object:
 * never unsigned (`--allow-unsigned` is refused), never ad hoc, never
 * another identity or team. Pure: `expectedTeamId` is the camera
 * extension's `teamId` (`apps/desktop/camera-extension/identifiers.json`),
 * the team the app group and the profile are bound to.
 */
export function releaseSignatureProblems({ signatures, allowUnsigned = false, expectedTeamId }) {
  const problems = []
  if (allowUnsigned)
    problems.push('--allow-unsigned is refused with --release: a release is always signed.')
  if (!expectedTeamId) {
    problems.push('No expected signing team to check the release against.')
    return problems
  }
  for (const { label, signature } of signatures) {
    if (!signature.signed) continue
    if (signature.adhoc) {
      problems.push(
        `${label} is signed ad hoc: a release is signed with the Developer ID (team ${expectedTeamId}).`
      )
      continue
    }
    if (!String(signature.authority ?? '').startsWith(DEVELOPER_ID_AUTHORITY_PREFIX))
      problems.push(
        `${label} is signed by ${JSON.stringify(signature.authority)}, not a ${DEVELOPER_ID_AUTHORITY_PREFIX} identity.`
      )
    if (signature.teamId !== expectedTeamId)
      problems.push(
        `${label} is signed by team ${JSON.stringify(signature.teamId)}, expected ${expectedTeamId}.`
      )
  }
  return problems
}

/**
 * `spctl --assess --verbose` read back: accepted or not, and its `source=`
 * (`Notarized Developer ID` once notarised; `Unnotarized Developer ID`
 * before; `no usable signature` for ad hoc). Pure.
 */
export function gatekeeperFromSpctl(output, { exitCode = 0 } = {}) {
  const text = String(output ?? '')
  return {
    accepted: exitCode === 0 && /:\s*accepted\b/.test(text),
    source: /^source=(.+)$/m.exec(text)?.[1]?.trim() ?? null
  }
}

/**
 * `--notarized`: Gatekeeper accepts every assessed path as notarised
 * Developer ID code, and each staple validates (`xcrun stapler validate`).
 * `assessments` and `staples` are `{ label, ... }` readings. Pure.
 */
export function notarizationProblems({ assessments, staples }) {
  const problems = []
  for (const { label, gatekeeper } of assessments) {
    if (!gatekeeper.accepted || gatekeeper.source !== 'Notarized Developer ID')
      problems.push(
        `Gatekeeper does not accept ${label} as notarised (${gatekeeper.accepted ? 'accepted' : 'rejected'}, source ${JSON.stringify(gatekeeper.source)}).`
      )
  }
  for (const { label, ok } of staples) {
    if (!ok) problems.push(`${label} has no valid stapled ticket (xcrun stapler validate fails).`)
  }
  return problems
}

/**
 * Entitlements: the main executable carries the app plist's keys (plus the
 * restricted camera keys only with the embedded profile); every helper
 * exactly the inherit plist's keys and never a restricted one. Pure.
 */
export function entitlementProblems({
  entries,
  appKeys,
  inheritKeys,
  restrictedKeys,
  profileEmbedded
}) {
  const problems = []
  const sorted = (keys) => [...new Set(keys ?? [])].sort()
  const same = (a, b) => JSON.stringify(sorted(a)) === JSON.stringify(sorted(b))
  for (const { label, role, keys } of entries) {
    const restricted = restrictedKeys.filter((key) => (keys ?? []).includes(key))
    if (role === 'app') {
      const extra = restricted.length > 0 && !profileEmbedded
      if (extra)
        problems.push(
          `${label} carries ${restricted.join(', ')} without an embedded profile: AMFI kills it at launch.`
        )
      const plain = (keys ?? []).filter((key) => !restrictedKeys.includes(key))
      if (!same(plain, appKeys))
        problems.push(
          `${label} has entitlements ${JSON.stringify(sorted(plain))}, expected ${JSON.stringify(sorted(appKeys))}.`
        )
      continue
    }
    if (role === 'library') {
      if (restricted.length > 0)
        problems.push(
          `${label} carries ${restricted.join(', ')}: a library without a profile must not claim restricted keys.`
        )
      if ((keys ?? []).length > 0 && !same(keys, inheritKeys))
        problems.push(
          `${label} has entitlements ${JSON.stringify(sorted(keys))}, expected none or the inherit plist's ${JSON.stringify(sorted(inheritKeys))}.`
        )
      continue
    }
    if (restricted.length > 0)
      problems.push(
        `${label} carries ${restricted.join(', ')}: a helper without a profile dies at exec.`
      )
    if (!same(keys, inheritKeys))
      problems.push(
        `${label} has entitlements ${JSON.stringify(sorted(keys))}, expected the inherit plist's ${JSON.stringify(sorted(inheritKeys))}.`
      )
  }
  return problems
}

/**
 * GPUI's `runtime_shaders` feature compiles the Metal shaders at launch from
 * source in the binary; it is for development only (plan 260: release builds
 * need the Metal Toolchain). The binary then carries the shader source.
 *
 * The marker is a struct only GPUI's own `shaders.metal` declares: Videorc's
 * shaders (live backgrounds, the first-run backdrop, the preview element) are
 * compiled from source at run time in every build, so a bare
 * `#include <metal_stdlib>` failed every release build, precompiled or not.
 */
export const RUNTIME_SHADER_MARKER = 'struct PreparedBlurredRoundedRect'

export function runtimeShaderProblems({ carriesShaderSource, release }) {
  if (!carriesShaderSource) return []
  const line =
    'the app was built with GPUI runtime_shaders (Metal shader source in the binary): a development build. Release builds need the Metal Toolchain.'
  return release ? [line] : []
}

/** `hdiutil create` for an LZMA-compressed (`ULMO`), read-only DMG of a staging
 * folder (plan 280). macOS 10.15+ mounts `ULMO` natively (our minimum macOS is
 * 12.0), and it shrinks the DMG by ~25-35 MB vs zlib `UDZO` without touching
 * signing, notarisation, or the `.zip` update feed. Pure. */
export function dmgCreateArgs({ stagingDir, volumeName, output }) {
  return [
    'create',
    '-volname',
    volumeName,
    '-srcfolder',
    stagingDir,
    '-ov',
    '-format',
    'ULMO',
    '-fs',
    'HFS+',
    output
  ]
}

/** The DMG's name: Electron's `${productName}-${version}-${os}-${arch}.${ext}`. */
export function dmgFileName({ version, arch }) {
  return `Videorc-${version}-mac-${arch}.dmg`
}
