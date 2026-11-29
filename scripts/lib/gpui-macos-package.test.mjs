import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, it } from 'node:test'

import {
  BASE_APP_ENTITLEMENTS_PATH,
  INHERIT_ENTITLEMENTS_PATH
} from './camera-extension-packaging.mjs'
import { entitlementKeysFromPlistXml } from './camera-extension-identifiers.mjs'
import { infoPlistValues } from './gpui-macos-bundle.mjs'
import {
  GPUI_APP_ENTITLEMENTS_PATH,
  GPUI_INHERIT_ENTITLEMENTS_PATH,
  dmgCreateArgs,
  dmgFileName,
  entitlementProblems,
  gpuiCodeTargets,
  gpuiLayoutProblems,
  gpuiNestedCodePaths,
  infoPlistProblems,
  notarizationProblems,
  runtimeShaderProblems,
  signatureFromDisplay,
  signatureProblems,
  signingIdentity
} from './gpui-macos-package.mjs'

const app = '/x/Videorc.app'
// The module joins with node:path, so inputs are built the same way and the
// relative paths read back with '/' whatever the host: on Windows a '/'
// literal next to a joined '\' path breaks both the lookups and the depth
// ordering (main was red on Windows at 1038aa260).
const inApp = (...parts) => path.join(app, ...parts)
const relativeInApp = (file) => path.relative(app, file).split(path.sep).join('/')
const repoRoot = path.resolve(import.meta.dirname, '..', '..')
const keysOf = (relative) =>
  entitlementKeysFromPlistXml(readFileSync(path.join(repoRoot, relative), 'utf8')).sort()
const V8_KEYS = [
  'com.apple.security.cs.allow-jit',
  'com.apple.security.cs.allow-unsigned-executable-memory'
]
const BASE = ['allow-jit', 'camera', 'mic']
const RESTRICTED = ['system-extension.install', 'application-groups']

describe('the GPUI macOS package', () => {
  it('signs the helpers beside the app before anything else Electron would walk, inside out', () => {
    const nested = gpuiNestedCodePaths({
      appPath: app,
      walked: [
        { path: inApp('Contents', 'Resources', 'ffmpeg', 'bin', 'ffmpeg'), kind: 'mach-o' },
        { path: inApp('Contents', 'Frameworks', 'X.framework'), kind: 'framework' }
      ],
      helpersPresent: ['videorc-backend', 'videorc-mcp']
    }).map((entry) => relativeInApp(entry.path))
    assert.deepEqual(nested, [
      'Contents/Resources/ffmpeg/bin/ffmpeg',
      'Contents/MacOS/videorc-backend',
      'Contents/MacOS/videorc-mcp',
      'Contents/Frameworks/X.framework'
    ])
  })

  it('reads the app through its bundle and only the helpers that are there', () => {
    const present = new Set([
      inApp('Contents', 'MacOS', 'videorc-backend'),
      inApp('Contents', 'Resources', 'ffmpeg', 'bin', 'ffprobe')
    ])
    const targets = gpuiCodeTargets(app, { exists: (file) => present.has(file) })
    assert.deepEqual(
      targets.map((target) => [target.label, target.role]),
      [
        ['Contents/MacOS/Videorc', 'app'],
        ['Contents/MacOS/videorc-backend', 'helper'],
        ['Contents/Resources/ffmpeg/bin/ffprobe', 'helper']
      ]
    )
    assert.equal(targets[0].path, app)
    assert.deepEqual(
      gpuiLayoutProblems(app, { exists: () => false }).length,
      4,
      'Info.plist, the app, the backend and the bundled backgrounds'
    )
  })

  it("signs with Electron's entitlements less V8's JIT keys, the app and every helper", () => {
    for (const [gpui, electron] of [
      [GPUI_APP_ENTITLEMENTS_PATH, BASE_APP_ENTITLEMENTS_PATH],
      [GPUI_INHERIT_ENTITLEMENTS_PATH, INHERIT_ENTITLEMENTS_PATH]
    ]) {
      assert.deepEqual(
        keysOf(gpui),
        keysOf(electron).filter((key) => !V8_KEYS.includes(key)),
        gpui
      )
    }
  })

  it('signs ad hoc unless an identity is named', () => {
    assert.equal(signingIdentity(undefined), '-')
    assert.equal(signingIdentity(''), '-')
    assert.equal(signingIdentity('-'), '-')
    assert.equal(signingIdentity('ABC123'), 'ABC123')
  })

  it("passes the bundle script's own Info.plist and names what a wrong one lacks", () => {
    assert.deepEqual(
      infoPlistProblems(infoPlistValues({ version: '0.38.0' }), { version: '0.38.0' }),
      []
    )
    const wrong = { ...infoPlistValues({ version: '0.37.0' }), CFBundleURLTypes: [] }
    delete wrong.NSCameraUsageDescription
    const problems = infoPlistProblems(wrong, { version: '0.38.0' })
    assert.ok(problems.some((line) => line.includes('CFBundleShortVersionString')))
    assert.ok(problems.some((line) => line.includes('NSCameraUsageDescription')))
    assert.ok(problems.some((line) => line.includes('videorc://')))
  })

  it("reads a linker's ad hoc signature as unsigned, and a real one with its runtime", () => {
    const linker =
      'CodeDirectory v=20400 size=10 flags=0x20002(adhoc,linker-signed) hashes=1\nSignature=adhoc'
    assert.equal(signatureFromDisplay(linker).signed, false)
    const adhoc =
      'CodeDirectory v=20500 size=10 flags=0x10002(adhoc,runtime) hashes=1\nSignature=adhoc'
    assert.deepEqual(signatureFromDisplay(adhoc), {
      signed: true,
      adhoc: true,
      runtime: true,
      authority: null,
      teamId: null
    })
    const developerId =
      'CodeDirectory v=20500 size=10 flags=0x10000(runtime) hashes=1\nAuthority=Developer ID Application: X (T)\nTeamIdentifier=T'
    assert.equal(signatureFromDisplay(developerId).adhoc, false)
    assert.equal(signatureFromDisplay(developerId).teamId, 'T')
    assert.equal(signatureFromDisplay('code object is not signed at all').signed, false)
  })

  it('wants every code object signed by one identity with the hardened runtime', () => {
    const entry = (label, signature) => ({ label, signature })
    const unsigned = { signed: false, adhoc: false, runtime: false, authority: null }
    const good = { signed: true, adhoc: true, runtime: true, authority: null }
    assert.equal(
      signatureProblems({ signatures: [entry('a', unsigned)], verifyOk: false }).length,
      1
    )
    assert.deepEqual(
      signatureProblems({
        signatures: [entry('a', unsigned)],
        verifyOk: false,
        allowUnsigned: true
      }),
      []
    )
    assert.deepEqual(
      signatureProblems({ signatures: [entry('a', good), entry('b', good)], verifyOk: true }),
      []
    )
    const problems = signatureProblems({
      signatures: [
        entry('a', good),
        entry('b', { ...good, runtime: false }),
        entry('c', unsigned),
        entry('d', { signed: true, adhoc: false, runtime: true, authority: 'Developer ID' })
      ],
      verifyOk: false
    })
    assert.equal(problems.length, 4, problems.join('\n'))
  })

  it('refuses --allow-unsigned, ad hoc, non-Developer-ID authorities, and wrong team under --release (I8)', () => {
    const entry = (label, signature) => ({ label, signature })
    const unsigned = { signed: false, adhoc: false, runtime: false, authority: null, teamId: null }
    const adhoc = { signed: true, adhoc: true, runtime: true, authority: null, teamId: null }
    const appleDev = {
      signed: true,
      adhoc: false,
      runtime: true,
      authority: 'Apple Development: Uros Miric (C2PA37RB58)',
      teamId: 'C2PA37RB58'
    }
    const wrongTeam = {
      signed: true,
      adhoc: false,
      runtime: true,
      authority: 'Developer ID Application: Someone Else (WRONGTEAM1)',
      teamId: 'WRONGTEAM1'
    }
    const releaseSigned = {
      signed: true,
      adhoc: false,
      runtime: true,
      authority: 'Developer ID Application: Uros Miric (C2PA37RB58)',
      teamId: 'C2PA37RB58'
    }

    const unsignedRelease = signatureProblems({
      signatures: [entry('app', unsigned)],
      verifyOk: false,
      allowUnsigned: true,
      release: true,
      expectedTeamId: 'C2PA37RB58'
    })
    assert.ok(unsignedRelease.some((line) => line.includes('--allow-unsigned')))
    assert.ok(unsignedRelease.some((line) => line.includes('unsigned')))

    const signedWithAllowUnsigned = signatureProblems({
      signatures: [entry('app', releaseSigned)],
      verifyOk: true,
      allowUnsigned: true,
      release: true,
      expectedTeamId: 'C2PA37RB58'
    })
    assert.ok(signedWithAllowUnsigned.some((line) => line.includes('--allow-unsigned')))

    const adhocRelease = signatureProblems({
      signatures: [entry('app', adhoc)],
      verifyOk: true,
      release: true,
      expectedTeamId: 'C2PA37RB58'
    })
    assert.ok(adhocRelease.some((line) => line.includes('ad hoc')))
    assert.ok(adhocRelease.some((line) => line.includes('C2PA37RB58')))

    const nonDevId = signatureProblems({
      signatures: [entry('app', appleDev)],
      verifyOk: true,
      release: true,
      expectedTeamId: 'C2PA37RB58'
    })
    assert.ok(nonDevId.some((line) => line.includes('Developer ID Application')))

    const badTeam = signatureProblems({
      signatures: [entry('app', wrongTeam)],
      verifyOk: true,
      release: true,
      expectedTeamId: 'C2PA37RB58'
    })
    assert.ok(badTeam.some((line) => line.includes('WRONGTEAM1') && line.includes('C2PA37RB58')))

    const missingExpectedTeam = signatureProblems({
      signatures: [entry('app', releaseSigned)],
      verifyOk: true,
      release: true,
      expectedTeamId: ''
    })
    assert.ok(missingExpectedTeam.some((line) => line.includes('expected Apple team id')))

    assert.deepEqual(
      signatureProblems({
        signatures: [entry('app', releaseSigned), entry('backend', releaseSigned)],
        verifyOk: true,
        release: true,
        expectedTeamId: 'C2PA37RB58'
      }),
      []
    )
  })

  it('requires Gatekeeper and notarisation staple validation under --release (I8)', () => {
    assert.deepEqual(notarizationProblems({ release: false, spctlOk: false, staplerOk: false }), [])
    assert.deepEqual(notarizationProblems({ release: true, spctlOk: true, staplerOk: true }), [])
    const failed = notarizationProblems({
      release: true,
      spctlOk: false,
      staplerOk: false,
      targetLabel: 'Videorc.app'
    })
    assert.equal(failed.length, 2)
    assert.ok(failed.some((line) => line.includes('spctl --assess')))
    assert.ok(failed.some((line) => line.includes('stapler validate')))
  })

  it('keeps the restricted camera keys on the main executable, and only with the profile', () => {
    const check = (entries, profileEmbedded = false) =>
      entitlementProblems({
        entries,
        appKeys: BASE,
        inheritKeys: BASE,
        restrictedKeys: RESTRICTED,
        profileEmbedded
      })
    assert.deepEqual(
      check([
        { label: 'app', role: 'app', keys: BASE },
        { label: 'backend', role: 'helper', keys: BASE }
      ]),
      []
    )
    assert.deepEqual(
      check([{ label: 'app', role: 'app', keys: [...BASE, ...RESTRICTED] }], true),
      []
    )
    assert.equal(
      check([{ label: 'app', role: 'app', keys: [...BASE, ...RESTRICTED] }], false).length,
      1
    )
    assert.equal(
      check([{ label: 'backend', role: 'helper', keys: [...BASE, RESTRICTED[0]] }]).length,
      2
    )
    assert.equal(check([{ label: 'backend', role: 'helper', keys: ['camera'] }]).length, 1)
  })

  it('fails a release on a runtime_shaders build and only notes it otherwise', () => {
    assert.equal(runtimeShaderProblems({ carriesShaderSource: true, release: true }).length, 1)
    assert.deepEqual(runtimeShaderProblems({ carriesShaderSource: true, release: false }), [])
    assert.deepEqual(runtimeShaderProblems({ carriesShaderSource: false, release: true }), [])
  })

  it("names the DMG as Electron's and makes it compressed and read-only", () => {
    assert.equal(dmgFileName({ version: '0.38.0', arch: 'arm64' }), 'Videorc-0.38.0-mac-arm64.dmg')
    const args = dmgCreateArgs({ stagingDir: '/s', volumeName: 'Videorc 0.38.0', output: '/o.dmg' })
    assert.deepEqual(args.slice(0, 1), ['create'])
    assert.ok(args.includes('UDZO'))
    assert.equal(args.at(-1), '/o.dmg')
  })
})
