// Synthetic child launches must not contend with real app smokes on this host.
process.env.VIDEORC_SMOKE_HOST_LOCK = '0'
process.env.VIDEORC_APP_RUN_LOCK = 'off'
process.env.VIDEORC_SMOKE_MEMORY_CHECK = '0'

import assert from 'node:assert/strict'
import test from 'node:test'
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import {
  appSpawnSpec,
  createLineBuffer,
  devAppFailureMessage,
  redactMarkerPayload,
  devAppSpawnOptions,
  devBackendPrebuildFailure,
  devBackendPrebuildSpec,
  devAppSpawnSpec,
  gpuiAppBinaryPath,
  launchDevApp,
  releaseBackendFakeOriginRefusal,
  smokeAppIsGpui,
  smokeAppKind,
  smokeAppLaunchRefusal,
  macosAppBundlePath,
  macosLaunchServicesAppSpawnSpec,
  performanceAppSpawnSpec,
  prebuildDevBackend,
  probeDarwinProcessIdentity,
  readMacosLaunchServicesAppOwnership,
  resolveMacosLaunchServicesAppPid,
  resolveSmokeAppDirs,
  SMOKE_FIXTURE_CAMERA_DIR,
  smokeAppEnv,
  stopProcess,
  terminateMacosLaunchServicesOwnedProcess,
  windowsAcceptanceProfileDir
} from './app-launcher.mjs'
import {
  countTransientFifoPauseMarkers,
  TRANSIENT_FIFO_PAUSE_FIRED_MARKER
} from './transient-fifo-pressure-gates.mjs'

const SMOKE_ENV_KEYS = [
  'VIDEORC_APP_DATA_DIR',
  'VIDEORC_DATABASE_PATH',
  'VIDEORC_RECORDINGS_DIR',
  'VIDEORC_SECRETS_PATH',
  'VIDEORC_USER_DATA_DIR',
  'VIDEORC_SMOKE_STATE_DIR',
  'VIDEORC_SMOKE_OUTPUT_DIR',
  'VIDEORC_WINDOWS_ACCEPTANCE_DIR',
  'VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR',
  'VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED',
  'VIDEORC_DISABLE_BACKEND_REAP',
  'VIDEORC_USAGE_STATS',
  'VIDEORC_STREAM_REPORT_EMAIL',
  'VIDEORC_LIVE_STATUS',
  'VIDEORC_SMOKE_SKIP_FIRST_RUN',
  'VIDEORC_SMOKE_PRINT_BACKEND_READY',
  'VIDEORC_SMOKE_APP_OWNERSHIP_PATH',
  'VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN',
  'VIDEORC_SMOKE_TRASH_DIR',
  'VIDEORC_PACKAGED_SMOKE_TEST',
  'VIDEORC_FIXTURE_CAMERA',
  'VIDEORC_SMOKE_ALLOW_REAL_DEVICES',
  'XDG_DATA_HOME'
]

test('macOS real-source launch uses the exact app bundle through LaunchServices', () => {
  const executable = '/private/tmp/Videorc.app/Contents/MacOS/Videorc'
  const appOwnership = {
    path: '/private/tmp/launch.app-ownership.json',
    token: 'o'.repeat(43)
  }
  const spec = macosLaunchServicesAppSpawnSpec({
    command: executable,
    env: {
      HOME: '/Users/probe',
      PATH: '/usr/bin:/bin',
      VIDEORC_APP_DATA_DIR: '/private/tmp/state/app-data',
      VIDEORC_SMOKE_SKIP_FIRST_RUN: '1',
      VIDEORC_PACKAGED_SMOKE_TEST: '1',
      VIDEORC_SMOKE_COMMAND_CAPABILITY: 'capability'
    },
    requestedEnv: {
      VIDEORC_PACKAGED_SMOKE_TEST: '1',
      VIDEORC_SMOKE_COMMAND_CAPABILITY: 'capability'
    },
    outputPaths: {
      stdout: '/private/tmp/launch.stdout.log',
      stderr: '/private/tmp/launch.stderr.log'
    },
    appOwnership,
    platform: 'darwin'
  })

  assert.equal(macosAppBundlePath(executable), '/private/tmp/Videorc.app')
  assert.equal(spec.command, '/usr/bin/open')
  assert.deepEqual(spec.args.slice(0, 8), [
    '-n',
    '-W',
    '-a',
    '/private/tmp/Videorc.app',
    '-o',
    '/private/tmp/launch.stdout.log',
    '--stderr',
    '/private/tmp/launch.stderr.log'
  ])
  assert.ok(spec.args.includes('VIDEORC_APP_DATA_DIR=/private/tmp/state/app-data'))
  assert.ok(spec.args.includes('VIDEORC_SMOKE_SKIP_FIRST_RUN=1'))
  assert.ok(spec.args.includes('VIDEORC_PACKAGED_SMOKE_TEST=1'))
  assert.ok(spec.args.includes('VIDEORC_SMOKE_COMMAND_CAPABILITY=capability'))
  assert.ok(spec.args.includes(`VIDEORC_SMOKE_APP_OWNERSHIP_PATH=${appOwnership.path}`))
  assert.ok(spec.args.includes(`VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN=${appOwnership.token}`))
  assert.equal(
    spec.args.some((arg) => arg.startsWith('HOME=')),
    false
  )
  assert.deepEqual(spec.options.env, { HOME: '/Users/probe', PATH: '/usr/bin:/bin' })
  assert.deepEqual(spec.handshakeOutputPaths, [
    '/private/tmp/launch.stdout.log',
    '/private/tmp/launch.stderr.log'
  ])
  assert.deepEqual(spec.appOwnership, {
    ...appOwnership,
    expectedExecutablePath: executable,
    expectedBundlePath: '/private/tmp/Videorc.app'
  })
})

test(
  'macOS LaunchServices cleanup canonicalizes real bundle ownership paths',
  { skip: process.platform === 'win32' },
  async () => {
    const root = mkdtempSync(resolve(tmpdir(), 'videorc-launch-ownership-realpath-test-'))
    try {
      const path = resolve(root, 'app-ownership.json')
      const token = 't'.repeat(43)
      const unresolvedBundlePath = resolve(root, 'Videorc.app')
      const unresolvedExecutablePath = resolve(unresolvedBundlePath, 'Contents/MacOS/Videorc')
      mkdirSync(resolve(unresolvedBundlePath, 'Contents/MacOS'), { recursive: true })
      writeFileSync(unresolvedExecutablePath, '')
      const bundlePath = realpathSync(unresolvedBundlePath)
      const executablePath = realpathSync(unresolvedExecutablePath)
      const aliasBundlePath = resolve(root, 'Videorc-alias.app')
      symlinkSync(unresolvedBundlePath, aliasBundlePath)
      const publication = {
        schemaVersion: 1,
        appPid: 4242,
        executablePath: resolve(aliasBundlePath, 'Contents/MacOS/Videorc'),
        bundlePath: aliasBundlePath,
        token
      }
      const processIdentity = {
        startTime: 'Sat Aug 29 02:34:55 2026',
        executablePath,
        bundlePath
      }
      writeFileSync(path, JSON.stringify(publication), { mode: 0o600 })
      const appOwnership = {
        path,
        token,
        expectedExecutablePath: executablePath,
        expectedBundlePath: bundlePath
      }

      assert.equal(
        await resolveMacosLaunchServicesAppPid({
          appOwnership,
          previewMarker: undefined,
          controller: fakeChild(31337),
          identityProbe: () => processIdentity
        }),
        4242
      )
      assert.deepEqual(appOwnership.processIdentity, processIdentity)
    } finally {
      rmSync(root, { force: true, recursive: true })
    }
  }
)

test('macOS LaunchServices cleanup accepts portable Darwin ownership wire paths', async () => {
  const root = mkdtempSync(resolve(tmpdir(), 'videorc-launch-ownership-test-'))
  const path = resolve(root, 'app-ownership.json')
  const token = 't'.repeat(43)
  const processIdentity = launchServicesProcessIdentity()
  const publication = {
    schemaVersion: 1,
    appPid: 4242,
    executablePath: processIdentity.executablePath,
    bundlePath: processIdentity.bundlePath,
    token
  }
  writeFileSync(path, JSON.stringify(publication), { mode: 0o600 })
  const appOwnership = {
    path,
    token,
    expectedExecutablePath: processIdentity.executablePath,
    expectedBundlePath: processIdentity.bundlePath
  }

  assert.deepEqual(readMacosLaunchServicesAppOwnership(appOwnership), publication)
  assert.equal(
    await resolveMacosLaunchServicesAppPid({
      appOwnership,
      previewMarker: undefined,
      controller: fakeChild(31337),
      identityProbe: () => processIdentity,
      canonicalPath: (value) => value
    }),
    4242
  )
  assert.deepEqual(appOwnership.processIdentity, processIdentity)
  chmodSync(path, 0o644)
  assert.deepEqual(
    readMacosLaunchServicesAppOwnership(appOwnership, { platform: 'win32' }),
    publication
  )
  assert.throws(
    () => readMacosLaunchServicesAppOwnership(appOwnership, { platform: 'darwin' }),
    /must not be accessible by other users/
  )
  chmodSync(path, 0o600)
  assert.throws(
    () => readMacosLaunchServicesAppOwnership({ path, token: 'x'.repeat(43) }),
    /authentication token did not match/
  )
})

test('macOS LaunchServices cleanup signals only a matching captured process identity', async () => {
  const identity = launchServicesProcessIdentity()
  const signals = []
  const probes = [identity, null]

  const result = await terminateMacosLaunchServicesOwnedProcess({
    pid: 4242,
    processIdentity: identity,
    identityProbe: () => probes.shift(),
    signalProcess: (pid, signal) => signals.push({ pid, signal })
  })

  assert.deepEqual(result, { pid: 4242, state: 'terminated', signaled: true })
  assert.deepEqual(signals, [{ pid: 4242, signal: 'SIGTERM' }])
  assert.equal(probes.length, 0)
})

test('a Darwin process mid-exit, "(Videorc)" in ps, counts as exited, not as an unresolvable path', () => {
  const ps = (comm) => () => `52578 Sat Dec  5 13:51:20 2026 ${comm}\n`
  assert.equal(
    probeDarwinProcessIdentity(52578, { execFile: ps('(Videorc)'), platform: 'darwin' }),
    null
  )
  assert.throws(
    () =>
      probeDarwinProcessIdentity(52578, {
        execFile: ps('/no/such/Videorc.app/Contents/MacOS/Videorc'),
        platform: 'darwin'
      }),
    /could not be resolved/
  )
})

test('macOS LaunchServices cleanup treats a reused PID as exited without signaling it', async () => {
  const identity = launchServicesProcessIdentity()
  const signals = []

  const result = await terminateMacosLaunchServicesOwnedProcess({
    pid: 4242,
    processIdentity: identity,
    identityProbe: () => ({
      startTime: 'Sat Aug 29 02:35:01 2026',
      executablePath: '/usr/bin/unrelated',
      bundlePath: null
    }),
    signalProcess: (pid, signal) => signals.push({ pid, signal })
  })

  assert.deepEqual(result, { pid: 4242, state: 'already-exited', signaled: false })
  assert.deepEqual(signals, [])
})

test('macOS LaunchServices cleanup stops waiting when identity changes after SIGTERM', async () => {
  const identity = launchServicesProcessIdentity()
  const replacement = {
    ...identity,
    executablePath: '/Applications/Unrelated.app/Contents/MacOS/Unrelated',
    bundlePath: '/Applications/Unrelated.app'
  }
  const probes = [identity, identity, replacement]
  const signals = []
  let now = 0

  const result = await terminateMacosLaunchServicesOwnedProcess({
    pid: 4242,
    processIdentity: identity,
    identityProbe: () => probes.shift(),
    signalProcess: (pid, signal) => signals.push({ pid, signal }),
    sleep: async () => {
      now += 1
    },
    now: () => now,
    timeoutMs: 10
  })

  assert.deepEqual(result, { pid: 4242, state: 'terminated', signaled: true })
  assert.deepEqual(signals, [{ pid: 4242, signal: 'SIGTERM' }])
  assert.equal(probes.length, 0)
})

test('macOS LaunchServices cleanup fails closed when identity cannot be probed', async () => {
  const signals = []

  await assert.rejects(
    terminateMacosLaunchServicesOwnedProcess({
      pid: 4242,
      processIdentity: launchServicesProcessIdentity(),
      identityProbe: () => {
        throw new Error('process inspection denied')
      },
      signalProcess: (pid, signal) => signals.push({ pid, signal })
    }),
    /process inspection denied/
  )
  assert.deepEqual(signals, [])
})

test('macOS LaunchServices launch rejects a direct non-bundle executable', () => {
  assert.throws(
    () =>
      macosLaunchServicesAppSpawnSpec({
        command: '/usr/local/bin/Videorc',
        platform: 'darwin'
      }),
    /inside a \.app bundle/
  )
})

test('resolveSmokeAppDirs derives isolated dirs from an explicit smoke state dir', () => {
  withCleanSmokeEnv(() => {
    const stateDir = '/tmp/videorc-smoke-state'
    assert.deepEqual(resolveSmokeAppDirs({ env: { VIDEORC_SMOKE_STATE_DIR: stateDir } }), {
      appDataDir: resolve(stateDir, 'app-data'),
      userDataDir: resolve(stateDir, 'user-data')
    })
  })
})

test('smokeAppEnv enables ledger reaping by default for isolated smoke launches', () => {
  withCleanSmokeEnv(() => {
    const stateDir = '/tmp/videorc-smoke-state'
    const env = smokeAppEnv({ VIDEORC_SMOKE_STATE_DIR: stateDir })

    assert.equal(env.VIDEORC_DISABLE_BACKEND_REAP, '0')
    assert.equal(env.VIDEORC_USAGE_STATS, '0')
    assert.equal(env.VIDEORC_STREAM_REPORT_EMAIL, '0')
    assert.equal(env.VIDEORC_LIVE_STATUS, '0')
    assert.equal(env.VIDEORC_SMOKE_PRINT_BACKEND_READY, '1')
    assert.equal(env.VIDEORC_APP_DATA_DIR, resolve(stateDir, 'app-data'))
    assert.equal(env.VIDEORC_USER_DATA_DIR, resolve(stateDir, 'user-data'))
  })
})

test('smokeAppEnv lists the fixture camera for every debug launch (incident 2026-12-09)', () => {
  withCleanSmokeEnv(() => {
    const base = { VIDEORC_SMOKE_STATE_DIR: '/tmp/videorc-smoke-state' }
    assert.equal(smokeAppEnv(base).VIDEORC_FIXTURE_CAMERA, SMOKE_FIXTURE_CAMERA_DIR)
    assert.ok(existsSync(join(SMOKE_FIXTURE_CAMERA_DIR, 'fixture.json')))
    // A run's own fixture wins.
    assert.equal(
      smokeAppEnv({ ...base, VIDEORC_FIXTURE_CAMERA: '/tmp/own-fixture' }).VIDEORC_FIXTURE_CAMERA,
      '/tmp/own-fixture'
    )
    // A packaged build refuses the variable, so it gets none, even one the
    // shell or the run exported.
    assert.equal(
      smokeAppEnv({ ...base, VIDEORC_PACKAGED_SMOKE_TEST: '1' }).VIDEORC_FIXTURE_CAMERA,
      undefined
    )
    process.env.VIDEORC_FIXTURE_CAMERA = '/tmp/shell-fixture'
    assert.equal(smokeAppEnv(base).VIDEORC_FIXTURE_CAMERA, '/tmp/shell-fixture')
    assert.equal(
      smokeAppEnv({ ...base, VIDEORC_PACKAGED_SMOKE_TEST: '1' }).VIDEORC_FIXTURE_CAMERA,
      undefined
    )
    assert.equal(
      smokeAppEnv({
        ...base,
        VIDEORC_PACKAGED_SMOKE_TEST: '1',
        VIDEORC_FIXTURE_CAMERA: '/tmp/own-fixture'
      }).VIDEORC_FIXTURE_CAMERA,
      undefined
    )
    // A run opts out with an empty value, past the shell's too.
    assert.equal(
      'VIDEORC_FIXTURE_CAMERA' in smokeAppEnv({ ...base, VIDEORC_FIXTURE_CAMERA: '' }),
      false
    )
  })
})

test('every smoke launch path carries VIDEORC_SMOKE_RUN=1 (review round 2 of #2999)', () => {
  withCleanSmokeEnv(() => {
    const base = { VIDEORC_SMOKE_STATE_DIR: '/tmp/videorc-smoke-state' }
    // Whatever flags the run passes, and even if it tries to turn it off.
    for (const env of [
      base,
      { ...base, VIDEORC_SMOKE_COMMAND_SERVER: '1' },
      { ...base, VIDEORC_APP: 'gpui' },
      { ...base, VIDEORC_PACKAGED_SMOKE_TEST: '1' },
      { ...base, VIDEORC_SMOKE_RUN: '0' }
    ]) {
      assert.equal(smokeAppEnv(env).VIDEORC_SMOKE_RUN, '1', JSON.stringify(env))
    }
    const childEnv = smokeAppEnv(base)
    // The dev app, a caller's own executable, and the macOS LaunchServices
    // launch all carry it to the app.
    assert.equal(devAppSpawnSpec({ env: childEnv }).options.env.VIDEORC_SMOKE_RUN, '1')
    assert.equal(
      appSpawnSpec({ command: '/tmp/Videorc', env: childEnv }).options.env.VIDEORC_SMOKE_RUN,
      '1'
    )
    const launchServices = macosLaunchServicesAppSpawnSpec({
      command: '/private/tmp/Videorc.app/Contents/MacOS/Videorc',
      env: childEnv,
      requestedEnv: {},
      outputPaths: { stdout: '/private/tmp/o.log', stderr: '/private/tmp/e.log' },
      appOwnership: { path: '/private/tmp/launch.app-ownership.json', token: 'o'.repeat(43) },
      platform: 'darwin'
    })
    assert.ok(launchServices.args.includes('VIDEORC_SMOKE_RUN=1'), launchServices.args.join(' '))
  })
  // launchDevApp builds its child env only through smokeAppEnv, and every
  // spawn spec it chooses takes that env.
  const source = readFileSync(join(import.meta.dirname, 'app-launcher.mjs'), 'utf8')
  assert.match(source, /const childEnv = smokeAppEnv\(env\)/)
  assert.match(source, /macosLaunchServicesAppSpawnSpec\(\{[\s\S]*?env: childEnv/)
  assert.match(source, /appSpawnSpec\(\{ \.\.\.requestedSpawnSpec, env: childEnv \}\)/)
  assert.match(source, /devAppSpawnSpec\(\{ env: childEnv \}\)/)
})

test('smokeAppEnv opts in to real devices only when the run itself asks (incident 2026-12-09)', () => {
  withCleanSmokeEnv(() => {
    const base = { VIDEORC_SMOKE_STATE_DIR: '/tmp/videorc-smoke-state' }
    process.env.VIDEORC_SMOKE_ALLOW_REAL_DEVICES = '1'
    assert.equal(
      'VIDEORC_SMOKE_ALLOW_REAL_DEVICES' in smokeAppEnv(base),
      false,
      'the shell does not count'
    )
    assert.equal(
      smokeAppEnv({ ...base, VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1' })
        .VIDEORC_SMOKE_ALLOW_REAL_DEVICES,
      '1'
    )
    assert.equal(
      'VIDEORC_SMOKE_ALLOW_REAL_DEVICES' in
        smokeAppEnv({ ...base, VIDEORC_SMOKE_ALLOW_REAL_DEVICES: 'true' }),
      false
    )
  })
})

test('smokeAppEnv sends no stream report email unless the run itself asks (plan 237)', () => {
  withCleanSmokeEnv(() => {
    const base = { VIDEORC_SMOKE_STATE_DIR: '/tmp/videorc-smoke-state' }
    process.env.VIDEORC_STREAM_REPORT_EMAIL = '1'
    assert.equal(smokeAppEnv(base).VIDEORC_STREAM_REPORT_EMAIL, '0', 'the shell does not count')
    assert.equal(
      smokeAppEnv({ ...base, VIDEORC_STREAM_REPORT_EMAIL: '1' }).VIDEORC_STREAM_REPORT_EMAIL,
      '1'
    )
  })
})

test('smokeAppEnv sends no live status unless the run itself asks (plan 241)', () => {
  withCleanSmokeEnv(() => {
    const base = { VIDEORC_SMOKE_STATE_DIR: '/tmp/videorc-smoke-state' }
    process.env.VIDEORC_LIVE_STATUS = '1'
    assert.equal(smokeAppEnv(base).VIDEORC_LIVE_STATUS, '0', 'the shell does not count')
    assert.equal(smokeAppEnv({ ...base, VIDEORC_LIVE_STATUS: '1' }).VIDEORC_LIVE_STATUS, '1')
  })
})

test('smokeAppEnv suppresses first-run setup unless the caller explicitly opts in', () => {
  withCleanSmokeEnv(() => {
    const base = { VIDEORC_SMOKE_STATE_DIR: '/tmp/videorc-smoke-state' }
    assert.equal(smokeAppEnv(base).VIDEORC_SMOKE_SKIP_FIRST_RUN, '1')
    // A parent shell must not accidentally make every smoke show setup.
    process.env.VIDEORC_SMOKE_SKIP_FIRST_RUN = '0'
    assert.equal(smokeAppEnv(base).VIDEORC_SMOKE_SKIP_FIRST_RUN, '1')
    assert.equal(
      smokeAppEnv({ ...base, VIDEORC_SMOKE_SKIP_FIRST_RUN: '0' }).VIDEORC_SMOKE_SKIP_FIRST_RUN,
      '0'
    )
  })
})

test('smokeAppEnv reuses the smoke output dir as the default isolated state dir', () => {
  withCleanSmokeEnv(() => {
    const outputDir = '/tmp/videorc-smoke-output'
    const env = smokeAppEnv({ VIDEORC_SMOKE_OUTPUT_DIR: outputDir })

    assert.equal(env.VIDEORC_APP_DATA_DIR, resolve(outputDir, 'app-data'))
    assert.equal(env.VIDEORC_USER_DATA_DIR, resolve(outputDir, 'user-data'))
  })
})

test('smokeAppEnv never inherits state paths from the parent shell', () => {
  withCleanSmokeEnv(() => {
    process.env.VIDEORC_APP_DATA_DIR = '/real/profile/app-data'
    process.env.VIDEORC_USER_DATA_DIR = '/real/profile/user-data'
    process.env.VIDEORC_DATABASE_PATH = '/real/profile/videorc.sqlite3'
    process.env.VIDEORC_SECRETS_PATH = '/real/profile/videorc-secrets.json'
    process.env.VIDEORC_RECORDINGS_DIR = '/real/profile/recordings'
    process.env.VIDEORC_SMOKE_OUTPUT_DIR = '/old/smoke-output'
    process.env.VIDEORC_SMOKE_APP_OWNERSHIP_PATH = '/old/app-ownership.json'
    process.env.VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN = 'old-ownership-token'

    const stateDir = '/tmp/videorc-current-smoke'
    const env = smokeAppEnv({ VIDEORC_SMOKE_STATE_DIR: stateDir })

    assert.equal(env.VIDEORC_APP_DATA_DIR, resolve(stateDir, 'app-data'))
    assert.equal(env.VIDEORC_USER_DATA_DIR, resolve(stateDir, 'user-data'))
    assert.equal(env.VIDEORC_DATABASE_PATH, resolve(stateDir, 'app-data/videorc.sqlite3'))
    assert.equal(env.VIDEORC_SECRETS_PATH, resolve(stateDir, 'app-data/videorc-secrets.json'))
    assert.equal(env.VIDEORC_RECORDINGS_DIR, resolve(stateDir, 'app-data/recordings'))
    assert.equal(env.VIDEORC_SMOKE_OUTPUT_DIR, undefined)
    assert.equal(env.VIDEORC_SMOKE_APP_OWNERSHIP_PATH, undefined)
    assert.equal(env.VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN, undefined)
  })
})

test('smokeAppEnv accepts explicit state paths only inside the current smoke roots', () => {
  withCleanSmokeEnv(() => {
    const stateDir = '/tmp/videorc-current-smoke'
    const env = smokeAppEnv({
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_DATABASE_PATH: resolve(stateDir, 'custom/db.sqlite3'),
      VIDEORC_SECRETS_PATH: resolve(stateDir, 'custom/secrets.json'),
      VIDEORC_RECORDINGS_DIR: resolve(stateDir, 'custom/recordings')
    })

    assert.equal(env.VIDEORC_DATABASE_PATH, resolve(stateDir, 'custom/db.sqlite3'))
    assert.equal(env.VIDEORC_SECRETS_PATH, resolve(stateDir, 'custom/secrets.json'))
    assert.equal(env.VIDEORC_RECORDINGS_DIR, resolve(stateDir, 'custom/recordings'))

    assert.throws(
      () =>
        smokeAppEnv({
          VIDEORC_SMOKE_STATE_DIR: stateDir,
          VIDEORC_DATABASE_PATH: '/real/profile/videorc.sqlite3'
        }),
      /VIDEORC_DATABASE_PATH must be inside/
    )
    assert.throws(
      () =>
        smokeAppEnv({
          VIDEORC_SMOKE_STATE_DIR: stateDir,
          VIDEORC_SECRETS_PATH: '/real/profile/videorc-secrets.json'
        }),
      /VIDEORC_SECRETS_PATH must be inside/
    )
    assert.throws(
      () =>
        smokeAppEnv({
          VIDEORC_SMOKE_STATE_DIR: stateDir,
          VIDEORC_RECORDINGS_DIR: '/real/profile/recordings'
        }),
      /VIDEORC_RECORDINGS_DIR must be inside/
    )
  })
})

test('smokeAppEnv keeps the smoke Trash stand-in inside the run, never inherited', () => {
  withCleanSmokeEnv(() => {
    process.env.VIDEORC_SMOKE_TRASH_DIR = '/old/smoke/trash'
    const stateDir = '/tmp/videorc-current-smoke'

    assert.equal(
      smokeAppEnv({ VIDEORC_SMOKE_STATE_DIR: stateDir }).VIDEORC_SMOKE_TRASH_DIR,
      undefined
    )
    assert.equal(
      smokeAppEnv({
        VIDEORC_SMOKE_STATE_DIR: stateDir,
        VIDEORC_SMOKE_TRASH_DIR: resolve(stateDir, 'trash')
      }).VIDEORC_SMOKE_TRASH_DIR,
      resolve(stateDir, 'trash')
    )
    assert.throws(
      () =>
        smokeAppEnv({
          VIDEORC_SMOKE_STATE_DIR: stateDir,
          VIDEORC_SMOKE_TRASH_DIR: '/Users/someone/.Trash'
        }),
      /VIDEORC_SMOKE_TRASH_DIR must be inside/
    )
  })
})

test('smokeAppEnv keeps a packaged Linux run out of the user desktop entries', () => {
  withCleanSmokeEnv(() => {
    process.env.XDG_DATA_HOME = '/home/someone/.local/share'
    const stateDir = '/tmp/videorc-current-smoke'
    const packaged = { VIDEORC_SMOKE_STATE_DIR: stateDir, VIDEORC_PACKAGED_SMOKE_TEST: '1' }

    assert.equal(
      smokeAppEnv(packaged, { platform: 'linux' }).XDG_DATA_HOME,
      resolve(stateDir, 'app-data/xdg-data')
    )
    // The dev app (pnpm) and other platforms keep the shell's value.
    assert.equal(
      smokeAppEnv({ VIDEORC_SMOKE_STATE_DIR: stateDir }, { platform: 'linux' }).XDG_DATA_HOME,
      '/home/someone/.local/share'
    )
    assert.equal(
      smokeAppEnv(packaged, { platform: 'darwin' }).XDG_DATA_HOME,
      '/home/someone/.local/share'
    )
    assert.equal(
      smokeAppEnv({ ...packaged, XDG_DATA_HOME: resolve(stateDir, 'xdg') }, { platform: 'linux' })
        .XDG_DATA_HOME,
      resolve(stateDir, 'xdg')
    )
    assert.throws(
      () =>
        smokeAppEnv(
          { ...packaged, XDG_DATA_HOME: '/home/someone/.local/share' },
          { platform: 'linux' }
        ),
      /XDG_DATA_HOME must be inside/
    )
  })
})

test('smokeAppEnv preserves explicit app dirs and reaper policy', () => {
  withCleanSmokeEnv(() => {
    process.env.VIDEORC_DISABLE_BACKEND_REAP = '1'
    const env = smokeAppEnv({
      VIDEORC_APP_DATA_DIR: '/custom/app-data',
      VIDEORC_USER_DATA_DIR: '/custom/user-data',
      VIDEORC_DISABLE_BACKEND_REAP: '0',
      VIDEORC_SMOKE_PRINT_BACKEND_READY: '0'
    })

    assert.equal(env.VIDEORC_APP_DATA_DIR, '/custom/app-data')
    assert.equal(env.VIDEORC_USER_DATA_DIR, '/custom/user-data')
    assert.equal(env.VIDEORC_DISABLE_BACKEND_REAP, '0')
    assert.equal(env.VIDEORC_SMOKE_PRINT_BACKEND_READY, '0')
  })
})

test('acceptance launches preserve one owned profile outside evidence only for installed Windows', () => {
  const root = mkdtempSync(resolve(tmpdir(), 'videorc-acceptance-profile-test-'))
  const profileDir = resolve(root, 'profile')
  const evidenceDir = resolve(root, 'evidence')
  mkdirSync(profileDir)
  mkdirSync(evidenceDir)
  const env = {
    VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED: '1',
    VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR: profileDir,
    VIDEORC_WINDOWS_ACCEPTANCE_DIR: evidenceDir,
    VIDEORC_SMOKE_OUTPUT_DIR: resolve(evidenceDir, 'run')
  }
  const ownerProbe = () => ({
    current: 'WORKGROUP\\videorc-user',
    owner: 'workgroup\\VIDEORC-USER'
  })

  assert.equal(
    windowsAcceptanceProfileDir({ env, platform: 'win32', ownerProbe }),
    realpathSync(profileDir)
  )
  assert.deepEqual(resolveSmokeAppDirs({ env, platform: 'win32', ownerProbe }), {
    appDataDir: resolve(realpathSync(profileDir), 'app-data'),
    userDataDir: resolve(realpathSync(profileDir), 'user-data')
  })

  const launchedEnv = smokeAppEnv(env, { platform: 'win32', ownerProbe })
  const canonicalProfileDir = realpathSync(profileDir)
  assert.equal(launchedEnv.VIDEORC_APP_DATA_DIR, resolve(canonicalProfileDir, 'app-data'))
  assert.equal(launchedEnv.VIDEORC_USER_DATA_DIR, resolve(canonicalProfileDir, 'user-data'))
  assert.equal(
    launchedEnv.VIDEORC_DATABASE_PATH,
    resolve(canonicalProfileDir, 'app-data/videorc.sqlite3')
  )
  assert.equal(
    launchedEnv.VIDEORC_SECRETS_PATH,
    resolve(canonicalProfileDir, 'app-data/videorc-secrets.json')
  )
  assert.equal(
    launchedEnv.VIDEORC_RECORDINGS_DIR,
    resolve(canonicalProfileDir, 'app-data/recordings')
  )
})

test('acceptance profile validation rejects unsafe activation, location, and ownership', () => {
  const root = mkdtempSync(resolve(tmpdir(), 'videorc-acceptance-profile-reject-'))
  const evidenceDir = resolve(root, 'evidence')
  const nestedProfileDir = resolve(evidenceDir, 'profile')
  const safeProfileDir = resolve(root, 'profile')
  mkdirSync(evidenceDir)
  mkdirSync(nestedProfileDir)
  mkdirSync(safeProfileDir)
  const owned = () => ({ current: 'DOMAIN\\user', owner: 'DOMAIN\\user' })
  const baseEnv = {
    VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED: '1',
    VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR: safeProfileDir,
    VIDEORC_WINDOWS_ACCEPTANCE_DIR: evidenceDir
  }

  assert.throws(
    () =>
      windowsAcceptanceProfileDir({
        env: { ...baseEnv, VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED: '0' },
        platform: 'win32',
        ownerProbe: owned
      }),
    /acceptance-only/
  )
  assert.throws(
    () =>
      windowsAcceptanceProfileDir({
        env: baseEnv,
        platform: 'darwin',
        ownerProbe: owned
      }),
    /only on Windows/
  )
  assert.throws(
    () =>
      windowsAcceptanceProfileDir({
        env: { ...baseEnv, VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR: 'relative-profile' },
        platform: 'win32',
        ownerProbe: owned
      }),
    /must be absolute/
  )
  assert.throws(
    () =>
      windowsAcceptanceProfileDir({
        env: {
          ...baseEnv,
          VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR: nestedProfileDir
        },
        platform: 'win32',
        ownerProbe: owned
      }),
    /outside the acceptance evidence/
  )
  assert.throws(
    () =>
      windowsAcceptanceProfileDir({
        env: baseEnv,
        platform: 'win32',
        ownerProbe: () => ({ current: 'DOMAIN\\user', owner: 'DOMAIN\\other' })
      }),
    /owned by the current Windows user/
  )
})

test('dev app launch uses explicit cmd.exe without shell argv reconstruction on Windows', () => {
  const windowsSpec = devAppSpawnSpec({
    platform: 'win32',
    env: { ComSpec: 'C:\\Windows\\System32\\cmd.exe' }
  })

  assert.equal(windowsSpec.command, 'C:\\Windows\\System32\\cmd.exe')
  assert.deepEqual(windowsSpec.args, ['/d', '/s', '/c', 'pnpm --filter @videorc/desktop dev'])
  assert.equal(windowsSpec.options.shell, false)
  assert.equal(devAppSpawnOptions({ platform: 'darwin' }).shell, false)
  assert.equal(devAppSpawnOptions({ platform: 'linux' }).shell, false)
  // detached is POSIX-only: on Windows it silently drops the piped output the
  // marker handshake depends on, and there is no process group to signal.
  assert.equal(windowsSpec.options.detached, false)
  assert.equal(devAppSpawnOptions({ platform: 'darwin' }).detached, true)
  assert.equal(devAppSpawnOptions({ platform: 'linux' }).detached, true)
})

test('custom app launch preserves isolated env and targets a packaged executable', () => {
  const spec = appSpawnSpec({
    command: '/Applications/Videorc.app/Contents/MacOS/Videorc',
    cwd: '/Applications/Videorc.app/Contents/MacOS',
    env: { VIDEORC_USER_DATA_DIR: '/tmp/videorc-user-data' },
    platform: 'darwin'
  })

  assert.equal(spec.command, '/Applications/Videorc.app/Contents/MacOS/Videorc')
  assert.deepEqual(spec.args, [])
  assert.equal(spec.options.cwd, '/Applications/Videorc.app/Contents/MacOS')
  assert.equal(spec.options.env.VIDEORC_USER_DATA_DIR, '/tmp/videorc-user-data')
  assert.equal(spec.options.detached, true)
})

test('performance launch uses the exact packaged executable when configured', () => {
  const executable = resolve('/tmp/Videorc.app/Contents/MacOS/Videorc')
  assert.deepEqual(
    performanceAppSpawnSpec({
      VIDEORC_PERF_APP_EXECUTABLE: '/tmp/Videorc.app/Contents/MacOS/Videorc'
    }),
    {
      command: executable,
      args: [],
      cwd: resolve('/tmp/Videorc.app/Contents/MacOS')
    }
  )
  assert.equal(performanceAppSpawnSpec({}), undefined)
})

test('dev app launch failures include the latest child output', () => {
  const message = devAppFailureMessage('Dev app exited before handshake completed', [
    '',
    'vite failed to bind port 5173',
    'electron-vite exited with code 1'
  ])

  assert.match(message, /Dev app exited before handshake completed/)
  assert.match(message, /Last dev app output:/)
  assert.match(message, /vite failed to bind port 5173/)
  assert.match(message, /electron-vite exited with code 1/)
  assert.equal(devAppFailureMessage('plain failure', []), 'plain failure')
})

test('redactMarkerPayload drops handshake payloads from recent output', () => {
  const handshake = '[smoke] backend-ready {"port":4321,"token":"tok-secret-123"}'
  const redacted = redactMarkerPayload(handshake)
  assert.equal(redacted, '[smoke] backend-ready {redacted}')
  assert.equal(redacted.includes('tok-secret-123'), false)

  const prefixed = '2026-12-20 [smoke] preview-motion-ready {"capability":"secret"}'
  const prefixedRedacted = redactMarkerPayload(prefixed)
  assert.equal(prefixedRedacted, '2026-12-20 [smoke] preview-motion-ready {redacted}')
  assert.equal(prefixedRedacted.includes('secret'), false)

  const plain = 'vite ready in 120 ms'
  assert.equal(redactMarkerPayload(plain), plain)
  const note = '[smoke] note some text'
  assert.equal(redactMarkerPayload(note), note)
  const noSpace = '[smoke] backend-ready'
  assert.equal(redactMarkerPayload(noSpace), noSpace)
})

test('line buffering preserves a FIFO hook marker split across stdout chunks', () => {
  const stdoutLines = []
  const stderrLines = []
  const stdout = createLineBuffer((line) => stdoutLines.push(line))
  const stderr = createLineBuffer((line) => stderrLines.push(line))

  const splitAt = Math.floor(TRANSIENT_FIFO_PAUSE_FIRED_MARKER.length / 2)
  stdout.write(`WARN ${TRANSIENT_FIFO_PAUSE_FIRED_MARKER.slice(0, splitAt)}`)
  stderr.write('independent stderr fragment')
  stdout.write(`${TRANSIENT_FIFO_PAUSE_FIRED_MARKER.slice(splitAt)}\r`)
  stdout.write('\nnext stdout line\n')
  stderr.flush()

  assert.deepEqual(stdoutLines, [`WARN ${TRANSIENT_FIFO_PAUSE_FIRED_MARKER}`, 'next stdout line'])
  assert.deepEqual(stderrLines, ['independent stderr fragment'])
  assert.equal(
    stdoutLines.reduce((count, line) => count + countTransientFifoPauseMarkers(line), 0),
    1
  )
})

test(
  'launchDevApp finishes exact process-group cleanup before rejecting a marker timeout',
  { skip: process.platform === 'win32' },
  async () => {
    const descendantScript = `
      process.on('SIGTERM', () => setTimeout(() => process.exit(0), 150))
      setInterval(() => {}, 1_000)
    `
    const fixtureScript = `
      const { spawn } = require('node:child_process')
      spawn(process.execPath, ['-e', ${JSON.stringify(descendantScript)}], { stdio: 'ignore' })
      console.log('launcher-fixture-pid=' + process.pid)
      process.on('SIGTERM', () => setTimeout(() => process.exit(0), 150))
      setInterval(() => {}, 1_000)
    `
    let fixturePid = null

    try {
      let launchError = null
      await assert.rejects(
        launchDevApp({
          timeoutMs: 1_000,
          requiredMarkers: ['never-ready'],
          spawnSpec: {
            command: process.execPath,
            args: ['-e', fixtureScript],
            cwd: process.cwd()
          }
        }),
        (error) => {
          launchError = error
          return /Timed out waiting for \[never-ready\]/.test(error.message)
        }
      )

      const match = /launcher-fixture-pid=(\d+)/.exec(launchError?.message ?? '')
      assert.ok(match, `expected fixture pid in launcher diagnostics: ${launchError?.message}`)
      fixturePid = Number(match[1])
      assert.equal(exactProcessGroupExists(fixturePid), false)
    } finally {
      if (fixturePid && exactProcessGroupExists(fixturePid)) {
        process.kill(-fixturePid, 'SIGKILL')
      }
    }
  }
)

test('GPUI backend readiness enables its smoke server and preserves explicit settings', async () => {
  for (const [kind, setting, expected] of [
    ['gpui', undefined, '1'],
    ['gpui', '0', '0'],
    ['electron', undefined, undefined]
  ]) {
    const launched = await launchDevApp({
      env: { VIDEORC_APP: kind, VIDEORC_SMOKE_COMMAND_SERVER: setting },
      timeoutMs: 2_000,
      requiredMarkers: ['backend-ready'],
      spawnSpec: {
        command: process.execPath,
        args: [
          '-e',
          `
          const assert = require('node:assert/strict')
          assert.equal(process.env.VIDEORC_SMOKE_COMMAND_SERVER, ${JSON.stringify(expected)})
          console.log('[smoke] backend-ready ' + JSON.stringify({ host: '127.0.0.1', port: 43210, token: 'fixture' }))
          setInterval(() => {}, 1_000)
        `
        ],
        cwd: process.cwd()
      }
    })
    await launched.stop()
  }
})

test('launchDevApp rejects a smoke command marker without a capability', async () => {
  const fixtureScript = `
      console.log('[smoke] preview-motion-ready ' + JSON.stringify({ host: '127.0.0.1', port: 43210 }))
      setInterval(() => {}, 1_000)
    `

  await assert.rejects(
    launchDevApp({
      timeoutMs: 2_000,
      requiredMarkers: ['preview-motion-ready'],
      spawnSpec: {
        command: process.execPath,
        args: ['-e', fixtureScript],
        cwd: process.cwd()
      }
    }),
    /Invalid \[smoke\] preview-motion-ready marker:.*per-run capability/
  )
})

test('launchDevApp attaches a caller-held packaged capability before marker validation', async () => {
  const capability = 'x'.repeat(43)
  const fixtureScript = `
      console.log('[smoke] preview-motion-ready ' + JSON.stringify({ host: '127.0.0.1', port: 43210 }))
      setInterval(() => {}, 1_000)
    `
  const launched = await launchDevApp({
    timeoutMs: 2_000,
    requiredMarkers: ['preview-motion-ready'],
    packagedSmokeCommandCapability: capability,
    spawnSpec: {
      command: process.execPath,
      args: ['-e', fixtureScript],
      cwd: process.cwd()
    }
  })

  try {
    assert.deepEqual(launched.connections['preview-motion-ready'], {
      host: '127.0.0.1',
      port: 43210,
      capability
    })
  } finally {
    await launched.stop()
  }
})

test('stopProcess reports a graceful process-group stop', async () => {
  const child = fakeChild(123)
  const signals = []

  const result = await stopProcess(child, {
    signalProcessGroup: (_pid, _child, signal) => signals.push(signal),
    waitForChildExit: async () => {
      child.exitCode = 0
    },
    waitForProcessGroupExit: async () => {
      throw new Error('group wait should not be needed')
    },
    processGroupExists: () => false
  })

  assert.equal(result.state, 'terminated')
  assert.equal(result.childExited, true)
  assert.equal(result.processGroupExited, true)
  assert.equal(result.escalated, false)
  assert.equal(result.forced, false)
  assert.deepEqual(signals, ['SIGTERM'])
})

test('stopProcess skips signaling when the child and process group already exited', async () => {
  const child = fakeChild(234)
  child.exitCode = 0

  const result = await stopProcess(child, {
    beforeStop: () => {
      throw new Error('beforeStop should not run for an exited tree')
    },
    signalProcessGroup: () => {
      throw new Error('an exited tree must not be signaled')
    },
    waitForChildExit: async () => {
      throw new Error('an exited child must not be awaited')
    },
    waitForProcessGroupExit: async () => {
      throw new Error('an exited group must not be awaited')
    },
    processGroupExists: () => false
  })

  assert.deepEqual(result, {
    pid: 234,
    state: 'skipped',
    childExited: true,
    processGroupExited: true,
    escalated: false,
    forced: false,
    signals: []
  })
})

test('stopProcess records injected Windows taskkill semantics as forced', async () => {
  for (const forcedSignalResult of [true, { forced: true }]) {
    const child = fakeChild(345)
    const signals = []

    const result = await stopProcess(child, {
      signalProcessGroup: (_pid, _child, signal) => {
        signals.push(signal)
        return forcedSignalResult
      },
      waitForChildExit: async () => {
        child.signalCode = 'SIGTERM'
      },
      waitForProcessGroupExit: async () => {
        throw new Error('group wait should not be needed')
      },
      processGroupExists: () => false
    })

    assert.equal(result.state, 'force-terminated')
    assert.equal(result.childExited, true)
    assert.equal(result.processGroupExited, true)
    assert.equal(result.escalated, false)
    assert.equal(result.forced, true)
    assert.deepEqual(signals, ['SIGTERM'])
  }
})

test('stopProcess escalates to SIGKILL when the process group survives SIGTERM', async () => {
  const child = fakeChild(456)
  const signals = []
  let groupAlive = true
  let killSent = false

  const result = await stopProcess(child, {
    signalProcessGroup: (_pid, _child, signal) => {
      signals.push(signal)
      killSent = killSent || signal === 'SIGKILL'
    },
    waitForChildExit: async () => {
      if (killSent) {
        child.signalCode = 'SIGKILL'
      }
    },
    waitForProcessGroupExit: async () => {
      if (killSent) {
        groupAlive = false
      }
    },
    processGroupExists: () => groupAlive
  })

  assert.equal(result.state, 'killed')
  assert.equal(result.childExited, true)
  assert.equal(result.processGroupExited, true)
  assert.equal(result.escalated, true)
  assert.equal(result.forced, false)
  assert.deepEqual(signals, ['SIGTERM', 'SIGTERM', 'SIGKILL'])
})

test('stopProcess reports leaked children when SIGKILL cannot finish teardown', async () => {
  const child = fakeChild(789)

  const result = await stopProcess(child, {
    throwOnLeak: false,
    signalProcessGroup: () => {},
    waitForChildExit: async () => {},
    waitForProcessGroupExit: async () => {},
    processGroupExists: () => true
  })

  assert.equal(result.state, 'leaked')
  assert.equal(result.childExited, false)
  assert.equal(result.processGroupExited, false)
  assert.equal(result.escalated, true)
  assert.equal(result.forced, false)

  await assert.rejects(
    stopProcess(fakeChild(790), {
      signalProcessGroup: () => {},
      waitForChildExit: async () => {},
      waitForProcessGroupExit: async () => {},
      processGroupExists: () => true
    }),
    /did not exit after SIGTERM -> SIGTERM -> SIGKILL/
  )
})

// W198: Windows reuses a pid as soon as Node lets go of an exited child's
// handle. A second stop of a long-dead app (the parity sweep's cleanup) asked
// `kill(pid, 0)`, got the stranger now holding that number, and ran
// `taskkill /PID <pid> /T /F` on it and its whole tree.
test('stopProcess never signals an exited Windows child by its (reusable) pid', async () => {
  const child = fakeChild(4321)
  child.exitCode = 0
  const result = await stopProcess(child, {
    platform: 'win32',
    beforeStop: () => {
      throw new Error('beforeStop must not run for an exited Windows child')
    },
    signalProcessGroup: () => {
      throw new Error('taskkill must never reach a pid Windows may have reused')
    },
    waitForChildExit: async () => {
      throw new Error('an exited child must not be awaited')
    },
    waitForProcessGroupExit: async () => {
      throw new Error('an exited child must not be awaited')
    },
    // The number is alive again: some other process holds it now.
    processGroupExists: () => true
  })
  assert.equal(result.state, 'skipped')
  assert.equal(result.processGroupExited, true)
  assert.deepEqual(result.signals, [])
})

test('stopProcess stops signalling a Windows child once it has exited, even if its pid answers', async () => {
  const child = fakeChild(4322)
  const signals = []
  const result = await stopProcess(child, {
    platform: 'win32',
    signalProcessGroup: (_pid, _child, signal) => {
      signals.push(signal)
      return false
    },
    waitForChildExit: async () => {
      child.exitCode = 1
    },
    waitForProcessGroupExit: async () => {
      throw new Error('no group wait after the child exited on Windows')
    },
    processGroupExists: () => true
  })
  assert.equal(result.state, 'terminated')
  assert.deepEqual(signals, ['SIGTERM'])
})

test('stopProcess keeps the POSIX group check after the child exits', async () => {
  const child = fakeChild(4323)
  child.exitCode = 0
  const signals = []
  let groupAlive = true
  const result = await stopProcess(child, {
    platform: 'linux',
    signalProcessGroup: (_pid, _child, signal) => {
      signals.push(signal)
      if (signal === 'SIGKILL') groupAlive = false
    },
    waitForChildExit: async () => {},
    waitForProcessGroupExit: async () => {},
    processGroupExists: () => groupAlive
  })
  assert.equal(result.state, 'killed')
  assert.deepEqual(signals, ['SIGTERM', 'SIGTERM', 'SIGKILL'])
})

function fakeChild(pid) {
  return { pid, exitCode: null, signalCode: null }
}

function launchServicesProcessIdentity() {
  return {
    startTime: 'Sat Aug 29 02:34:55 2026',
    executablePath: '/private/tmp/Videorc.app/Contents/MacOS/Videorc',
    bundlePath: '/private/tmp/Videorc.app'
  }
}

function exactProcessGroupExists(pid) {
  try {
    process.kill(-pid, 0)
    return true
  } catch (error) {
    return error?.code === 'EPERM'
  }
}

function withCleanSmokeEnv(callback) {
  const previous = new Map(SMOKE_ENV_KEYS.map((key) => [key, process.env[key]]))
  try {
    for (const key of SMOKE_ENV_KEYS) {
      delete process.env[key]
    }
    callback()
  } finally {
    for (const [key, value] of previous) {
      if (value === undefined) {
        delete process.env[key]
      } else {
        process.env[key] = value
      }
    }
  }
}

test('dev backend prebuild builds the whole backend package unless opted out', () => {
  const spec = devBackendPrebuildSpec({ env: {}, platform: 'linux' })
  assert.deepEqual(spec.args, ['build', '-p', 'videorc-backend'])
  assert.equal(spec.command, 'cargo')
  // Linux leaves room for a cold rebuild after `cargo test` (20 min 05 s on ogre).
  assert.equal(spec.timeoutMs, 45 * 60 * 1000)
  assert.equal(devBackendPrebuildSpec({ env: {}, platform: 'darwin' }).timeoutMs, 20 * 60 * 1000)
  assert.equal(
    devBackendPrebuildSpec({ env: { VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS: '1000' } }).timeoutMs,
    1000
  )
  assert.equal(
    devBackendPrebuildSpec({
      env: { VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS: 'nope' },
      platform: 'darwin'
    }).timeoutMs,
    20 * 60 * 1000
  )
  assert.equal(
    devBackendPrebuildSpec({
      env: { VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS: 'nope' },
      platform: 'linux'
    }).timeoutMs,
    45 * 60 * 1000
  )
  assert.equal(devBackendPrebuildSpec({ env: { VIDEORC_SMOKE_SKIP_PREBUILD: '1' } }), null)
  assert.equal(devBackendPrebuildSpec({ env: {}, platform: 'win32' }).command, 'cargo.exe')
  assert.deepEqual(
    devBackendPrebuildSpec({ env: { VIDEORC_DEV_BACKEND_PROFILE: 'release' } }).args,
    ['build', '--release', '-p', 'videorc-backend']
  )
})

test('dev backend prebuild failures name the compile race instead of GPU noise', () => {
  const spec = devBackendPrebuildSpec({ env: {}, platform: 'linux' })
  assert.equal(devBackendPrebuildFailure(spec, { status: 0, signal: null, error: undefined }), null)
  const timedOut = devBackendPrebuildFailure(spec, {
    status: null,
    signal: 'SIGTERM',
    error: Object.assign(new Error('spawnSync cargo ETIMEDOUT'), { code: 'ETIMEDOUT' }),
    stderrTail: ['   Compiling videorc-backend v0.1.0']
  })
  assert.match(
    timedOut,
    /Backend still compiling after 2700s; run `cargo build -p videorc-backend` first/
  )
  assert.match(timedOut, /Compiling videorc-backend/)
  const failed = devBackendPrebuildFailure(spec, {
    status: 101,
    signal: null,
    error: undefined,
    stderrTail: ['error[E0425]: cannot find value']
  })
  assert.match(failed, /Backend prebuild failed .*exited 101/)
  assert.match(failed, /E0425/)
  const missing = devBackendPrebuildFailure(spec, {
    status: null,
    signal: null,
    error: new Error('spawnSync cargo ENOENT')
  })
  assert.match(missing, /could not start/)
})

test('debug-only backend env refuses the release dev backend, which would call the real service or run signed out', async () => {
  const fake = { VIDEORC_DISCORD_API_BASE_URL: 'http://127.0.0.1:4555' }
  const refusal = releaseBackendFakeOriginRefusal(fake, { VIDEORC_DEV_BACKEND_PROFILE: 'release' })
  assert.match(refusal, /VIDEORC_DISCORD_API_BASE_URL only works with the debug backend/)
  assert.match(
    releaseBackendFakeOriginRefusal(
      {
        VIDEORC_DEV_BACKEND_PROFILE: 'release',
        VIDEORC_YOUTUBE_API_BASE_URL: 'http://127.0.0.1:1'
      },
      {}
    ),
    /VIDEORC_YOUTUBE_API_BASE_URL/
  )
  // The Videorc API origin and the mock account are debug-only too (videorc_api.rs, account.rs).
  assert.match(
    releaseBackendFakeOriginRefusal(
      { VIDEORC_DEV_BACKEND_PROFILE: 'release', VIDEORC_API_BASE_URL: 'http://127.0.0.1:1' },
      {}
    ),
    /VIDEORC_API_BASE_URL only works with the debug backend.*calls the real Videorc API/
  )
  assert.match(
    releaseBackendFakeOriginRefusal(
      { VIDEORC_MOCK_ACCOUNT: 'baseline' },
      {
        VIDEORC_DEV_BACKEND_PROFILE: 'release'
      }
    ),
    /VIDEORC_MOCK_ACCOUNT only works with the debug backend.*runs signed out/
  )
  assert.match(
    releaseBackendFakeOriginRefusal(
      {
        VIDEORC_DEV_BACKEND_PROFILE: 'release',
        VIDEORC_API_BASE_URL: 'http://127.0.0.1:1',
        VIDEORC_MOCK_ACCOUNT: 'baseline'
      },
      {}
    ),
    /VIDEORC_API_BASE_URL, VIDEORC_MOCK_ACCOUNT .*calls the real Videorc API and runs signed out/
  )
  // Plan 260 S1.5a: the chat image fake host is debug-only too.
  assert.match(
    releaseBackendFakeOriginRefusal(
      {
        VIDEORC_DEV_BACKEND_PROFILE: 'release',
        VIDEORC_CHAT_IMAGE_FAKE_ORIGIN: 'http://127.0.0.1:1'
      },
      {}
    ),
    /VIDEORC_CHAT_IMAGE_FAKE_ORIGIN only works with the debug backend/
  )
  assert.equal(releaseBackendFakeOriginRefusal({ VIDEORC_MOCK_ACCOUNT: 'baseline' }, {}), null)
  // Debug backend, or no fake origin: launch as before.
  assert.equal(releaseBackendFakeOriginRefusal(fake, {}), null)
  assert.equal(
    releaseBackendFakeOriginRefusal(fake, { VIDEORC_DEV_BACKEND_PROFILE: 'debug' }),
    null
  )
  assert.equal(
    releaseBackendFakeOriginRefusal({}, { VIDEORC_DEV_BACKEND_PROFILE: 'release' }),
    null
  )
  // launchDevApp refuses before spawning anything.
  await assert.rejects(
    launchDevApp({ env: { ...fake, VIDEORC_DEV_BACKEND_PROFILE: 'release' }, timeoutMs: 1000 }),
    /only works with the debug backend/
  )
})

// Cloud test lane 3 F4: the synchronous prebuild blocked the smoke's own
// event loop, so an in-process HTTP server (the fake cloud web) went deaf.
test('the async dev backend prebuild keeps the event loop running and names its failures', async () => {
  const nodeSpec = (script, timeoutMs = 10_000) => ({
    command: process.execPath,
    args: ['-e', script],
    cwd: tmpdir(),
    timeoutMs
  })
  // A stand-in slot: the real one waits while other sessions hold both of this
  // machine's build slots, and the file then never finishes. It still proves
  // every build runs inside a slot, with the launch's env and log.
  const slotCalls = []
  let inSlot = false
  const buildSlot = async (fn, options) => {
    slotCalls.push(options)
    inSlot = true
    try {
      return await fn()
    } finally {
      inSlot = false
    }
  }
  const prebuild = (options) =>
    prebuildDevBackend({
      buildSlot,
      ...options,
      spec: {
        ...options.spec,
        // The child starts only inside the slot.
        get command() {
          assert.ok(inSlot, 'the prebuild runs inside a build slot')
          return options.spec.command
        }
      }
    })
  let ticks = 0
  const ticker = setInterval(() => {
    ticks += 1
  }, 20)
  const lines = []
  const onLine = (line) => lines.push(line)
  try {
    const built = await prebuild({
      spec: nodeSpec('console.log("Finished dev profile"); setTimeout(() => {}, 300)'),
      env: process.env,
      onLine
    })
    assert.equal(built, null)
    assert.equal(slotCalls.length, 1)
    assert.equal(slotCalls[0].env, process.env)
    assert.equal(slotCalls[0].log, onLine)
    assert.ok(ticks >= 5, `the event loop ticked ${ticks} times while the prebuild ran`)
    assert.ok(lines.some((line) => line.includes('Finished dev profile')))
    assert.ok(lines.at(-1).startsWith('[smoke:prebuild] backend built in '))
  } finally {
    clearInterval(ticker)
  }

  const failed = await prebuild({
    spec: nodeSpec('console.error("error[E0425]: cannot find value"); process.exit(101)')
  })
  assert.match(failed, /Backend prebuild failed .*exited 101/)
  assert.match(failed, /E0425/)
  const timedOut = await prebuild({ spec: nodeSpec('setTimeout(() => {}, 10_000)', 200) })
  assert.match(timedOut, /Backend still compiling after 0s/)
  const missing = await prebuild({
    spec: { command: 'videorc-no-such-cargo', args: [], cwd: tmpdir(), timeoutMs: 5_000 }
  })
  assert.match(missing, /could not start/)
  assert.equal(slotCalls.length, 4, 'every build took a slot')
  assert.equal(await prebuildDevBackend({ spec: null, buildSlot }), null, 'opted out')
  assert.equal(slotCalls.length, 4, 'an opted-out prebuild takes no slot')
})

const repoRoot = resolve(import.meta.dirname, '..', '..')

// Plan 260 S2.5: VIDEORC_APP picks the app; Phase 3 gave the GPUI app its launch path.
test('VIDEORC_APP picks electron or gpui, and gpui launches its own binary built with the backend', () => {
  assert.equal(smokeAppKind({}), 'electron')
  assert.equal(smokeAppKind({ VIDEORC_APP: '' }), 'electron')
  assert.equal(smokeAppKind({ VIDEORC_APP: 'electron' }), 'electron')
  assert.equal(smokeAppKind({ VIDEORC_APP: 'gpui' }), 'gpui')
  assert.equal(smokeAppIsGpui({ VIDEORC_APP: 'gpui' }), true)
  assert.throws(
    () => smokeAppKind({ VIDEORC_APP: 'rust' }),
    /must be "electron" \(the default\) or "gpui", not "rust"/
  )
  assert.equal(smokeAppLaunchRefusal({}, {}), null)
  assert.equal(smokeAppLaunchRefusal({ VIDEORC_APP: 'gpui' }, {}), null)
  assert.throws(() => smokeAppLaunchRefusal({ VIDEORC_APP: 'rust' }, {}), /not "rust"/)

  const gpui = devAppSpawnSpec({ env: { VIDEORC_APP: 'gpui' }, platform: 'darwin' })
  assert.equal(gpui.command, join(repoRoot, 'target', 'debug', 'Videorc'))
  assert.deepEqual(gpui.args, [])
  assert.equal(gpui.options.shell, false)
  assert.equal(
    gpuiAppBinaryPath({ env: { VIDEORC_DEV_BACKEND_PROFILE: 'release' }, platform: 'win32' }),
    join(repoRoot, 'target', 'release', 'Videorc.exe')
  )
  assert.deepEqual(
    devBackendPrebuildSpec({ env: { VIDEORC_APP: 'gpui' }, platform: 'darwin' }).args,
    ['build', '-p', 'videorc-backend', '-p', 'videorc-app']
  )
  assert.deepEqual(devBackendPrebuildSpec({ env: {}, platform: 'darwin' }).args, [
    'build',
    '-p',
    'videorc-backend'
  ])
})
