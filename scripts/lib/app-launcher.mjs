// Shared dev-app launcher for harnesses that need a real backend connection.
//
// Spawns `pnpm --filter @videorc/desktop dev`, parses the `[smoke] <marker> {json}`
// handshake lines the main process prints, and resolves once every required marker has
// been seen. Factored out of the per-smoke launch boilerplate so the real-source
// baseline harness (and future honest-gate harnesses) reuse one battle-tested
// launch/teardown path.
//
// Harnesses default to isolated app/user data and ledger reaping. Product launches
// still use the normal app data path unless a smoke explicitly opts into this helper.

import { execFileSync, spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import {
  closeSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readSync,
  realpathSync,
  statSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import {
  basename,
  dirname,
  isAbsolute,
  join,
  posix,
  relative,
  resolve,
  sep,
  win32
} from 'node:path'

import './smoke-env.mjs'
import { appRunLockHeld, requireAppRunLock } from './app-run-lock.mjs'
import {
  acquireHostSmokeLock,
  hostSmokeLockHeld,
  waitForHostMemory,
  waitWhileVideorcLive,
  withBuildSlot
} from './host-lock.mjs'

import { spawnProcessGroup } from './process-group.mjs'
import { ALLOW_REAL_DEVICES_ENV, SMOKE_RUN_ENV } from './smoke-fixture-devices.mjs'
import { createStopHangTrap } from './stop-hang-trap.mjs'

import { assertSmokeCommandConnection } from './smoke-command-client.mjs'

export const repoRoot = resolve(import.meta.dirname, '..', '..')

const MARKER_PREFIX = '[smoke] '
const LAUNCH_SERVICES_COMPUTED_ENV_NAMES = [
  'VIDEORC_APP_DATA_DIR',
  'VIDEORC_DATABASE_PATH',
  'VIDEORC_DISABLE_BACKEND_REAP',
  'VIDEORC_RECORDINGS_DIR',
  'VIDEORC_SECRETS_PATH',
  'VIDEORC_SMOKE_PRINT_BACKEND_READY',
  'VIDEORC_SMOKE_SKIP_FIRST_RUN',
  'VIDEORC_SMOKE_APP_OWNERSHIP_PATH',
  'VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN',
  // Set by smokeAppEnv only when the run itself opts in.
  'VIDEORC_SMOKE_ALLOW_REAL_DEVICES',
  // Set by smokeAppEnv on every launch: the apps withhold device defaults.
  'VIDEORC_SMOKE_RUN',
  'VIDEORC_USER_DATA_DIR'
]

const LAUNCH_SERVICES_OWNERSHIP_WAIT_MS = 30_000

/**
 * Resolve the explicit packaged executable used by performance scenarios.
 * The returned shape can be passed directly to `launchDevApp({ spawnSpec })`.
 */
export function performanceAppSpawnSpec(env = process.env) {
  const executable = smokeEnvValue(env, 'VIDEORC_PERF_APP_EXECUTABLE')
  if (!executable) return undefined
  const command = resolve(executable)
  return { command, args: [], cwd: dirname(command) }
}

/**
 * Turns arbitrary text-stream chunks into complete lines. stdout and stderr
 * need separate instances: a trailing fragment from one stream must never be
 * joined to the next chunk delivered by the other.
 */
export function createLineBuffer(onLine) {
  let remainder = ''

  const emit = (line) => {
    onLine(line.endsWith('\r') ? line.slice(0, -1) : line)
  }

  return {
    write(text) {
      const lines = `${remainder}${text}`.split('\n')
      remainder = lines.pop() ?? ''
      for (const line of lines) emit(line)
    },
    flush() {
      if (!remainder) return
      const line = remainder
      remainder = ''
      emit(line)
    }
  }
}

export function windowsAcceptanceProfileDir({
  env = {},
  platform = process.platform,
  ownerProbe = windowsPathOwnerProbe
} = {}) {
  const configured = explicitSmokeEnvValue(env, 'VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR')
  if (!configured) return undefined

  if (env.VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED !== '1') {
    throw new Error(
      'VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR is acceptance-only and requires VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED=1.'
    )
  }
  if (platform !== 'win32') {
    throw new Error('VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR is supported only on Windows.')
  }
  if (!isAbsolute(configured)) {
    throw new Error('VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR must be absolute.')
  }

  const profileDir = realpathSync(resolve(configured))
  if (!statSync(profileDir).isDirectory()) {
    throw new Error('VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR must name an existing directory.')
  }

  const evidenceValue =
    explicitSmokeEnvValue(env, 'VIDEORC_WINDOWS_ACCEPTANCE_DIR') ??
    explicitSmokeEnvValue(env, 'VIDEORC_SMOKE_OUTPUT_DIR')
  if (!evidenceValue || !isAbsolute(evidenceValue)) {
    throw new Error(
      'A preserved acceptance profile requires an absolute VIDEORC_WINDOWS_ACCEPTANCE_DIR or VIDEORC_SMOKE_OUTPUT_DIR.'
    )
  }
  const evidenceDir = realpathSync(resolve(evidenceValue))
  if (pathsOverlap(profileDir, evidenceDir)) {
    throw new Error(
      'VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR must be outside the acceptance evidence directory.'
    )
  }

  const ownership = ownerProbe(profileDir)
  const current = ownership?.current?.trim().toLocaleLowerCase('en-US')
  const owner = ownership?.owner?.trim().toLocaleLowerCase('en-US')
  if (!current || !owner || current !== owner) {
    throw new Error(
      'VIDEORC_WINDOWS_ACCEPTANCE_PROFILE_DIR must be owned by the current Windows user.'
    )
  }
  return profileDir
}

export function resolveSmokeAppDirs({
  env = {},
  statePrefix = 'videorc-smoke',
  platform = process.platform,
  ownerProbe
} = {}) {
  const acceptanceProfileDir = windowsAcceptanceProfileDir({ env, platform, ownerProbe })
  const stateDir =
    explicitSmokeEnvValue(env, 'VIDEORC_SMOKE_STATE_DIR') ??
    explicitSmokeEnvValue(env, 'VIDEORC_SMOKE_OUTPUT_DIR')
  const appDataDir =
    acceptanceProfileDir === undefined
      ? (explicitSmokeEnvValue(env, 'VIDEORC_APP_DATA_DIR') ??
        (stateDir
          ? join(resolve(stateDir), 'app-data')
          : mkdtempSync(join(tmpdir(), `${statePrefix}-app-data-`))))
      : join(acceptanceProfileDir, 'app-data')
  const userDataDir =
    acceptanceProfileDir === undefined
      ? (explicitSmokeEnvValue(env, 'VIDEORC_USER_DATA_DIR') ??
        (stateDir
          ? join(resolve(stateDir), 'user-data')
          : mkdtempSync(join(tmpdir(), `${statePrefix}-user-data-`))))
      : join(acceptanceProfileDir, 'user-data')
  return { appDataDir, userDataDir }
}

export function smokeAppEnv(env = {}, options = {}) {
  const acceptanceProfileDir = windowsAcceptanceProfileDir({
    env,
    platform: options.platform,
    ownerProbe: options.ownerProbe
  })
  const { appDataDir, userDataDir } = resolveSmokeAppDirs({
    env,
    statePrefix: options.statePrefix,
    platform: options.platform,
    ownerProbe: options.ownerProbe
  })
  const explicitStateDir = explicitSmokeEnvValue(env, 'VIDEORC_SMOKE_STATE_DIR')
  const explicitOutputDir = explicitSmokeEnvValue(env, 'VIDEORC_SMOKE_OUTPUT_DIR')
  const isolationRoots = acceptanceProfileDir
    ? [acceptanceProfileDir]
    : Array.from(
        new Set(
          [explicitStateDir, explicitOutputDir, appDataDir, userDataDir]
            .filter(Boolean)
            .map((path) => resolve(path))
        )
      )
  const result = {
    ...process.env,
    ...env,
    VIDEORC_SMOKE_PRINT_BACKEND_READY:
      smokeEnvValue(env, 'VIDEORC_SMOKE_PRINT_BACKEND_READY') ?? '1',
    VIDEORC_DISABLE_BACKEND_REAP: smokeEnvValue(env, 'VIDEORC_DISABLE_BACKEND_REAP') ?? '0',
    // Every isolated profile is a new install: a smoke that records or goes
    // live must not reach the anonymous usage stats unless a run asks to.
    VIDEORC_USAGE_STATS: smokeEnvValue(env, 'VIDEORC_USAGE_STATS') ?? '0',
    // Plan 237: a smoke that goes live must never email the signed-in
    // account a stream report unless the run itself asks to: a value left
    // exported in the shell does not count.
    VIDEORC_STREAM_REPORT_EMAIL: explicitSmokeEnvValue(env, 'VIDEORC_STREAM_REPORT_EMAIL') ?? '0',
    VIDEORC_LIVE_STATUS: explicitSmokeEnvValue(env, 'VIDEORC_LIVE_STATUS') ?? '0',
    VIDEORC_SMOKE_SKIP_FIRST_RUN: env.VIDEORC_SMOKE_SKIP_FIRST_RUN ?? '1',
    VIDEORC_APP_DATA_DIR: appDataDir,
    VIDEORC_USER_DATA_DIR: userDataDir,
    // Isolating Electron userData is NOT enough: the backend resolves its own
    // state (sqlite + secrets) to ~/Library/Application Support/Videorc unless
    // these envs override it. Without them every "isolated" smoke backend reads
    // and writes the REAL user profile — 2026-07-01 this filled the user's DB
    // with smoke test-pattern sessions and their preview showed the smoke's
    // bars. Full isolation or none.
    VIDEORC_DATABASE_PATH: isolatedSmokePath(
      env,
      'VIDEORC_DATABASE_PATH',
      join(appDataDir, 'videorc.sqlite3'),
      isolationRoots
    ),
    VIDEORC_SECRETS_PATH: isolatedSmokePath(
      env,
      'VIDEORC_SECRETS_PATH',
      join(appDataDir, 'videorc-secrets.json'),
      isolationRoots
    ),
    VIDEORC_RECORDINGS_DIR: isolatedSmokePath(
      env,
      'VIDEORC_RECORDINGS_DIR',
      join(appDataDir, 'recordings'),
      isolationRoots
    )
  }
  // These are generated per LaunchServices invocation below. Never inherit a
  // stale ownership endpoint into a direct/dev launch.
  delete result.VIDEORC_SMOKE_APP_OWNERSHIP_PATH
  delete result.VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN
  // Ambient smoke roots are just as unsafe as ambient state-file overrides:
  // a parent shell must not silently redirect a new harness into an older run.
  if (!explicitStateDir) delete result.VIDEORC_SMOKE_STATE_DIR
  if (!explicitOutputDir) delete result.VIDEORC_SMOKE_OUTPUT_DIR
  // The smoke Trash stand-in (plan 209 S16) lives in this run's own state, or
  // nowhere: a Library delete in any other smoke still reaches the real Trash.
  const smokeTrashDir = explicitSmokeEnvValue(env, 'VIDEORC_SMOKE_TRASH_DIR')
  if (smokeTrashDir) {
    result.VIDEORC_SMOKE_TRASH_DIR = isolatedSmokePath(
      env,
      'VIDEORC_SMOKE_TRASH_DIR',
      smokeTrashDir,
      isolationRoots
    )
  } else {
    delete result.VIDEORC_SMOKE_TRASH_DIR
  }
  // Smokes never open a real camera or microphone unless the run opts in
  // (incident 2026-12-09): the apps' device pickers take only fixture devices,
  // so every debug launch lists the fixture camera unless the run names its
  // own (or opts out with an empty value); packaged builds refuse it, so they
  // get none. The opt-in counts only when the run itself passes it: a value
  // left exported in the shell does not (as VIDEORC_STREAM_REPORT_EMAIL).
  // Every launch through here is a smoke run, whatever flags it passes: both
  // apps withhold their first camera and microphone for it (dev builds).
  result[SMOKE_RUN_ENV] = '1'
  const fixtureCamera = smokeFixtureCameraDir(env, result)
  if (fixtureCamera) result.VIDEORC_FIXTURE_CAMERA = fixtureCamera
  else delete result.VIDEORC_FIXTURE_CAMERA
  if (explicitSmokeEnvValue(env, ALLOW_REAL_DEVICES_ENV) === '1')
    result[ALLOW_REAL_DEVICES_ENV] = '1'
  else delete result[ALLOW_REAL_DEVICES_ENV]
  // A packaged Linux build started through its AppImage writes the user's
  // videorc.desktop and icon under XDG_DATA_HOME, aimed at the AppImage it ran
  // from: a smoke of a scratch AppImage left the real app menu entry and the
  // videorc:// handler pointing at a file the run then deleted. Keep them in
  // the run. The dev app writes none, and its pnpm launch reads its own paths
  // from XDG_DATA_HOME, so only packaged launches move. XDG_CONFIG_HOME stays
  // shared: Electron's appData there holds the global owned-process ledger,
  // and `xdg-mime` re-asserts the same `x-scheme-handler/videorc` line every
  // real launch writes.
  if (
    (options.platform ?? process.platform) === 'linux' &&
    result.VIDEORC_PACKAGED_SMOKE_TEST === '1'
  ) {
    result.XDG_DATA_HOME = isolatedSmokePath(
      env,
      'XDG_DATA_HOME',
      join(appDataDir, 'xdg-data'),
      isolationRoots
    )
  }
  return result
}

/** The committed fixture camera (`scripts/fixtures/camera-background`). */
export const SMOKE_FIXTURE_CAMERA_DIR = join(repoRoot, 'scripts', 'fixtures', 'camera-background')

/**
 * The fixture camera directory a smoke launch gets, or undefined for none:
 * none for a packaged build (it refuses the variable), none when the run
 * passes an empty value, else the run's own value (`env`), the shell's
 * (`merged`), or the committed fixture.
 */
export function smokeFixtureCameraDir(env, merged = env) {
  if (merged.VIDEORC_PACKAGED_SMOKE_TEST === '1') return undefined
  if (Object.prototype.hasOwnProperty.call(env, 'VIDEORC_FIXTURE_CAMERA')) {
    const own = String(env.VIDEORC_FIXTURE_CAMERA ?? '').trim()
    return own || undefined
  }
  const inherited =
    typeof merged.VIDEORC_FIXTURE_CAMERA === 'string' ? merged.VIDEORC_FIXTURE_CAMERA.trim() : ''
  return inherited || SMOKE_FIXTURE_CAMERA_DIR
}

function isolatedSmokePath(env, name, fallback, roots) {
  const explicitPath = explicitSmokeEnvValue(env, name)
  if (!explicitPath) return resolve(fallback)
  const candidate = resolve(explicitPath)
  if (!isPathInsideAnyRoot(candidate, roots)) {
    throw new Error(`${name} must be inside this smoke run's isolated state directories.`)
  }
  return candidate
}

function isPathInsideAnyRoot(candidate, roots) {
  if (!isAbsolute(candidate)) return false
  return roots.some((root) => {
    const relativePath = relative(resolve(root), candidate)
    return (
      relativePath.length > 0 &&
      relativePath !== '..' &&
      !relativePath.startsWith(`..${sep}`) &&
      !isAbsolute(relativePath)
    )
  })
}

function pathsOverlap(left, right) {
  const leftPath = resolve(left)
  const rightPath = resolve(right)
  if (leftPath === rightPath) return true
  return isPathInsideOrEqual(leftPath, rightPath) || isPathInsideOrEqual(rightPath, leftPath)
}

function isPathInsideOrEqual(candidate, root) {
  const relativePath = relative(resolve(root), resolve(candidate))
  return (
    relativePath === '' ||
    (relativePath !== '..' && !relativePath.startsWith(`..${sep}`) && !isAbsolute(relativePath))
  )
}

function windowsPathOwnerProbe(path) {
  const literalPath = path.replaceAll("'", "''")
  const script =
    `$current=[System.Security.Principal.WindowsIdentity]::GetCurrent().Name;` +
    `$owner=(Get-Acl -LiteralPath '${literalPath}').Owner;` +
    `[Console]::Out.Write($current + [Environment]::NewLine + $owner)`
  const encoded = Buffer.from(script, 'utf16le').toString('base64')
  const output = execFileSync(
    'powershell.exe',
    ['-NoProfile', '-NonInteractive', '-EncodedCommand', encoded],
    {
      encoding: 'utf8',
      windowsHide: true
    }
  )
  const [current, owner] = output.trim().split(/\r?\n/, 2)
  return { current, owner }
}

function explicitSmokeEnvValue(env, name) {
  const value = Object.prototype.hasOwnProperty.call(env, name) ? env[name] : undefined
  return typeof value === 'string' && value.trim() ? value : undefined
}

function smokeEnvValue(env, name) {
  const value = env[name] ?? process.env[name]
  return typeof value === 'string' && value.trim() ? value : undefined
}

/**
 * Plan 260 S2.5 (from plan 220 S2.5b): which app the launcher runs.
 * `VIDEORC_APP=electron` (the default, also when unset or empty) is the dev
 * chain; `VIDEORC_APP=gpui` is the GPUI app (`apps/videorc`, plan 260 S2.1).
 * It is the one switch every launcher-based smoke honours. Any other value is
 * refused by name rather than silently running Electron.
 */
export function smokeAppKind(env = process.env) {
  const value = env.VIDEORC_APP
  if (value === undefined || value === '' || value === 'electron') return 'electron'
  if (value === 'gpui') return 'gpui'
  throw new Error(
    `VIDEORC_APP must be "electron" (the default) or "gpui", not ${JSON.stringify(value)}.`
  )
}

/** Whether the smokes drive the GPUI app (`VIDEORC_APP=gpui`). */
export function smokeAppIsGpui(env = process.env) {
  return smokeAppKind(env) === 'gpui'
}

/**
 * Why `launchDevApp` must not start the app `VIDEORC_APP` names, or null.
 * Both apps launch now (plan 260 Phase 3 gave the GPUI app its path); an
 * unknown `VIDEORC_APP` still throws in `smokeAppKind`. Pure for the unit
 * test.
 */
export function smokeAppLaunchRefusal(env = {}, processEnv = process.env) {
  smokeAppKind({ ...processEnv, ...env })
  return null
}

/**
 * The GPUI app's dev binary (`cargo build -p videorc-app`), in the profile
 * the backend is built in, so the app finds its backend beside it.
 * VIDEORC_GPUI_APP_BINARY names a prebuilt one instead (the compile
 * sentinel's `~/cloud-test/gpui-builds/latest/Videorc`, its backend beside
 * it), and then nothing is built.
 */
export function gpuiAppBinaryPath({ env = process.env, platform = process.platform } = {}) {
  if (env?.VIDEORC_GPUI_APP_BINARY) return env.VIDEORC_GPUI_APP_BINARY
  const profile = env?.VIDEORC_DEV_BACKEND_PROFILE === 'release' ? 'release' : 'debug'
  return join(repoRoot, 'target', profile, platform === 'win32' ? 'Videorc.exe' : 'Videorc')
}

// --- The GPUI app's files, by platform (plan 260 WC-4.1; gpui-windows-launch.mjs has
// the Windows gate plan built on them).
const pathApi = (platform) => (platform === 'win32' ? win32 : posix)

/** The three executables, by platform (`.exe` on Windows: Node cannot run a bare name there). */
export function gpuiBinaryNames(platform = process.platform) {
  const ext = platform === 'win32' ? '.exe' : ''
  return { app: `Videorc${ext}`, backend: `videorc-backend${ext}`, mcp: `videorc-mcp${ext}` }
}

/** Where the backend and the MCP bridge must be, given the app binary. */
export function gpuiSiblingPaths({ binary, platform = process.platform }) {
  const api = pathApi(platform)
  const names = gpuiBinaryNames(platform)
  const dir = api.dirname(binary)
  return { app: binary, backend: api.join(dir, names.backend), mcp: api.join(dir, names.mcp) }
}

/**
 * What stops the app from starting, as sentences for the smoke log: the binary
 * missing, wrongly named for the platform, or without its backend beside it. The
 * MCP bridge only serves agents, so its absence is a warning, not a stop.
 *
 * @returns {{problems: string[], warnings: string[]}}
 */
export function gpuiLaunchProblems({
  binary,
  platform = process.platform,
  exists,
  backendGiven = false
}) {
  const problems = []
  const warnings = []
  // Node starts a program on Windows only by a name ending in .exe (the spawn
  // ENOENT trap): any other name would fail with a message that names nothing.
  if (platform === 'win32' && !/\.exe$/i.test(binary)) {
    problems.push(`the GPUI app binary ${binary} must end in .exe on Windows (Videorc.exe)`)
  }
  if (!exists(binary)) {
    problems.push(
      `${binary} does not exist: build it with \`cargo build -p videorc-app\` (the smoke launcher does, unless VIDEORC_GPUI_APP_BINARY names a prebuilt one)`
    )
    return { problems, warnings }
  }
  const siblings = gpuiSiblingPaths({ binary, platform })
  if (!backendGiven && !exists(siblings.backend)) {
    problems.push(
      `${siblings.backend} is missing beside the app: build it with \`cargo build -p videorc-backend\` (the app looks for the sibling videorc-backend), or pass --backend`
    )
  }
  if (!exists(siblings.mcp)) {
    warnings.push(`${siblings.mcp} is missing: agent (MCP) smokes will not find the bridge`)
  }
  return { problems, warnings }
}

/**
 * Launch the dev app and resolve with the parsed handshake connections.
 *
 * @param {object} options
 * @param {Record<string,string>} [options.env] - extra env vars for the child.
 * @param {number} [options.timeoutMs]
 * @param {string[]} [options.requiredMarkers] - marker names to wait for (without the
 *   `[smoke] ` prefix), e.g. ['backend-ready'].
 * @param {string} [options.packagedSmokeCommandCapability] - caller-held capability for a
 *   packaged app marker, which intentionally never prints its bearer secret.
 * @param {boolean} [options.launchViaMacosLaunchServices] - launch the exact packaged app
 *   bundle through `open`, preserving its macOS TCC identity.
 * @param {(line:string)=>void} [options.onLine] - called for every stdout/stderr line.
 * @param {boolean} [options.skipPrebuild] - the caller already ran
 *   `prebuildDevBackend` (asynchronously), so the synchronous one is skipped.
 * @returns {Promise<{connections:Record<string,object>, process:import('node:child_process').ChildProcess, stop:()=>Promise<void>, spawnedAt:number, markerAt:Record<string,number>}>} `spawnedAt` and `markerAt` are `performance.now()` ms (the spawn, each marker's first arrival).
 */
// Environment the backend honours only in debug builds (`cfg!(debug_assertions)`):
// the fake API origins (discord_announce/client.rs, youtube_quota.rs,
// videorc_api.rs, and chat_images.rs's fake chat image CDN) and the mock
// account (account.rs). A release dev backend ignores them: it sends the
// smoke's fixture webhook, token or calls to the real service (or fetches the
// real chat image CDNs) instead of the local fake, or runs signed out.
export const DEBUG_ONLY_BACKEND_ENV = Object.freeze({
  VIDEORC_DISCORD_API_BASE_URL: 'calls the real service',
  VIDEORC_YOUTUBE_API_BASE_URL: 'calls the real service',
  VIDEORC_CHAT_IMAGE_FAKE_ORIGIN: 'fetches the real chat image CDNs',
  VIDEORC_API_BASE_URL: 'calls the real Videorc API',
  VIDEORC_MOCK_ACCOUNT: 'runs signed out'
})
export const DEBUG_ONLY_API_ORIGIN_ENV = Object.freeze(Object.keys(DEBUG_ONLY_BACKEND_ENV))

/**
 * Why a dev-app launch must not start, or null: debug-only backend
 * environment with the release dev backend would reach the real service or
 * shoot a signed-out app. Pure for the unit test.
 */
export function releaseBackendFakeOriginRefusal(env = {}, processEnv = process.env) {
  const profile = env.VIDEORC_DEV_BACKEND_PROFILE ?? processEnv.VIDEORC_DEV_BACKEND_PROFILE
  if (profile !== 'release') return null
  const names = DEBUG_ONLY_API_ORIGIN_ENV.filter((name) => env[name] ?? processEnv[name])
  if (names.length === 0) return null
  const effects = [...new Set(names.map((name) => DEBUG_ONLY_BACKEND_ENV[name]))].join(' and ')
  return (
    `${names.join(', ')} only works with the debug backend; with ` +
    `VIDEORC_DEV_BACKEND_PROFILE=release the backend ignores it and ${effects}. ` +
    'Unset VIDEORC_DEV_BACKEND_PROFILE (or set it to debug) for this smoke.'
  )
}

// The dev backends this process has built (by prebuild spec). `acquireHostSmokeLock` keeps its lock for the whole
// process, so a script that launches twice (the gallery's seed launch, then the run) takes the second launch's prebuild
// while it still holds the host lock and the app-run lock: queued behind the build slots, that held both locks for 23
// minutes and blocked every other smoke. A launch whose process already built the backend and still holds a smoke lock
// skips the prebuild before it waits for a slot; without a held lock a launch prepares as before.
const builtDevBackends = new Set()

/** Forget the backends this process built, as a fresh process would: for tests that run several scripts in one. */
export const forgetBuiltDevBackends = () => builtDevBackends.clear()

export async function prepareSmokeLaunch({
  dev = true,
  env = process.env,
  onLine,
  prebuild = async () => {
    const spec = devBackendPrebuildSpec({ env })
    if (spec) {
      const failure = await runDevBackendPrebuild(spec, { onLine, env: smokeAppEnv(env) })
      if (failure) throw new Error(failure)
    }
  },
  buildSlot = withBuildSlot,
  appRunLock = requireAppRunLock,
  hostLock = acquireHostSmokeLock,
  memory = waitForHostMemory,
  live = waitWhileVideorcLive,
  builtKeys = builtDevBackends,
  holdsLocks = () => hostSmokeLockHeld() || appRunLockHeld()
} = {}) {
  const options = { env, log: onLine }
  await live(options)
  if (dev && env.VIDEORC_SMOKE_SKIP_PREBUILD !== '1') {
    const spec = devBackendPrebuildSpec({ env })
    const key = spec ? JSON.stringify([spec.command, spec.args, spec.cwd]) : null
    if (key && builtKeys.has(key) && holdsLocks()) {
      onLine?.(
        '[smoke:prebuild] skipped: this process already built the backend for an earlier launch ' +
          '(building again would wait for a build slot while this process holds the smoke locks)'
      )
    } else {
      await buildSlot(prebuild, options)
      if (key) builtKeys.add(key) // only after it built: a failed prebuild is tried again
    }
  }
  // Built before it is taken: never compile while holding the app-run lock.
  await appRunLock({ env, lane: env.VIDEORC_LANE || basename(process.argv[1] ?? 'smoke') })
  await hostLock(options)
  await memory(options)
}

export async function launchDevApp({
  env = {},
  timeoutMs = 120000,
  requiredMarkers = ['backend-ready'],
  onLine,
  // Called with the app's PID and ChildProcess as soon as it is spawned, before
  // the handshake, so a caller interrupted in that window can stop the app it
  // owns. Check the child has not exited before signalling its PID: Windows
  // reuses PIDs.
  onSpawn,
  packagedSmokeCommandCapability,
  launchViaMacosLaunchServices = false,
  skipPrebuild = false,
  spawnSpec: requestedSpawnSpec
} = {}) {
  const appRefusal = smokeAppLaunchRefusal(env)
  if (appRefusal) return Promise.reject(new Error(appRefusal))
  const fakeOriginRefusal = requestedSpawnSpec ? null : releaseBackendFakeOriginRefusal(env)
  if (fakeOriginRefusal) return Promise.reject(new Error(fakeOriginRefusal))
  // `skipPrebuild`: the caller built the backend already (`prebuildDevBackend`,
  // the cloud smoke); the host lock, the memory wait and the live wait still
  // run.
  // A prebuilt GPUI app (VIDEORC_GPUI_APP_BINARY) needs no cargo build.
  const prebuiltGpui =
    smokeAppIsGpui({ ...process.env, ...env }) &&
    Boolean({ ...process.env, ...env }.VIDEORC_GPUI_APP_BINARY)
  await prepareSmokeLaunch({
    dev: !launchViaMacosLaunchServices && !requestedSpawnSpec && !skipPrebuild && !prebuiltGpui,
    env: { ...process.env, ...env },
    onLine
  })
  return new Promise((resolveLaunch, rejectLaunch) => {
    const connections = {}
    let settled = false
    let stopping = false
    let timer = null
    let launchPollTimer = null
    const recentOutput = []
    const childEnv = smokeAppEnv(env)
    // GPUI publishes backend-ready through its smoke server, unlike Electron's
    // main process. Backend-only smokes need that server for the same handshake.
    if (smokeAppIsGpui(childEnv) && requiredMarkers.includes('backend-ready')) {
      childEnv.VIDEORC_SMOKE_COMMAND_SERVER ??= '1'
    }
    const spawnSpec = launchViaMacosLaunchServices
      ? macosLaunchServicesAppSpawnSpec({
          ...requestedSpawnSpec,
          env: childEnv,
          requestedEnv: env
        })
      : requestedSpawnSpec
        ? appSpawnSpec({ ...requestedSpawnSpec, env: childEnv })
        : devAppSpawnSpec({ env: childEnv })

    // The GPUI app starts the backend beside it: say what is missing before the
    // spawn, not as an ENOENT or an app that exits before its handshake.
    // (The launcher's own GPUI spawn only: a caller's custom spawn spec is its own,
    // and the Windows gate runner checks the binary it names with check-gpui-launch.)
    if (smokeAppIsGpui(childEnv) && !launchViaMacosLaunchServices && !requestedSpawnSpec) {
      const { problems, warnings } = gpuiLaunchProblems({
        binary: spawnSpec.command,
        exists: existsSync,
        backendGiven: (spawnSpec.args ?? []).includes('--backend')
      })
      for (const warning of warnings) onLine?.(`[smoke:gpui] warning: ${warning}`)
      if (problems.length > 0) {
        rejectLaunch(new Error(`The GPUI app cannot start:\n- ${problems.join('\n- ')}`))
        return
      }
    }

    for (const outputPath of spawnSpec.handshakeOutputPaths ?? []) {
      mkdirSync(dirname(outputPath), { recursive: true })
      const output = openSync(outputPath, 'wx', 0o600)
      closeSync(output)
    }
    if (spawnSpec.appOwnership) {
      mkdirSync(dirname(spawnSpec.appOwnership.path), { recursive: true })
    }

    // When the process started and when each marker arrived (performance.now()
    // ms), for the launch timings of `pnpm perf:gpui` (plan 261).
    const markerAt = {}
    const spawnedAt = performance.now()
    const child = spawn(spawnSpec.command, spawnSpec.args, spawnSpec.options)
    if (child.pid) onSpawn?.(child.pid, child)
    // Hosted Macs only, and only when the job asks for it.
    const stopHangTrap = createStopHangTrap({
      env: { ...process.env, ...env },
      log: (line) => {
        if (!stopping) onLine?.(line)
      }
    })

    const stop = async () => {
      stopping = true
      if (launchPollTimer) clearInterval(launchPollTimer)
      try {
        return await (launchViaMacosLaunchServices
          ? stopMacosLaunchServicesApp(child, connections, spawnSpec.appOwnership)
          : stopProcess(child))
      } finally {
        // Only waits when a hung Stop is being saved; never throws.
        await stopHangTrap?.dispose()
      }
    }
    const launchError = (message) => new Error(devAppFailureMessage(message, recentOutput))
    const rejectAfterStop = async (message) => {
      if (settled) return
      settled = true
      if (timer) clearTimeout(timer)

      let cleanupFailure = null
      try {
        await stop()
      } catch (error) {
        cleanupFailure = error?.message ?? String(error)
      }

      rejectLaunch(
        launchError(
          cleanupFailure
            ? `${message}\n\nFailed to stop launched process group: ${cleanupFailure}`
            : message
        )
      )
    }

    timer = setTimeout(() => {
      void rejectAfterStop(
        `Timed out waiting for [${requiredMarkers.join(', ')}] after ${timeoutMs}ms.`
      )
    }, timeoutMs)

    const settleIfReady = () => {
      if (settled) return
      if (requiredMarkers.every((marker) => connections[marker])) {
        settled = true
        clearTimeout(timer)
        resolveLaunch({ connections, process: child, stop, spawnedAt, markerAt })
      }
    }

    const handleLine = (line) => {
      if (!line.trim()) return
      rememberRecentOutput(recentOutput, redactMarkerPayload(line))
      stopHangTrap?.onLine(line)
      if (onLine && !stopping) onLine(line)
      const idx = line.indexOf(MARKER_PREFIX)
      if (idx === -1) return
      const rest = line.slice(idx + MARKER_PREFIX.length)
      const spaceIdx = rest.indexOf(' ')
      if (spaceIdx === -1) return
      const marker = rest.slice(0, spaceIdx)
      if (!requiredMarkers.includes(marker)) return
      let connection
      try {
        connection = JSON.parse(rest.slice(spaceIdx + 1))
      } catch {
        // A non-JSON tail for a known marker: ignore and keep waiting.
        return
      }
      if (marker === 'preview-motion-ready') {
        if (packagedSmokeCommandCapability && connection?.capability === undefined) {
          connection = { ...connection, capability: packagedSmokeCommandCapability }
        }
        try {
          assertSmokeCommandConnection(connection)
        } catch (error) {
          void rejectAfterStop(
            `Invalid [smoke] preview-motion-ready marker: ${error?.message ?? error}`
          )
          return
        }
      }
      markerAt[marker] ??= performance.now()
      connections[marker] = connection
      settleIfReady()
    }

    const stdoutLines = createLineBuffer(handleLine)
    const stderrLines = createLineBuffer(handleLine)
    const launchOutputReaders = (spawnSpec.handshakeOutputPaths ?? []).map((path) => ({
      path,
      position: 0,
      lines: createLineBuffer(handleLine)
    }))
    const pollLaunchOutput = () => {
      try {
        captureMacosLaunchServicesAppOwnership(spawnSpec.appOwnership)
        for (const reader of launchOutputReaders) readLaunchOutput(reader)
      } catch (error) {
        if (!stopping) {
          void rejectAfterStop(
            `Could not read LaunchServices launch evidence: ${error?.message ?? String(error)}`
          )
        }
      }
    }
    if (launchOutputReaders.length > 0 || spawnSpec.appOwnership) {
      pollLaunchOutput()
      launchPollTimer = setInterval(pollLaunchOutput, 50)
    }

    child.stdout.setEncoding('utf8')
    child.stderr.setEncoding('utf8')
    child.stdout.on('data', (text) => stdoutLines.write(text))
    child.stderr.on('data', (text) => stderrLines.write(text))
    child.stdout.on('end', () => stdoutLines.flush())
    child.stderr.on('end', () => stderrLines.flush())
    child.on('error', (error) => {
      void rejectAfterStop(error.message)
    })
    // `close` follows both `exit` and stdio shutdown. Waiting for it keeps the
    // final output chunks in order before flushing a possible unterminated line.
    child.on('close', (code, signal) => {
      pollLaunchOutput()
      for (const reader of launchOutputReaders) reader.lines.flush()
      if (launchPollTimer) clearInterval(launchPollTimer)
      stdoutLines.flush()
      stderrLines.flush()
      void stopHangTrap?.dispose()
      void rejectAfterStop(
        `Dev app exited before handshake completed: code=${code} signal=${signal}`
      )
    })
  })
}

/** Build the exact LaunchServices invocation used by real-source macOS soaks.
 * `-W` keeps a controller process alive, while stdout/stderr redirection keeps
 * the existing authenticated smoke handshakes observable without direct-spawn
 * TCC identity loss. Only explicit smoke values and launcher-computed isolation
 * paths cross the `open --env` boundary. */
export function macosLaunchServicesAppSpawnSpec({
  command,
  env = {},
  requestedEnv = {},
  outputPaths,
  appOwnership,
  platform = process.platform
} = {}) {
  if (platform !== 'darwin') {
    throw new Error('LaunchServices app launch is supported only on macOS.')
  }
  const bundlePath = macosAppBundlePath(command)
  const executablePath = posix.resolve(command)
  const launchOutputPaths = outputPaths ?? launchServicesOutputPaths(env)
  const configuredAppOwnership = appOwnership ?? launchServicesAppOwnership(env)
  validateMacosLaunchServicesAppOwnership(configuredAppOwnership)
  const launchAppOwnership = {
    path: configuredAppOwnership.path,
    token: configuredAppOwnership.token,
    expectedExecutablePath: executablePath,
    expectedBundlePath: bundlePath
  }
  const launchEnv = {
    ...env,
    VIDEORC_SMOKE_APP_OWNERSHIP_PATH: launchAppOwnership.path,
    VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN: launchAppOwnership.token
  }
  const environmentNames = new Set([
    ...Object.keys(requestedEnv),
    ...LAUNCH_SERVICES_COMPUTED_ENV_NAMES
  ])
  const args = [
    '-n',
    '-W',
    '-a',
    bundlePath,
    '-o',
    launchOutputPaths.stdout,
    '--stderr',
    launchOutputPaths.stderr
  ]
  for (const name of [...environmentNames].sort()) {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) {
      throw new Error(`Invalid LaunchServices environment name: ${name}`)
    }
    const value = launchEnv[name]
    if (value === undefined) continue
    const text = String(value)
    if (text.includes('\0')) {
      throw new Error(`LaunchServices environment ${name} contains a null byte.`)
    }
    args.push('--env', `${name}=${text}`)
  }
  return {
    command: '/usr/bin/open',
    args,
    options: {
      ...devAppSpawnOptions({ env: launchServicesControllerEnv(env), platform }),
      cwd: posix.dirname(bundlePath)
    },
    handshakeOutputPaths: [launchOutputPaths.stdout, launchOutputPaths.stderr],
    appOwnership: launchAppOwnership
  }
}

function launchServicesOutputPaths(env) {
  const root = resolve(env.VIDEORC_SMOKE_STATE_DIR ?? env.VIDEORC_APP_DATA_DIR ?? tmpdir())
  const id = `${process.pid}-${Date.now()}-${randomBytes(6).toString('hex')}`
  return {
    stdout: join(root, `launch-services-${id}.stdout.log`),
    stderr: join(root, `launch-services-${id}.stderr.log`)
  }
}

function launchServicesAppOwnership(env) {
  const root = resolve(env.VIDEORC_SMOKE_STATE_DIR ?? env.VIDEORC_APP_DATA_DIR ?? tmpdir())
  const id = `${process.pid}-${Date.now()}-${randomBytes(6).toString('hex')}`
  return {
    path: join(root, `launch-services-${id}.app-ownership.json`),
    token: randomBytes(32).toString('base64url')
  }
}

export function macosAppBundlePath(executable) {
  if (typeof executable !== 'string' || !executable.trim()) {
    throw new Error('LaunchServices app launch requires a packaged executable path.')
  }
  // LaunchServices always consumes Darwin/POSIX paths. Parse that wire format
  // explicitly so its validation remains testable on non-macOS CI hosts.
  const normalized = posix.resolve(executable)
  const marker = '.app'
  const markerIndex = normalized.toLocaleLowerCase('en-US').indexOf(`${marker}/`)
  if (
    markerIndex === -1 ||
    !normalized.slice(markerIndex + marker.length + 1).startsWith('Contents/')
  ) {
    throw new Error('LaunchServices app launch requires an executable inside a .app bundle.')
  }
  return normalized.slice(0, markerIndex + marker.length)
}

function launchServicesControllerEnv(env) {
  return Object.fromEntries(
    ['HOME', 'LANG', 'LC_ALL', 'PATH', 'SHELL', 'TMPDIR']
      .filter((name) => typeof env[name] === 'string')
      .map((name) => [name, env[name]])
  )
}

async function stopMacosLaunchServicesApp(child, connections, appOwnership) {
  let appStopFailure = null
  try {
    const appPid = await resolveMacosLaunchServicesAppPid({
      appOwnership,
      previewMarker: connections['preview-motion-ready'],
      controller: child
    })
    if (appPid) {
      if (!appOwnership?.processIdentity) {
        throw new Error(
          `LaunchServices-owned app pid ${appPid} has no captured Darwin process identity; refusing to signal it.`
        )
      }
      await terminateMacosLaunchServicesOwnedProcess({
        pid: appPid,
        processIdentity: appOwnership.processIdentity
      })
    }
  } catch (error) {
    appStopFailure = error
  }

  let controllerResult
  try {
    controllerResult = await stopProcess(child)
  } catch (error) {
    if (appStopFailure) {
      throw new Error(
        `${appStopFailure?.message ?? appStopFailure}; LaunchServices controller cleanup also failed: ${error?.message ?? error}`
      )
    }
    throw error
  }
  if (appStopFailure) throw appStopFailure
  return controllerResult
}

export async function resolveMacosLaunchServicesAppPid({
  appOwnership,
  previewMarker,
  controller,
  identityProbe = probeDarwinProcessIdentity,
  canonicalPath = canonicalExistingPath
}) {
  if (appOwnership) {
    captureMacosLaunchServicesAppOwnership(appOwnership, identityProbe, canonicalPath)
    if (appOwnership.appPid) return appOwnership.appPid
  }
  const markerPid = previewMarker?.appPid
  if (!appOwnership && Number.isSafeInteger(markerPid) && markerPid > 1) return markerPid
  if (!appOwnership) return null

  const deadline = Date.now() + LAUNCH_SERVICES_OWNERSHIP_WAIT_MS
  while (Date.now() < deadline && !isChildExited(controller)) {
    await new Promise((resolveWait) => setTimeout(resolveWait, 50))
    captureMacosLaunchServicesAppOwnership(appOwnership, identityProbe, canonicalPath)
    if (appOwnership.appPid) return appOwnership.appPid
  }
  captureMacosLaunchServicesAppOwnership(appOwnership, identityProbe, canonicalPath)
  if (appOwnership.appPid) return appOwnership.appPid
  if (!isChildExited(controller)) {
    throw new Error(
      `LaunchServices app ownership was not published within ${LAUNCH_SERVICES_OWNERSHIP_WAIT_MS}ms; refusing to claim exact app cleanup.`
    )
  }
  return null
}

function captureMacosLaunchServicesAppOwnership(
  appOwnership,
  identityProbe = probeDarwinProcessIdentity,
  canonicalPath = canonicalExistingPath
) {
  if (!appOwnership) return
  if (appOwnership.appPid || appOwnership.processIdentity) {
    if (appOwnership.appPid && appOwnership.processIdentity) return
    throw new Error('LaunchServices app ownership cached an incomplete Darwin process identity.')
  }
  const publication = readMacosLaunchServicesAppOwnership(appOwnership)
  if (!publication) return

  const publishedPaths = canonicalLaunchServicesPublicationPaths(
    publication,
    appOwnership,
    canonicalPath
  )
  const processIdentity = inspectOwnedDarwinProcessIdentity(publication.appPid, identityProbe)
  if (!processIdentity) {
    throw new Error(
      `LaunchServices-owned app pid ${publication.appPid} exited before its Darwin process identity could be captured.`
    )
  }
  if (
    processIdentity.executablePath !== publishedPaths.executablePath ||
    processIdentity.bundlePath !== publishedPaths.bundlePath
  ) {
    throw new Error(
      `LaunchServices-owned app pid ${publication.appPid} did not match its published executable and bundle identity.`
    )
  }

  // Assign only after the authenticated publication and the OS observation
  // agree, so no caller can ever see a signalable PID without its birth/path
  // identity captured alongside it.
  appOwnership.appPid = publication.appPid
  appOwnership.processIdentity = processIdentity
}

function validateMacosLaunchServicesAppOwnership(appOwnership) {
  if (!appOwnership || typeof appOwnership.path !== 'string' || !isAbsolute(appOwnership.path)) {
    throw new Error('LaunchServices app ownership path must be absolute.')
  }
  if (typeof appOwnership.token !== 'string' || appOwnership.token.length < 32) {
    throw new Error('LaunchServices app ownership token must contain at least 32 characters.')
  }
}

export function readMacosLaunchServicesAppOwnership(
  appOwnership,
  { platform = process.platform } = {}
) {
  validateMacosLaunchServicesAppOwnership(appOwnership)
  if (!existsSync(appOwnership.path)) return null
  const metadata = lstatSync(appOwnership.path)
  if (!metadata.isFile() || metadata.isSymbolicLink()) {
    throw new Error('LaunchServices app ownership path is not a regular file.')
  }
  // Windows does not expose POSIX owner/group/other permission semantics.
  // Production LaunchServices runs on Darwin, where this remains fail-closed.
  if (platform !== 'win32' && (metadata.mode & 0o077) !== 0) {
    throw new Error('LaunchServices app ownership file must not be accessible by other users.')
  }
  let payload
  try {
    payload = JSON.parse(readFileSync(appOwnership.path, 'utf8'))
  } catch {
    // `writeFileSync(..., { flag: 'wx' })` makes the name visible immediately
    // before its tiny payload is complete. Treat that sub-millisecond state as
    // pending and retry; an invalid/stale file makes the smoke app fail its
    // exclusive publish and the `open -W` controller exit.
    return null
  }
  if (payload?.token !== appOwnership.token) {
    throw new Error('LaunchServices app ownership authentication token did not match.')
  }
  if (payload?.schemaVersion !== 1) {
    throw new Error('LaunchServices app ownership file used an unsupported schema version.')
  }
  if (!Number.isSafeInteger(payload?.appPid) || payload.appPid <= 1) {
    throw new Error('LaunchServices app ownership file did not contain a valid app PID.')
  }
  if (typeof payload.executablePath !== 'string' || !isAbsolute(payload.executablePath)) {
    throw new Error(
      'LaunchServices app ownership file did not contain an absolute executable path.'
    )
  }
  if (typeof payload.bundlePath !== 'string' || !isAbsolute(payload.bundlePath)) {
    throw new Error('LaunchServices app ownership file did not contain an absolute bundle path.')
  }
  return payload
}

function canonicalLaunchServicesPublicationPaths(
  publication,
  appOwnership,
  canonicalPath = canonicalExistingPath
) {
  const executablePath = canonicalPath(
    publication.executablePath,
    'published LaunchServices executable'
  )
  const bundlePath = canonicalPath(publication.bundlePath, 'published LaunchServices app bundle')
  const executableBundlePath = canonicalPath(
    macosAppBundlePath(executablePath),
    'bundle derived from the published LaunchServices executable'
  )
  if (bundlePath !== executableBundlePath) {
    throw new Error(
      'LaunchServices app ownership executable was not inside its published app bundle.'
    )
  }

  if (appOwnership.expectedExecutablePath) {
    const expectedExecutablePath = canonicalPath(
      appOwnership.expectedExecutablePath,
      'expected LaunchServices executable'
    )
    if (executablePath !== expectedExecutablePath) {
      throw new Error('LaunchServices app ownership executable did not match the launched app.')
    }
  }
  if (appOwnership.expectedBundlePath) {
    const expectedBundlePath = canonicalPath(
      appOwnership.expectedBundlePath,
      'expected LaunchServices app bundle'
    )
    if (bundlePath !== expectedBundlePath) {
      throw new Error('LaunchServices app ownership bundle did not match the launched app.')
    }
  }
  return { executablePath, bundlePath }
}

function canonicalExistingPath(path, label) {
  try {
    return realpathSync(path)
  } catch (error) {
    throw new Error(`${label} could not be resolved: ${error?.message ?? String(error)}`)
  }
}

/** Capture the Darwin identity fields that survive ordinary liveness checks.
 * PID alone is intentionally insufficient: macOS can recycle it after the app
 * exits, so every later signal/wait decision also compares birth time and the
 * exact executable/bundle path. */
export function probeDarwinProcessIdentity(
  pid,
  { execFile = execFileSync, platform = process.platform, processIsAlive = exactPidIsAlive } = {}
) {
  if (platform !== 'darwin') {
    throw new Error('Darwin process identity can be captured only on macOS.')
  }
  if (!Number.isSafeInteger(pid) || pid <= 1) {
    throw new Error('Darwin process identity requires a valid PID.')
  }

  let output
  try {
    output = execFile(
      '/bin/ps',
      ['-ww', '-p', String(pid), '-o', 'pid=', '-o', 'lstart=', '-o', 'comm='],
      {
        encoding: 'utf8',
        env: { ...process.env, LC_ALL: 'C' }
      }
    )
  } catch (error) {
    if (!processIsAlive(pid)) return null
    throw new Error(
      `Could not inspect Darwin process identity for pid ${pid}: ${error?.message ?? String(error)}`
    )
  }

  const match = String(output)
    .trim()
    .match(/^(\d+)\s+([A-Z][a-z]{2}\s+[A-Z][a-z]{2}\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}\s+\d{4})\s+(.+)$/)
  if (!match || Number(match[1]) !== pid) {
    if (!processIsAlive(pid)) return null
    throw new Error(`Darwin process identity output for pid ${pid} was incomplete.`)
  }

  // A process that has exited but isn't reaped yet (a zombie, or one mid-exit)
  // has no executable path left: ps prints its short name in parentheses,
  // "(Videorc)". It is gone for every cleanup purpose and can't be signalled
  // into anything, so it counts as exited (resolving "(Videorc)" as a path
  // failed the cleanup of an app that had quit).
  if (/^\(.*\)$/.test(match[3].trim())) return null
  const executablePath = canonicalExistingPath(match[3], `Darwin executable for pid ${pid}`)
  const observedBundlePath = macosAppBundlePathOrNull(executablePath)
  const bundlePath = observedBundlePath
    ? canonicalExistingPath(observedBundlePath, `Darwin app bundle for pid ${pid}`)
    : null
  return {
    startTime: match[2].replace(/\s+/g, ' '),
    executablePath,
    bundlePath
  }
}

function readLaunchOutput(reader) {
  if (!existsSync(reader.path)) return
  const size = statSync(reader.path).size
  if (size < reader.position) reader.position = 0
  if (size === reader.position) return
  const file = openSync(reader.path, 'r')
  try {
    const chunk = Buffer.allocUnsafe(Math.min(64 * 1024, size - reader.position))
    while (reader.position < size) {
      const length = Math.min(chunk.length, size - reader.position)
      const bytesRead = readSync(file, chunk, 0, length, reader.position)
      if (bytesRead <= 0) break
      reader.position += bytesRead
      reader.lines.write(chunk.toString('utf8', 0, bytesRead))
    }
  } finally {
    closeSync(file)
  }
}

export async function terminateMacosLaunchServicesOwnedProcess({
  pid,
  processIdentity,
  identityProbe = probeDarwinProcessIdentity,
  signalProcess = (ownedPid, signal) => process.kill(ownedPid, signal),
  timeoutMs = 60_000,
  now = Date.now,
  sleep = (delayMs) => new Promise((resolveWait) => setTimeout(resolveWait, delayMs))
}) {
  validateDarwinProcessIdentity(processIdentity, pid, { requireBundle: true })

  // This is the last operation before SIGTERM. A plain kill(pid, 0) would
  // happily accept a different process after PID reuse; only the full captured
  // identity authorizes a signal.
  const currentIdentity = inspectOwnedDarwinProcessIdentity(pid, identityProbe)
  if (!sameDarwinProcessIdentity(processIdentity, currentIdentity)) {
    return { pid, state: 'already-exited', signaled: false }
  }

  try {
    signalProcess(pid, 'SIGTERM')
  } catch (error) {
    if (error?.code === 'ESRCH') {
      return { pid, state: 'already-exited', signaled: false }
    }
    throw error
  }

  if (
    !(await waitForExactDarwinProcessExit(pid, processIdentity, timeoutMs, {
      identityProbe,
      now,
      sleep
    }))
  ) {
    throw new Error(
      `LaunchServices-owned app pid ${pid} did not finish its graceful shutdown; the controller remains attached.`
    )
  }
  return { pid, state: 'terminated', signaled: true }
}

async function waitForExactDarwinProcessExit(
  pid,
  processIdentity,
  timeoutMs,
  { identityProbe, now, sleep }
) {
  const deadline = now() + timeoutMs
  while (now() < deadline) {
    const currentIdentity = inspectOwnedDarwinProcessIdentity(pid, identityProbe)
    if (!sameDarwinProcessIdentity(processIdentity, currentIdentity)) return true
    await sleep(50)
  }
  const currentIdentity = inspectOwnedDarwinProcessIdentity(pid, identityProbe)
  return !sameDarwinProcessIdentity(processIdentity, currentIdentity)
}

function inspectOwnedDarwinProcessIdentity(pid, identityProbe) {
  const identity = identityProbe(pid)
  if (identity === null) return null
  validateDarwinProcessIdentity(identity, pid)
  return identity
}

function validateDarwinProcessIdentity(identity, pid, { requireBundle = false } = {}) {
  if (!identity || typeof identity !== 'object') {
    throw new Error(`Darwin process identity for pid ${pid} could not be captured.`)
  }
  if (typeof identity.startTime !== 'string' || !identity.startTime.trim()) {
    throw new Error(`Darwin process identity for pid ${pid} did not contain a start time.`)
  }
  if (typeof identity.executablePath !== 'string' || !posix.isAbsolute(identity.executablePath)) {
    throw new Error(`Darwin process identity for pid ${pid} did not contain an executable path.`)
  }
  if (
    (requireBundle && identity.bundlePath === null) ||
    (identity.bundlePath !== null &&
      (typeof identity.bundlePath !== 'string' || !posix.isAbsolute(identity.bundlePath)))
  ) {
    throw new Error(`Darwin process identity for pid ${pid} did not contain an app bundle path.`)
  }
  if (
    identity.bundlePath !== null &&
    macosAppBundlePath(identity.executablePath) !== posix.resolve(identity.bundlePath)
  ) {
    throw new Error(`Darwin process identity for pid ${pid} had inconsistent executable paths.`)
  }
}

function macosAppBundlePathOrNull(executablePath) {
  try {
    return macosAppBundlePath(executablePath)
  } catch {
    return null
  }
}

function sameDarwinProcessIdentity(expected, current) {
  return (
    current !== null &&
    current.startTime === expected.startTime &&
    current.executablePath === expected.executablePath &&
    current.bundlePath === expected.bundlePath
  )
}

function exactPidIsAlive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    if (error?.code === 'ESRCH') return false
    throw error
  }
}

export function devAppSpawnSpec({ env, platform = process.platform } = {}) {
  if (smokeAppIsGpui({ ...process.env, ...env })) {
    // The binary itself, not `cargo run`: the prebuild built it with the
    // backend, and the profile directory reaches the app through
    // VIDEORC_USER_DATA_DIR in `env`.
    return {
      command: gpuiAppBinaryPath({ env: { ...process.env, ...env }, platform }),
      args: [],
      options: devAppSpawnOptions({ env, platform })
    }
  }
  if (platform === 'win32') {
    return {
      command: env?.ComSpec || process.env.ComSpec || 'cmd.exe',
      args: ['/d', '/s', '/c', 'pnpm --filter @videorc/desktop dev'],
      options: devAppSpawnOptions({ env, platform })
    }
  }
  return {
    command: 'pnpm',
    args: ['--filter', '@videorc/desktop', 'dev'],
    options: devAppSpawnOptions({ env, platform })
  }
}

export function appSpawnSpec({
  command,
  args = [],
  cwd = repoRoot,
  env,
  platform = process.platform
} = {}) {
  if (typeof command !== 'string' || !command.trim()) {
    throw new Error('Custom app launch requires a command.')
  }
  return {
    command,
    args,
    options: {
      ...devAppSpawnOptions({ env, platform }),
      cwd
    }
  }
}

export const DEV_BACKEND_PREBUILD_TIMEOUT_MS = 20 * 60 * 1000
// A cold `videorc-backend` build after `cargo test` (which leaves the crate
// with test-only dependency features) took 20 min 05 s on ogre at -j3, so the
// Linux default leaves room for one full rebuild.
export const DEV_BACKEND_PREBUILD_TIMEOUT_MS_LINUX = 45 * 60 * 1000

/**
 * The synchronous `cargo build` that runs before a dev-app smoke launch, or
 * `null` when the caller opted out with `VIDEORC_SMOKE_SKIP_PREBUILD=1`.
 * The whole package builds (every bin `pnpm dev` may `cargo run`), so the
 * later `cargo run --quiet` only links what is already compiled.
 */
export function devBackendPrebuildSpec({ env = process.env, platform = process.platform } = {}) {
  if (env?.VIDEORC_SMOKE_SKIP_PREBUILD === '1') return null
  const defaultTimeoutMs =
    platform === 'linux' ? DEV_BACKEND_PREBUILD_TIMEOUT_MS_LINUX : DEV_BACKEND_PREBUILD_TIMEOUT_MS
  const timeoutMs = Number(env?.VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS ?? defaultTimeoutMs)
  // Mirrors the desktop main process: VIDEORC_DEV_BACKEND_PROFILE=release
  // makes `pnpm dev` run the optimized backend (Plan 0005).
  const release = env?.VIDEORC_DEV_BACKEND_PROFILE === 'release'
  // VIDEORC_APP=gpui: the GPUI app builds with its backend, in one cargo run.
  const gpui = smokeAppIsGpui({ ...process.env, ...env })
  return {
    command: platform === 'win32' ? 'cargo.exe' : 'cargo',
    args: [
      'build',
      ...(release ? ['--release'] : []),
      '-p',
      'videorc-backend',
      ...(gpui ? ['-p', 'videorc-app'] : [])
    ],
    cwd: repoRoot,
    timeoutMs: Number.isFinite(timeoutMs) && timeoutMs > 0 ? timeoutMs : defaultTimeoutMs
  }
}

/**
 * Formats the prebuild's failure for the smoke log, or `null` when it built.
 * Pure so the timeout and non-zero paths are unit-testable.
 */
export function devBackendPrebuildFailure(spec, { status, signal, error, stderrTail = [] }) {
  const tail = stderrTail
    .filter((line) => line.trim())
    .slice(-20)
    .join('\n')
  const suffix = tail ? `\n\nLast cargo output:\n${tail}` : ''
  if (error?.code === 'ETIMEDOUT' || signal === 'SIGTERM') {
    return (
      `Backend still compiling after ${Math.round(spec.timeoutMs / 1000)}s; ` +
      `run \`cargo build -p videorc-backend\` first ` +
      `(or set VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS / VIDEORC_SMOKE_SKIP_PREBUILD=1).${suffix}`
    )
  }
  if (error) {
    return `Backend prebuild could not start (${spec.command} ${spec.args.join(' ')}): ${error.message}${suffix}`
  }
  if (status !== 0) {
    return `Backend prebuild failed (${spec.command} ${spec.args.join(' ')} exited ${status ?? signal}); fix the build before running the smoke.${suffix}`
  }
  return null
}

export async function runDevBackendPrebuild(spec, { onLine, env } = {}) {
  if (!spec) return null
  const startedAt = Date.now()
  const describe = `${spec.command} ${spec.args.join(' ')}`
  onLine?.(`[smoke:prebuild] ${describe} (timeout ${Math.round(spec.timeoutMs / 1000)}s)`)
  const { child, result } = spawnProcessGroup(spec.command, spec.args, {
    cwd: spec.cwd,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
    timeoutMs: spec.timeoutMs
  })
  const stderrTail = []
  const keepLine = (line) => {
    stderrTail.push(line)
    if (stderrTail.length > 20) stderrTail.shift()
  }
  const stdout = createLineBuffer(keepLine)
  const stderr = createLineBuffer(keepLine)
  child.stdout.setEncoding('utf8').on('data', (chunk) => stdout.write(chunk))
  child.stderr.setEncoding('utf8').on('data', (chunk) => stderr.write(chunk))
  const outcome = await result
  stdout.flush()
  stderr.flush()
  for (const line of stderrTail) {
    if (line.trim()) onLine?.(`[smoke:prebuild] ${line}`)
  }
  const failure = devBackendPrebuildFailure(spec, {
    ...outcome,
    error: outcome.timedOut ? { code: 'ETIMEDOUT' } : outcome.error,
    stderrTail
  })
  if (!failure) {
    onLine?.(`[smoke:prebuild] backend built in ${Math.round((Date.now() - startedAt) / 1000)}s`)
  }
  return failure
}

/**
 * The dev backend prebuild on its own, before a smoke serves anything from its
 * process: the cloud smokes' fake web is an in-process HTTP server the node
 * agent heartbeats every 10 s, so the build runs first and each launch then
 * passes `skipPrebuild: true` (cloud test lane 3 F4). Main's prebuild is
 * asynchronous already (`runDevBackendPrebuild`); this takes a build slot
 * for it like `prepareSmokeLaunch` does, and resolves with the failure
 * message, or `null` when the backend built (or `spec` is null: the caller
 * opted out with `VIDEORC_SMOKE_SKIP_PREBUILD=1`).
 *
 * @param {object} [options]
 * @param {Record<string,string>} [options.env] - cargo's environment; pass the
 *   launch's own (`smokeAppEnv(env)`) so the later `cargo run` finds nothing
 *   to rebuild.
 * @param {(line:string)=>void} [options.onLine]
 * @param {ReturnType<typeof devBackendPrebuildSpec>} [options.spec]
 * @param {typeof withBuildSlot} [options.buildSlot] - tests pass their own, so
 *   they never wait on this machine's real build slots.
 * @returns {Promise<string|null>}
 */
export async function prebuildDevBackend({
  env = process.env,
  onLine,
  spec = devBackendPrebuildSpec({ env: process.env }),
  buildSlot = withBuildSlot
} = {}) {
  if (!spec) return null
  let failure = null
  await buildSlot(
    async () => {
      failure = await runDevBackendPrebuild(spec, { onLine, env })
    },
    { env, log: onLine }
  )
  return failure
}

export function devAppSpawnOptions({ env, platform = process.platform } = {}) {
  return {
    cwd: repoRoot,
    // POSIX only: detached puts the app in its own process group so stopProcess
    // can signal the whole tree. On Windows, detached + shell silently routes
    // the child's stdout/stderr away from our pipes (observed 2026-07-08: zero
    // captured output, handshake markers never seen), and group signalling
    // doesn't exist anyway — stopProcess uses taskkill /T there instead.
    detached: platform !== 'win32',
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
    // Windows dev launches use an explicit cmd.exe command string in
    // devAppSpawnSpec. shell:true with a separate argv array makes Node
    // reconstruct paths containing spaces unsafely.
    shell: false
  }
}

export function devAppFailureMessage(message, recentOutput = []) {
  const output = recentOutput.filter((line) => line.trim())
  if (output.length === 0) {
    return message
  }
  return `${message}\n\nLast dev app output:\n${output.join('\n')}`
}

/**
 * A `[smoke] <marker> {json}` line with its payload replaced: handshake
 * payloads carry credentials, and recent output goes into launch errors.
 * Lines without a JSON payload are kept as they are.
 */
export function redactMarkerPayload(line) {
  const idx = line.indexOf(MARKER_PREFIX)
  if (idx === -1) return line
  const start = idx + MARKER_PREFIX.length
  const spaceIdx = line.indexOf(' ', start)
  if (spaceIdx === -1) return line
  const tail = line.slice(spaceIdx + 1).trimStart()
  if (!tail.startsWith('{')) return line
  return `${line.slice(0, spaceIdx)} {redacted}`
}

function rememberRecentOutput(output, line, limit = 40) {
  output.push(line)
  if (output.length > limit) {
    output.splice(0, output.length - limit)
  }
}

/** SIGTERM the process tree, escalating to SIGKILL after bounded grace periods. */
export async function stopProcess(child, beforeStopOrOptions, maybeOptions) {
  const options = normalizeStopProcessOptions(beforeStopOrOptions, maybeOptions)
  const pid = child?.pid
  if (!pid) {
    return {
      pid: null,
      state: 'skipped',
      childExited: true,
      processGroupExited: true,
      escalated: false,
      forced: false,
      signals: []
    }
  }

  const result = {
    pid,
    state: 'stopping',
    childExited: isChildExited(child),
    processGroupExited: !treeExists(pid, child, options),
    escalated: false,
    forced: false,
    signals: []
  }

  if (result.childExited && result.processGroupExited) {
    result.state = 'skipped'
    return result
  }

  options.beforeStop?.()
  sendStopSignal({
    child,
    pid,
    signal: 'SIGTERM',
    result,
    signalProcessGroup: options.signalProcessGroup
  })
  await options.waitForChildExit(child, options.childExitTimeoutMs)

  await finishGracefulStop({ child, pid, result, options })
  await finishForcedStop({ child, pid, result, options })

  result.childExited = isChildExited(child)
  result.processGroupExited = !treeExists(pid, child, options)
  result.state =
    result.childExited && result.processGroupExited
      ? result.forced
        ? 'force-terminated'
        : result.escalated
          ? 'killed'
          : 'terminated'
      : 'leaked'

  if (result.state === 'leaked' && options.throwOnLeak) {
    throw new Error(
      `Process ${pid} did not exit after ${result.signals.join(' -> ')}; childExited=${result.childExited} processGroupExited=${result.processGroupExited}`
    )
  }

  return result
}

function normalizeStopProcessOptions(beforeStopOrOptions, maybeOptions) {
  const options =
    typeof beforeStopOrOptions === 'function'
      ? { ...maybeOptions, beforeStop: beforeStopOrOptions }
      : { ...(beforeStopOrOptions ?? {}) }
  return {
    beforeStop: options.beforeStop,
    childExitTimeoutMs: options.childExitTimeoutMs ?? 5000,
    terminateGraceMs: options.terminateGraceMs ?? 500,
    killGraceMs: options.killGraceMs ?? 1000,
    throwOnLeak: options.throwOnLeak ?? true,
    signalProcessGroup: options.signalProcessGroup ?? signalProcessGroup,
    waitForChildExit: options.waitForChildExit ?? waitForChildExit,
    waitForProcessGroupExit: options.waitForProcessGroupExit ?? waitForProcessGroupExit,
    processGroupExists: options.processGroupExists ?? processGroupExists,
    platform: options.platform ?? process.platform
  }
}

/**
 * Whether the stopped child's tree may still be signalled by its pid. On
 * Windows the pid stands in for the tree, but once Node has seen the child
 * exit it no longer holds the process handle and Windows hands the number to
 * the next process it starts. A `kill(pid, 0)` then answers for a stranger,
 * and `taskkill /PID <pid> /T /F` kills that stranger and everything under
 * it (W198: a sweep that stopped its long-dead seeding app again at cleanup).
 * Its orphans cannot be named by that pid either, so an exited child is a gone
 * tree there. POSIX keeps the group check: the group id is not reused while
 * any member lives.
 */
function treeExists(pid, child, options) {
  if (options.platform === 'win32' && isChildExited(child)) return false
  return options.processGroupExists(pid)
}

async function finishGracefulStop({ child, pid, result, options }) {
  result.childExited = isChildExited(child)
  result.processGroupExited = !treeExists(pid, child, options)
  if (result.childExited && result.processGroupExited) {
    return
  }

  sendStopSignal({
    child,
    pid,
    signal: 'SIGTERM',
    result,
    signalProcessGroup: options.signalProcessGroup
  })
  await options.waitForChildExit(child, options.terminateGraceMs)
  if (treeExists(pid, child, options)) {
    await options.waitForProcessGroupExit(pid, options.terminateGraceMs, (target) =>
      treeExists(target, child, options)
    )
  }
}

async function finishForcedStop({ child, pid, result, options }) {
  result.childExited = isChildExited(child)
  result.processGroupExited = !treeExists(pid, child, options)
  if (result.childExited && result.processGroupExited) {
    return
  }

  result.escalated = true
  sendStopSignal({
    child,
    pid,
    signal: 'SIGKILL',
    result,
    signalProcessGroup: options.signalProcessGroup
  })
  await options.waitForChildExit(child, options.killGraceMs)
  if (treeExists(pid, child, options)) {
    await options.waitForProcessGroupExit(pid, options.killGraceMs, (target) =>
      treeExists(target, child, options)
    )
  }
}

function sendStopSignal({ child, pid, signal, result, signalProcessGroup }) {
  result.signals.push(signal)
  const signalResult = signalProcessGroup(pid, child, signal)
  if (signalResult === true || signalResult?.forced === true) {
    result.forced = true
  }
}

function isChildExited(child) {
  return child.exitCode != null || child.signalCode != null
}

export function signalProcessGroup(
  pid,
  child,
  sig,
  { platform = process.platform, execFile = execFileSync } = {}
) {
  if (platform === 'win32') {
    // No POSIX process groups on Windows: taskkill /T walks the child tree
    // (shell -> pnpm -> electron -> cargo -> backend). Always force with /F —
    // without it taskkill only posts WM_CLOSE, which console processes ignore;
    // the shell root then exits on its own and a later forced pass has no tree
    // left to walk, orphaning electron/cargo/backend (observed 2026-07-08).
    try {
      execFile('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' })
      return { forced: true }
    } catch {
      try {
        child?.kill(sig)
      } catch {
        // Nothing left to signal.
      }
    }
    return { forced: false }
  }
  try {
    process.kill(-pid, sig)
  } catch {
    try {
      child?.kill(sig)
    } catch {
      // Nothing left to signal.
    }
  }
  return { forced: false }
}

function waitForChildExit(child, timeoutMs) {
  if (isChildExited(child)) return Promise.resolve()
  return new Promise((resolveWait) => {
    const timer = setTimeout(resolveWait, timeoutMs)
    child.once('exit', () => {
      clearTimeout(timer)
      resolveWait()
    })
  })
}

function waitForProcessGroupExit(pid, timeoutMs, processGroupExistsFn = processGroupExists) {
  const startedAt = Date.now()
  return new Promise((resolveWait) => {
    const poll = () => {
      if (!processGroupExistsFn(pid) || Date.now() - startedAt >= timeoutMs) {
        resolveWait()
        return
      }
      setTimeout(poll, 50)
    }
    poll()
  })
}

export function processGroupExists(
  pid,
  { platform = process.platform, kill = process.kill.bind(process) } = {}
) {
  // Windows has no process groups; the spawned shell pid stands in for the
  // tree (taskkill /T above removes it together with its descendants).
  const target = platform === 'win32' ? pid : -pid
  try {
    kill(target, 0)
    return true
  } catch (error) {
    return error?.code === 'EPERM'
  }
}
