import assert from 'node:assert/strict'
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { describe, it } from 'node:test'

import {
  BASE_APP_ENTITLEMENTS_PATH,
  INHERIT_ENTITLEMENTS_PATH,
  collectNestedCodePaths
} from './camera-extension-packaging.mjs'
import { entitlementKeysFromPlistXml } from './camera-extension-identifiers.mjs'
import { createBundleSymlinks, infoPlistValues } from './gpui-macos-bundle.mjs'
import { readLinkPosix, symlinkSkipReason } from './test-symlink-support.mjs'
import {
  GPUI_APP_ENTITLEMENTS_PATH,
  GPUI_INHERIT_ENTITLEMENTS_PATH,
  LIBSRT_LIBRARY,
  RELEASE_REQUIRED_FILES,
  dmgCreateArgs,
  dmgFileName,
  entitlementProblems,
  gatekeeperFromSpctl,
  gpuiCodeTargets,
  gpuiLayoutProblems,
  gpuiNestedCodePaths,
  infoPlistProblems,
  notarizationProblems,
  RUNTIME_SHADER_MARKER,
  releaseSignatureProblems,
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

  it('requires the Resources/videorc-mcp compat symlink whenever videorc-mcp ships, and requires both in releases', () => {
    const baseFiles = [
      inApp('Contents', 'Info.plist'),
      inApp('Contents', 'MacOS', 'Videorc'),
      inApp('Contents', 'MacOS', 'videorc-backend'),
      inApp('Contents', 'Resources', 'background-assets', 'bundled')
    ]
    const releaseToolFiles = [
      inApp('Contents', 'Resources', 'ffmpeg', 'bin', 'ffmpeg'),
      inApp('Contents', 'Resources', 'ffmpeg', 'bin', 'ffprobe'),
      inApp('Contents', 'Resources', 'libsrt', 'lib', 'libsrt.dylib')
    ]
    const macosBridge = inApp('Contents', 'MacOS', 'videorc-mcp')
    const compatBridge = inApp('Contents', 'Resources', 'videorc-mcp')
    const symlinkStat = { isSymbolicLink: () => true }
    const fileStat = { isSymbolicLink: () => false }

    // Local bundle without videorc-mcp: allowed when no dangling link is present.
    const baseOnly = new Set(baseFiles)
    assert.deepEqual(
      gpuiLayoutProblems(app, {
        exists: (file) => baseOnly.has(file),
        lstat: () => null,
        readlink: () => null
      }),
      []
    )
    // Release bundle without videorc-mcp (other release tools present): refused once (no duplicate).
    const releaseWithoutBridge = new Set([...baseFiles, ...releaseToolFiles])
    const missingReleaseBridge = gpuiLayoutProblems(app, {
      exists: (file) => releaseWithoutBridge.has(file),
      lstat: () => null,
      readlink: () => null,
      release: true
    })
    assert.equal(missingReleaseBridge.length, 1)
    assert.match(missingReleaseBridge[0], /Contents\/MacOS\/videorc-mcp/)

    // Dangling link or stray file without Contents/MacOS/videorc-mcp: refused.
    const dangling = gpuiLayoutProblems(app, {
      exists: (file) => baseOnly.has(file),
      lstat: (file) => (file === compatBridge ? symlinkStat : null),
      readlink: () => '../MacOS/videorc-mcp'
    })
    assert.equal(dangling.length, 1)
    assert.match(dangling[0], /dangling link or stray file/)

    // Bundle with videorc-mcp and valid relative symlink: passes local and release.
    const withBridgeLocal = new Set([...baseFiles, macosBridge, compatBridge])
    assert.deepEqual(
      gpuiLayoutProblems(app, {
        exists: (file) => withBridgeLocal.has(file),
        lstat: (file) => (file === compatBridge ? symlinkStat : fileStat),
        readlink: (file) => (file === compatBridge ? '../MacOS/videorc-mcp' : null),
        release: false
      }),
      []
    )
    const withBridgeRelease = new Set([...withBridgeLocal, ...releaseToolFiles])
    assert.deepEqual(
      gpuiLayoutProblems(app, {
        exists: (file) => withBridgeRelease.has(file),
        lstat: (file) => (file === compatBridge ? symlinkStat : fileStat),
        readlink: (file) => (file === compatBridge ? '../MacOS/videorc-mcp' : null),
        release: true
      }),
      []
    )

    // Bundle with videorc-mcp but missing Resources/videorc-mcp: refused (with or without lstat).
    const withMacosOnly = new Set([...baseFiles, macosBridge])
    assert.match(
      gpuiLayoutProblems(app, { exists: (file) => withMacosOnly.has(file) })[0],
      /Contents\/Resources\/videorc-mcp/
    )
    assert.match(
      gpuiLayoutProblems(app, {
        exists: (file) => withMacosOnly.has(file),
        lstat: () => null,
        readlink: () => null
      })[0],
      /Contents\/Resources\/videorc-mcp/
    )

    // Regular file instead of a relative symlink at Resources/videorc-mcp: refused.
    assert.match(
      gpuiLayoutProblems(app, {
        exists: (file) => withBridgeLocal.has(file),
        lstat: () => fileStat,
        readlink: () => null
      })[0],
      /must be a relative symlink/
    )

    // Wrong symlink target (e.g. absolute path): refused.
    assert.match(
      gpuiLayoutProblems(app, {
        exists: (file) => withBridgeLocal.has(file),
        lstat: (file) => (file === compatBridge ? symlinkStat : fileStat),
        readlink: () => '/Applications/Videorc.app/Contents/MacOS/videorc-mcp'
      })[0],
      /expected "\.\.\/MacOS\/videorc-mcp"/
    )
  })

  it(
    'skips the Resources/videorc-mcp symlink when walking nested code so the Mach-O is signed once',
    { skip: symlinkSkipReason() },
    () => {
      const dir = mkdtempSync(path.join(tmpdir(), 'videorc-gpui-pkg-link-'))
      try {
        const fakeApp = path.join(dir, 'Videorc.app')
        const contents = path.join(fakeApp, 'Contents')
        mkdirSync(path.join(contents, 'MacOS'), { recursive: true })
        mkdirSync(path.join(contents, 'Resources', 'background-assets', 'bundled'), {
          recursive: true
        })
        const machO = Buffer.from([0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0])
        writeFileSync(path.join(contents, 'Info.plist'), '<plist/>')
        writeFileSync(path.join(contents, 'MacOS', 'Videorc'), machO)
        writeFileSync(path.join(contents, 'MacOS', 'videorc-backend'), machO)
        writeFileSync(path.join(contents, 'MacOS', 'videorc-mcp'), machO)

        createBundleSymlinks(contents)

        assert.deepEqual(
          gpuiLayoutProblems(fakeApp, {
            exists: existsSync,
            lstat: lstatSync,
            readlink: readLinkPosix
          }),
          []
        )
        // Under --release, the bridge and its symlink pass; only the unseeded FFmpeg/libsrt tools are flagged.
        const releaseProblems = gpuiLayoutProblems(fakeApp, {
          exists: existsSync,
          lstat: lstatSync,
          readlink: readLinkPosix,
          release: true
        })
        assert.equal(releaseProblems.length, RELEASE_REQUIRED_FILES.length)
        assert.ok(releaseProblems.every((line) => !line.includes('videorc-mcp')))

        const walked = collectNestedCodePaths(fakeApp)
        assert.deepEqual(walked, [])
        const nested = gpuiNestedCodePaths({
          appPath: fakeApp,
          walked,
          helpersPresent: ['videorc-backend', 'videorc-mcp']
        }).map((entry) => path.relative(fakeApp, entry.path).split(path.sep).join('/'))
        assert.deepEqual(nested, ['Contents/MacOS/videorc-backend', 'Contents/MacOS/videorc-mcp'])
      } finally {
        rmSync(dir, { recursive: true, force: true })
      }
    }
  )

  it('requires videorc-mcp, ffmpeg, ffprobe and libsrt under --release (plan 262 B6)', () => {
    const baseFiles = [
      inApp('Contents', 'Info.plist'),
      inApp('Contents', 'MacOS', 'Videorc'),
      inApp('Contents', 'MacOS', 'videorc-backend'),
      inApp('Contents', 'Resources', 'background-assets', 'bundled')
    ]
    const macosBridge = inApp('Contents', 'MacOS', 'videorc-mcp')
    const compatBridge = inApp('Contents', 'Resources', 'videorc-mcp')
    const releaseToolFiles = [
      inApp('Contents', 'Resources', 'ffmpeg', 'bin', 'ffmpeg'),
      inApp('Contents', 'Resources', 'ffmpeg', 'bin', 'ffprobe'),
      inApp('Contents', 'Resources', 'libsrt', 'lib', 'libsrt.dylib')
    ]
    const symlinkStat = { isSymbolicLink: () => true }
    const fileStat = { isSymbolicLink: () => false }
    assert.equal(RELEASE_REQUIRED_FILES.length, 3)

    // Local dev check still allows ffmpeg, ffprobe, libsrt and videorc-mcp to be absent.
    assert.deepEqual(
      gpuiLayoutProblems(app, {
        exists: (file) => baseFiles.includes(file),
        lstat: () => null,
        readlink: () => null,
        release: false
      }),
      []
    )
    // Under --release, every missing release binary is reported exactly once.
    const allPresent = new Set([...baseFiles, macosBridge, compatBridge, ...releaseToolFiles])
    assert.deepEqual(
      gpuiLayoutProblems(app, {
        exists: (file) => allPresent.has(file),
        lstat: (file) => (file === compatBridge ? symlinkStat : fileStat),
        readlink: (file) => (file === compatBridge ? '../MacOS/videorc-mcp' : null),
        release: true
      }),
      []
    )
    for (const missingFile of [macosBridge, ...releaseToolFiles]) {
      const drop = missingFile === macosBridge ? [macosBridge, compatBridge] : [missingFile]
      const present = new Set([...allPresent].filter((file) => !drop.includes(file)))
      const problems = gpuiLayoutProblems(app, {
        exists: (file) => present.has(file),
        lstat: (file) =>
          present.has(file) ? (file === compatBridge ? symlinkStat : fileStat) : null,
        readlink: (file) =>
          present.has(file) && file === compatBridge ? '../MacOS/videorc-mcp' : null,
        release: true
      })
      assert.equal(
        problems.length,
        1,
        `expected missing ${missingFile}, got: ${problems.join('; ')}`
      )
      assert.ok(problems[0].includes(path.basename(missingFile)), problems[0])
    }

    // libsrt.dylib is included as a library code target when present, verified
    // for signing/team without demanding executable-only runtime or entitlements.
    const targets = gpuiCodeTargets(app, { exists: (file) => allPresent.has(file) })
    assert.deepEqual(
      targets.find((target) => target.label === `Contents/Resources/${LIBSRT_LIBRARY}`),
      {
        label: `Contents/Resources/${LIBSRT_LIBRARY}`,
        path: inApp('Contents', 'Resources', 'libsrt', 'lib', 'libsrt.dylib'),
        role: 'library'
      }
    )
    const devId = {
      signed: true,
      adhoc: false,
      runtime: true,
      authority: 'Developer ID Application: X (C2PA37RB58)',
      teamId: 'C2PA37RB58'
    }
    assert.deepEqual(
      signatureProblems({
        signatures: [
          { label: 'app', role: 'app', signature: devId },
          { label: 'libsrt', role: 'library', signature: { ...devId, runtime: false } }
        ],
        verifyOk: true
      }),
      []
    )
    assert.equal(
      releaseSignatureProblems({
        signatures: [
          { label: 'libsrt', role: 'library', signature: { ...devId, teamId: 'OTHER00000' } }
        ],
        expectedTeamId: 'C2PA37RB58'
      }).length,
      1
    )
    assert.deepEqual(
      entitlementProblems({
        entries: [
          { label: 'libsrt', role: 'library', keys: [] },
          { label: 'libsrt2', role: 'library', keys: BASE }
        ],
        appKeys: BASE,
        inheritKeys: BASE,
        restrictedKeys: RESTRICTED,
        profileEmbedded: false
      }),
      []
    )
    assert.equal(
      entitlementProblems({
        entries: [{ label: 'libsrt', role: 'library', keys: [RESTRICTED[0]] }],
        appKeys: BASE,
        inheritKeys: BASE,
        restrictedKeys: RESTRICTED,
        profileEmbedded: false
      }).length,
      2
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

  it("marks runtime_shaders by GPUI's own shader source, never Videorc's", () => {
    const read = (relative) => readFileSync(path.join(repoRoot, relative), 'utf8')
    assert.ok(read('patches/gpui-pre-apple/src/shaders.metal').includes(RUNTIME_SHADER_MARKER))
    for (const own of [
      'crates/videorc-backend/src/live_background/live_background.metal',
      'apps/videorc/src/screens/first_run/backdrop.rs',
      'crates/videorc-preview/src/macos.rs'
    ]) {
      assert.ok(!read(own).includes(RUNTIME_SHADER_MARKER), own)
    }
  })

  it('builds a macOS release without runtime_shaders and keeps it on for every other build', () => {
    const manifest = readFileSync(path.join(repoRoot, 'apps/videorc/Cargo.toml'), 'utf8')
    assert.match(manifest, /^default = \["runtime-shaders"\]$/m)
    assert.match(manifest, /^runtime-shaders = \["gpui_platform\/runtime_shaders"\]$/m)
    const platformLine = manifest.split('\n').find((line) => line.startsWith('gpui_platform ='))
    assert.ok(platformLine && !platformLine.includes('runtime_shaders'), platformLine)

    const { scripts } = JSON.parse(readFileSync(path.join(repoRoot, 'package.json'), 'utf8'))
    const steps = scripts['build:gpui:macos:release'].split('&&').map((step) => step.trim())
    const app = steps.filter((step) => step.includes('-p videorc-app'))
    assert.deepEqual(app, [
      'cargo build --release -p videorc-app --bin Videorc --no-default-features'
    ])
    // Its own cargo call: --no-default-features beside the backend would turn the backend's off too.
    for (const step of steps.filter((step) => step.includes('-p videorc-backend'))) {
      assert.ok(!step.includes('--no-default-features'), step)
    }
    assert.ok(steps.includes('pnpm ffmpeg:build:macos'))
    assert.ok(steps.includes('pnpm libsrt:build:macos'))
    assert.ok(steps.includes('pnpm build:camera-extension'))
  })

  it('fails a release that is ad hoc, unsigned, another identity or another team (review I8)', () => {
    const TEAM = 'C2PA37RB58'
    const entry = (label, signature) => ({ label, signature })
    const developerId = (
      teamId = TEAM,
      authority = `Developer ID Application: Uros Miric (${teamId})`
    ) => ({
      signed: true,
      adhoc: false,
      runtime: true,
      authority,
      teamId
    })
    const adhoc = { signed: true, adhoc: true, runtime: true, authority: null, teamId: null }
    const unsigned = { signed: false, adhoc: false, runtime: false, authority: null, teamId: null }
    const release = (signatures, allowUnsigned = false) =>
      releaseSignatureProblems({ signatures, allowUnsigned, expectedTeamId: TEAM })

    // The owner's signed build: nothing to say.
    assert.deepEqual(
      release([entry('Contents/MacOS/Videorc', developerId()), entry('backend', developerId())]),
      []
    )
    // What the I8 finding saw pass: the local ad hoc signing.
    const adHoc = release([entry('Contents/MacOS/Videorc', adhoc), entry('backend', adhoc)])
    assert.equal(adHoc.length, 2, adHoc.join('\n'))
    assert.ok(adHoc.every((line) => line.includes('signed ad hoc')))
    // ...and --allow-unsigned with an unsigned bundle.
    const allowed = release([entry('Contents/MacOS/Videorc', unsigned)], true)
    assert.deepEqual(allowed, [
      '--allow-unsigned is refused with --release: a release is always signed.'
    ])
    // Another team's Developer ID, and an Apple Development identity.
    assert.ok(release([entry('app', developerId('ZZZZZZZZZZ'))])[0].includes('expected C2PA37RB58'))
    const development = release([
      entry('app', developerId(TEAM, `Apple Development: Uros Miric (${TEAM})`))
    ])
    assert.equal(development.length, 1)
    assert.ok(development[0].includes('not a Developer ID Application: identity'))
    // No expected team is a problem, never a pass.
    assert.equal(
      releaseSignatureProblems({ signatures: [entry('app', developerId())], expectedTeamId: '' })
        .length,
      1
    )
  })

  it("reads Gatekeeper's verdict and wants a notarised, stapled release (--notarized)", () => {
    const notarised = gatekeeperFromSpctl(
      '/x/Videorc.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: Uros Miric (C2PA37RB58)\n'
    )
    assert.deepEqual(notarised, { accepted: true, source: 'Notarized Developer ID' })
    const signedOnly = gatekeeperFromSpctl(
      '/x/Videorc.app: rejected\nsource=Unnotarized Developer ID\n',
      { exitCode: 3 }
    )
    assert.deepEqual(signedOnly, { accepted: false, source: 'Unnotarized Developer ID' })
    // An exit code that says no wins over the words.
    assert.equal(gatekeeperFromSpctl('x: accepted\n', { exitCode: 1 }).accepted, false)

    assert.deepEqual(
      notarizationProblems({
        assessments: [{ label: 'the app', gatekeeper: notarised }],
        staples: [{ label: 'the app', ok: true }]
      }),
      []
    )
    const problems = notarizationProblems({
      assessments: [
        { label: 'the app', gatekeeper: signedOnly },
        // Accepted, but not as notarised (a developer machine's override).
        { label: 'the DMG', gatekeeper: { accepted: true, source: 'Developer ID' } }
      ],
      staples: [
        { label: 'the app', ok: false },
        { label: 'the DMG', ok: true }
      ]
    })
    assert.equal(problems.length, 3, problems.join('\n'))
    assert.ok(problems[0].includes('rejected'))
    assert.ok(problems[2].includes('stapler validate'))
  })

  it("names the DMG as Electron's and makes it LZMA-compressed (ULMO) and read-only", () => {
    assert.equal(dmgFileName({ version: '0.38.0', arch: 'arm64' }), 'Videorc-0.38.0-mac-arm64.dmg')
    const args = dmgCreateArgs({ stagingDir: '/s', volumeName: 'Videorc 0.38.0', output: '/o.dmg' })
    assert.deepEqual(args.slice(0, 1), ['create'])
    assert.ok(args.includes('ULMO'))
    assert.equal(args.at(-1), '/o.dmg')
  })
})
