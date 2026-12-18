#!/usr/bin/env node
// crossover-proof: an installed Electron build updates into the GPUI app and keeps
// every setting, grant and sign-in (plan 260 S5.0, E3). Nothing is published and
// nothing leaves 127.0.0.1; run with --owner-steps for exactly what the owner's
// signed run needs. On Windows this runs `crossover-proof-windows.mjs` (Windows
// gaps B2/B3; `--windows-steps` prints what it needs on any OS).
//
// What a run does:
//   1. Installs the Electron build in a folder of its own and checks both builds
//      (bundle ids, signature, team, the bridge's marker).
//   2. BEFORE: starts the Electron build's backend on the profile, signs in (a fake
//      cloud on 127.0.0.1 for a debug backend; `--sign-in existing` reads a sign-in
//      made by hand, which a release backend needs), sets known settings, reads
//      settings, sign-in and grants back, stops it.
//   3. UPDATE: runs the installed Electron app as the bridge against a feed on
//      127.0.0.1 that serves the GPUI app, lets it download, quits it the way a
//      user does (a quit hands a downloaded update to the installer), and waits for
//      the installer. An ad-hoc pair cannot pass the installer's team check: that is
//      reported as it is, and (--simulate-swap, the default for an isolated profile)
//      the swap is then made by `ditto` and labelled SIMULATED.
//   4. AFTER: starts the GPUI app's backend on the same profile, reads the same
//      things and compares each item. BEFORE also imports a short clip into the
//      Electron build's Library, so the Library (every row, and its file) is one
//      of them.
//
// A run is THE PROOF only when report.md says QUALIFYING RUN (signed pair, same id
// and team, a swap the installer made, a real test account, a clean macOS user
// account). Every other run is a DRY RUN and the report lists what it lacks.
//
// Usage: node scripts/crossover-proof.mjs
//          (--electron <Videorc.app> | --synthetic-electron) [--gpui-app <bundle>]
//          [--gpui-build <dir>] [--electron-backend <path>]
//          [--profile-mode isolated|account] [--ack-clean-account]
//          [--sign-in fake|existing] [--simulate-swap | --no-simulate-swap]
//          [--download-settle-ms <n>] [--ignore-load] [--owner-steps]
//          [--fault sign-out|lose-setting|lose-recording]   (self-test: damage the isolated profile
//          between the update and the after-read, to show the comparison fails)
// Evidence: $VIDEORC_SMOKE_OUTPUT_DIR (default <repo>/output/crossover-proof).
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { homedir, loadavg } from 'node:os'
import { join, resolve } from 'node:path'

import { repoRoot } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { backendEnv, startBackend } from './lib/backend-process.mjs'
import { bridgeConstants } from './lib/bridge-rehearsal.mjs'
import {
  accountView,
  bridgeAppEnv,
  compareStates,
  fakeCloudBackends,
  fakeCloudRefusal,
  feedVersionFor,
  grantsView,
  libraryView,
  ownerSteps,
  parseCodesign,
  PROBE_ACCOUNT,
  PROBE_RECORDING,
  PROBE_SETTINGS,
  qualification,
  seedFailures,
  settingsView
} from './lib/crossover-proof.mjs'
import { startFakeUpdateFeed } from './lib/fake-update-feed.mjs'
import { startFakeVideorcCloud } from './lib/fake-videorc-cloud.mjs'
import {
  bundleUpdater,
  plistValue as plist,
  syntheticElectronCopy
} from './lib/synthetic-electron.mjs'

const argv = process.argv.slice(2)
const has = (name) => argv.includes(name)
if (process.platform === 'win32' || has('--windows-steps')) {
  // The Windows port reads the same argv and exits when it is done.
  await import('./crossover-proof-windows.mjs')
}
const flag = (name, fallback = null) => {
  const at = argv.indexOf(name)
  return at >= 0 ? argv[at + 1] : fallback
}
if (has('--owner-steps')) {
  console.log(ownerSteps().join('\n'))
  process.exit(0)
}
if (process.platform !== 'darwin') {
  throw new Error('The crossover proof runs on macOS (it installs and swaps an .app bundle).')
}

const synthetic = has('--synthetic-electron')
const profileMode = flag('--profile-mode', 'isolated')
if (!['isolated', 'account'].includes(profileMode)) {
  throw new Error('--profile-mode is isolated or account.')
}
if (profileMode === 'account' && !has('--ack-clean-account')) {
  throw new Error(
    'A run in --profile-mode account writes to this account’s own profile and caches. Run it only in a ' +
      'clean macOS user account (see --owner-steps), and say so with --ack-clean-account.'
  )
}
const signIn = flag('--sign-in', profileMode === 'account' ? 'existing' : 'fake')
if (!['fake', 'existing'].includes(signIn)) throw new Error('--sign-in is fake or existing.')
const simulateSwap = has('--no-simulate-swap')
  ? false
  : has('--simulate-swap') || profileMode === 'isolated'
const quitWith = flag('--quit-with', 'sigterm')
if (!['sigterm', 'applescript'].includes(quitWith))
  throw new Error('--quit-with is sigterm or applescript.')
const fault = flag('--fault')
if (fault && !['sign-out', 'lose-setting', 'lose-recording'].includes(fault)) {
  throw new Error('--fault is sign-out, lose-setting or lose-recording.')
}
if (fault && profileMode !== 'isolated')
  throw new Error('--fault only damages an isolated profile.')
const settleMs = Number(flag('--download-settle-ms', synthetic ? '4000' : '20000'))
if (!has('--ignore-load') && loadavg()[0] > 30) {
  throw new Error(
    `The 1-minute load is ${loadavg()[0].toFixed(0)}; the proof starts apps and waits on timers. ` +
      'Retry when it is under 30 (or pass --ignore-load).'
  )
}

const gpuiSource = resolve(flag('--gpui-app', join(homedir(), 'Applications', 'Videorc GPUI.app')))
const electronSource = synthetic
  ? resolve(join(repoRoot, 'apps', 'desktop', 'node_modules', 'electron', 'dist', 'Electron.app'))
  : resolve(flag('--electron') ?? '')
if (!synthetic && !flag('--electron'))
  throw new Error('Pass --electron <Videorc.app> or --synthetic-electron.')
for (const bundle of [gpuiSource, electronSource]) {
  if (!existsSync(join(bundle, 'Contents', 'Info.plist')))
    throw new Error(`${bundle} is not an app bundle.`)
}

const outputRoot = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(repoRoot, 'output', 'crossover-proof')
)
mkdirSync(outputRoot, { recursive: true })
const run = mkdtempSync(join(outputRoot, 'run-'))
const log = (line) => console.log(`[crossover] ${line}`)
const steps = []
const step = (name, result, detail = '') => {
  steps.push({ name, result, detail })
  log(`${name}: ${result}${detail ? ` (${detail})` : ''}`)
}
const run$ = (command, args, options = {}) =>
  execFileSync(command, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], ...options })

function describeBuild(bundle, extra = {}) {
  const codesign = spawnSync('codesign', ['-dvv', bundle], { encoding: 'utf8' })
  return {
    path: bundle,
    bundleId: plist(bundle, 'CFBundleIdentifier'),
    version: plist(bundle, 'CFBundleShortVersionString'),
    executable: plist(bundle, 'CFBundleExecutable'),
    ...parseCodesign(`${codesign.stdout}\n${codesign.stderr}`),
    synthetic: false,
    ...extra
  }
}

const constants = bridgeConstants(
  readFileSync(join(repoRoot, 'apps', 'desktop', 'src', 'main', 'updater-bridge.ts'), 'utf8')
)

// The GPUI app under test: a scratch copy, optionally with a newer app binary and
// backend laid over it (the sentinel's published build of main).
const gpuiApp = join(run, 'gpui', 'Videorc.app')
mkdirSync(join(run, 'gpui'), { recursive: true })
run$('ditto', [gpuiSource, gpuiApp])
const gpuiBefore = describeBuild(gpuiApp)
const gpuiBackendOf = (bundle) => join(bundle, 'Contents', 'MacOS', 'videorc-backend')
const beforeBackendDefault = gpuiBackendOf(gpuiApp)
const gpuiBuild = flag('--gpui-build')
if (gpuiBuild) {
  for (const [name, to] of [
    ['Videorc', join(gpuiApp, 'Contents', 'MacOS', gpuiBefore.executable)],
    ['videorc-backend', gpuiBackendOf(gpuiApp)]
  ]) {
    const from = join(resolve(gpuiBuild), name)
    if (!existsSync(from)) throw new Error(`--gpui-build ${gpuiBuild} has no ${name}`)
    run$('cp', [from, `${to}.new`])
    run$('mv', [`${to}.new`, to])
  }
}
const gpui = describeBuild(gpuiApp)

// The Electron build: installed in a folder of its own, never /Applications.
const install = join(run, 'install', 'Videorc.app')
const cloud = signIn === 'fake' ? await startFakeVideorcCloud({ ...PROBE_ACCOUNT }) : null
const feed = await startFakeUpdateFeed()
let electron
let electronBackend
let updaterCjs = null
if (synthetic) {
  updaterCjs = await bundleUpdater({
    desktop: join(repoRoot, 'apps', 'desktop'),
    outDir: join(run, 'harness')
  })
  syntheticElectronCopy({
    electronApp: electronSource,
    bundle: install,
    bundleId: gpui.bundleId,
    version: '0.1.0',
    updaterCjs,
    // The installed build's own feed: nothing is behind it, so a build that is not
    // the bridge fails loudly instead of finding an update.
    feedUrl: 'http://127.0.0.1:9/',
    markerFile: null
  })
  electron = describeBuild(install, { synthetic: true })
  electronBackend = flag('--electron-backend', beforeBackendDefault)
} else {
  run$('mkdir', ['-p', join(run, 'install')])
  run$('ditto', [electronSource, install])
  electron = describeBuild(install)
  electronBackend = flag(
    '--electron-backend',
    join(install, 'Contents', 'Resources', 'videorc-backend')
  )
}
const marked = existsSync(join(install, 'Contents', 'Resources', constants.markerFile))
if (!existsSync(electronBackend))
  throw new Error(`No backend at ${electronBackend}; pass --electron-backend.`)
// A fake sign-in only ever talks to the fake cloud on 127.0.0.1. Checked on the
// binaries before any backend starts: a release backend would reach videorc.com
// at start and with the code exchange. A real Electron build's own bundled
// backend runs in the update step too, so it is checked as well.
if (signIn === 'fake') {
  const refusal = fakeCloudRefusal(
    fakeCloudBackends({
      synthetic,
      electronBackend,
      gpuiBackend: gpuiBackendOf(gpuiApp),
      install,
      exists: existsSync
    }),
    (path) => readFileSync(path)
  )
  if (refusal) throw new Error(refusal)
}
if (
  profileMode === 'isolated' &&
  (electron.signature === 'developer-id' || gpui.signature === 'developer-id')
) {
  throw new Error(
    'A Developer ID signed build under --profile-mode isolated would share this account’s installer state ' +
      '(~/Library/Caches/<bundle id>.ShipIt) and permissions with the installed app. Signed builds run only ' +
      'in a clean macOS user account: --profile-mode account (see --owner-steps).'
  )
}
step(
  'builds',
  'ok',
  `electron ${electron.bundleId} ${electron.version} ${electron.signature}${synthetic ? ' (synthetic)' : ''}; ` +
    `gpui ${gpui.bundleId} ${gpui.version} ${gpui.signature}; bridge marker ${marked ? 'present' : 'absent (rehearsal variable used)'}`
)

const profileDir = join(run, 'profile')
mkdirSync(profileDir, { recursive: true })
// The whole environment every backend and the installed app run with: the
// profile overrides removed from what this shell inherited, then the isolated
// profile's (or none, in a clean account).
const baseEnv = backendEnv({
  base: process.env,
  profileMode,
  profileDir,
  extra: cloud ? { VIDEORC_API_BASE_URL: cloud.url } : {}
})

async function capture(backend) {
  const settings = await backend.rpc('ui.settings.get', {})
  const account = await backend.rpc('account.get', {})
  const devices = await backend.rpc('devices.list', {})
  const library = await backend.rpc('sessions.list', { limit: 200 })
  return {
    settings: settingsView(settings),
    account: accountView(account),
    grants: grantsView(devices),
    library: libraryView(library, existsSync),
    raw: { account, warnings: devices.warnings, deviceCount: devices.devices.length }
  }
}

let runningApp = null
let heldLock = null
// A signal aborts the run: every wait below rejects, so each backend is stopped by
// its own finally, the app by the outer one, and the report is still written.
const abort = new AbortController()
let interrupted = null
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.once(signal, () => {
    interrupted = signal
    abort.abort(new Error(`interrupted by ${signal}`))
  })
}
const aborted = new Promise((_, reject) =>
  abort.signal.addEventListener('abort', () => reject(abort.signal.reason), { once: true })
)
aborted.catch(() => {})
/** `promise`, or a rejection as soon as the run is interrupted. */
const guard = (promise) => Promise.race([promise, aborted])
const sleep = (ms) => guard(new Promise((resolveWait) => setTimeout(resolveWait, ms)))
const isRunning = (child) => child.exitCode === null && child.signalCode === null
/**
 * Stops the installed app this run spawned (its own pid, never its process
 * group: Squirrel's ShipIt helper must outlive it to install the update).
 */
async function stopOwnApp(child, exited) {
  if (!isRunning(child)) return
  try {
    process.kill(child.pid, 'SIGTERM')
  } catch {
    return
  }
  const done = await Promise.race([
    exited.then(() => true),
    new Promise((resolveWait) => setTimeout(() => resolveWait(false), 10_000).unref())
  ])
  if (!done && isRunning(child)) {
    try {
      process.kill(child.pid, 'SIGKILL')
    } catch {
      // already gone
    }
  }
}
let runningExited = null

const report = { run, mode: { profileMode, signIn, simulateSwap, synthetic }, electron, gpui }
let failure = null
let before = null
let after = null
let swap = 'none'
const caches = join(homedir(), 'Library', 'Caches')
const ownState = [join(caches, `${gpui.bundleId}.ShipIt`), join(caches, gpui.bundleId)].filter(
  (path) => !existsSync(path)
)

try {
  // The guarded sleep ends a wait for the lock as soon as the run is interrupted.
  heldLock = await requireAppRunLock({ lane: 'crossover-proof', sleep })

  // --- BEFORE
  const backend = await startBackend({
    binary: electronBackend,
    env: baseEnv,
    log,
    signal: abort.signal
  })
  try {
    if (signIn === 'fake') {
      const intent = await guard(backend.rpcMain('account.auth.begin_intent', {}))
      await guard(
        backend.rpcMain('account.complete_sign_in', {
          code: 'crossover-code',
          state: 'crossover-state',
          verifier: 'crossover-verifier',
          intentGeneration: intent.intentGeneration
        })
      )
      if (cloud.requestsFor('/api/desktop/session/verify').length === 0) {
        throw new Error(
          'The backend never asked the fake cloud to verify the sign-in: it ignores VIDEORC_API_BASE_URL ' +
            '(a release build, which is pinned to videorc.com). Use --sign-in existing with a test account signed in by hand.'
        )
      }
    }
    await guard(backend.rpc('ui.settings.set', { put: { ...PROBE_SETTINGS.put } }))
    await guard(backend.rpc('ui.settings.set', { delete: [...PROBE_SETTINGS.delete] }))
    // A recording in the Electron build's Library, made by its own backend the way
    // Library → Import makes one: the file goes to the profile's recordings folder.
    const clip = join(run, 'fixtures', `${PROBE_RECORDING.title}.mp4`)
    mkdirSync(join(run, 'fixtures'), { recursive: true })
    run$('ffmpeg', [
      ...['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30'],
      ...['-f', 'lavfi', '-i', 'sine=frequency=440', '-t', '2'],
      ...['-c:v', 'mpeg4', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', clip]
    ])
    const source = await guard(
      backend.rpcMain('resource.capability.issue', { kind: 'input-file', path: clip })
    )
    await guard(backend.rpc('sessions.import', { sourceCapability: source.capabilityId }, 120_000))
    before = await guard(capture(backend))
  } finally {
    await backend.stop()
  }
  const seeded = seedFailures(before)
  if (seeded.length > 0)
    throw new Error(`The before state is not what was set: ${seeded.join('; ')}`)
  writeFileSync(join(run, 'before.json'), `${JSON.stringify(before, null, 2)}\n`)
  step(
    'before',
    'ok',
    `${Object.keys(before.settings.entries).length} settings, ${before.account.status}, grants ${Object.keys(before.grants.kinds).join('/')}, ${before.library.rows.length} Library row(s)`
  )

  // --- UPDATE
  const feedVersion = feedVersionFor({
    electronVersion: electron.version,
    gpuiVersion: gpui.version,
    synthetic
  })
  const zipName = `Videorc-${feedVersion}-mac-arm64.zip`
  const zipPath = join(run, zipName)
  run$('ditto', ['-c', '-k', '--keepParent', gpuiApp, zipPath])
  feed.publish({ version: feedVersion, files: [{ name: zipName, bytes: readFileSync(zipPath) }] })
  rmSync(zipPath, { force: true })

  const updateOut = join(run, 'update')
  mkdirSync(updateOut, { recursive: true })
  const env = bridgeAppEnv({
    env: baseEnv,
    constants,
    feedUrl: feed.url,
    marked,
    synthetic,
    updateOut,
    home: join(run, 'home')
  })
  if (synthetic) mkdirSync(join(run, 'home'), { recursive: true })
  const app = (runningApp = spawn(join(install, 'Contents', 'MacOS', electron.executable), [], {
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    env
  }))
  const exited = (runningExited = new Promise((resolveExit) =>
    app.once('exit', (code, exitSignal) => resolveExit({ code, signal: exitSignal }))
  ))
  // A binary that cannot start is an 'error' event, not an exit.
  let spawnError = null
  app.once('error', (error) => {
    spawnError = error
  })
  const appLog = []
  for (const stream of [app.stdout, app.stderr])
    stream.on('data', (chunk) => appLog.push(String(chunk)))
  const appTail = () => appLog.join('').split('\n').slice(-12).join('\n')
  const deadline = Date.now() + 180_000
  while (
    Date.now() < deadline &&
    feed.requestsFor(zipName).filter((r) => r.status === 200).length === 0
  ) {
    if (spawnError)
      throw new Error(`The installed Electron build did not start: ${spawnError.message}`)
    if (!isRunning(app)) {
      throw new Error(
        `The installed Electron build exited (${app.exitCode ?? app.signalCode}) before it downloaded the GPUI app:\n${appTail()}`
      )
    }
    await sleep(500)
  }
  if (feed.requestsFor(zipName).length === 0) {
    // The outer finally stops it (its own pid only).
    throw new Error('The installed Electron build never downloaded the GPUI app from the feed.')
  }
  // The download, its checksum and the hand-off to the installer settle.
  await sleep(settleMs)
  step('download', 'ok', `${feed.requests.map((r) => `${r.path} ${r.status}`).join(', ')}`)

  // Quit it as a user would: a quit hands a downloaded update to the installer.
  // SIGTERM is Electron's graceful quit (it emits before-quit); `--quit-with
  // applescript` asks the installed app to quit by its path instead, which needs the
  // account to allow this terminal to control it.
  if (!isRunning(app)) {
    throw new Error(
      `The installed Electron build exited (${app.exitCode ?? app.signalCode}) before it was quit:\n${appTail()}`
    )
  }
  if (quitWith === 'applescript') {
    run$('osascript', ['-e', `tell application ${JSON.stringify(install)} to quit`])
  } else {
    process.kill(app.pid, 'SIGTERM')
  }
  await guard(
    Promise.race([exited, new Promise((resolveWait) => setTimeout(resolveWait, 30_000).unref())])
  )
  writeFileSync(join(run, 'app-process.log'), appLog.join(''))
  if (isRunning(app)) {
    // Still up 30 s after the quit: not a quit a user makes. The outer finally
    // stops it (its own pid; ShipIt is never touched).
    throw new Error(
      'The installed Electron build was still running 30 s after it was asked to quit.'
    )
  }
  runningApp = null

  const isGpui = () => {
    try {
      return (
        plist(install, 'CFBundleShortVersionString') === gpui.version &&
        existsSync(join(install, 'Contents', 'MacOS', gpui.executable))
      )
    } catch {
      return false
    }
  }
  // What the installer and the updater said, wherever this run can read it: the
  // app's own output, Squirrel's log, the synthetic app's updater events, and the
  // backend's log in the profile (a release app writes its updater lines there).
  const refusalPattern = /did not pass validation|code failed to satisfy/i
  const readText = (path) => (existsSync(path) ? readFileSync(path, 'utf8') : '')
  const installerEvidence = () => {
    const shipItLog = join(caches, `${gpui.bundleId}.ShipIt`, 'ShipIt_stderr.log')
    const events = existsSync(join(updateOut, 'verdict.json'))
      ? JSON.parse(readText(join(updateOut, 'verdict.json'))).events.map((event) => event.message)
      : []
    const backendLogs =
      profileMode === 'isolated'
        ? run$('find', [join(profileDir, 'app-data'), '-name', 'backend.log*'])
            .split('\n')
            .filter(Boolean)
            .map(readText)
        : []
    return [
      readText(join(run, 'app-process.log')),
      readText(shipItLog),
      events.join('\n'),
      ...backendLogs
    ].join('\n')
  }
  // Squirrel checks the update's signature as soon as it has it, so a refusal is
  // visible long before (or without) the swap; a real swap needs the quit's install.
  const swapDeadline = Date.now() + 90_000
  while (Date.now() < swapDeadline && !isGpui() && !refusalPattern.test(installerEvidence())) {
    await sleep(1000)
  }
  const evidence = installerEvidence()
  writeFileSync(join(run, 'installer-evidence.log'), evidence.split('\n').slice(-60).join('\n'))
  const gracefulQuit = synthetic ? existsSync(join(updateOut, 'before-quit')) : null
  if (isGpui()) {
    swap = 'real'
    step('swap', 'real', 'the installer replaced the app')
  } else {
    swap = refusalPattern.test(evidence) ? 'refused' : 'none'
    const reason =
      swap === 'refused'
        ? 'the installer refused it: the code signature does not satisfy the running app’s requirement (expected for ad-hoc builds)'
        : `the installer did not swap the app${
            gracefulQuit === false
              ? ' (the quit was not a graceful one: try --quit-with applescript)'
              : ''
          }`
    step('swap', swap, reason)
    if (simulateSwap) {
      rmSync(install, { recursive: true, force: true })
      run$('ditto', [gpuiApp, install])
      swap = 'simulated'
      step('swap', 'simulated', 'ditto put the GPUI app where the installer would have')
    } else {
      throw new Error(
        `The installer did not swap the app (${swap}); with --no-simulate-swap the run stops here.`
      )
    }
  }

  // --- Self-test fault: the update "lost" something. The run must then FAIL.
  if (fault === 'sign-out') {
    rmSync(join(profileDir, 'app-data', 'videorc-secrets.json'), { force: true })
    step('fault', 'injected', 'the secrets file (the sign-in) was removed')
  } else if (fault === 'lose-setting') {
    run$('sqlite3', [
      join(profileDir, 'app-data', 'videorc.sqlite3'),
      "delete from app_settings where key = 'ui:crossover.theme'"
    ])
    step('fault', 'injected', 'the setting crossover.theme was deleted from the store')
  } else if (fault === 'lose-recording') {
    run$('sqlite3', [
      join(profileDir, 'app-data', 'videorc.sqlite3'),
      `update sessions set library_hidden = 1 where title = '${PROBE_RECORDING.title}'`
    ])
    step('fault', 'injected', `the recording ${PROBE_RECORDING.title} was hidden from the Library`)
  }

  // --- AFTER
  const afterBackend = await startBackend({
    binary: gpuiBackendOf(install),
    env: baseEnv,
    log,
    signal: abort.signal
  })
  try {
    after = await guard(capture(afterBackend))
  } finally {
    await afterBackend.stop()
  }
  writeFileSync(join(run, 'after.json'), `${JSON.stringify(after, null, 2)}\n`)
  step('after', 'ok', `${after.account.status}`)
} catch (error) {
  failure = error instanceof Error ? error.message : String(error)
  step('run', 'FAILED', failure)
} finally {
  if (runningApp) await stopOwnApp(runningApp, runningExited)
  heldLock?.release()
  await feed.close()
  await cloud?.close()
  for (const path of ownState) rmSync(path, { recursive: true, force: true })
}

const comparison = before && after ? compareStates(before, after) : null
const verdict = qualification({ electron, gpui, swap, signIn, profileMode })
const passed = failure === null && comparison?.ok === true
report.steps = steps
report.swap = swap
report.comparison = comparison
report.qualification = verdict
report.failure = failure
writeFileSync(join(run, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)

const cell = (value) => `\`${JSON.stringify(value).slice(0, 80).replaceAll('|', '/')}\``
const md = [
  `# Crossover proof: ${passed ? (verdict.qualifies ? 'QUALIFYING RUN' : 'DRY RUN (passed, not the proof)') : 'FAILED'}`,
  '',
  failure ? `Failure: ${failure}` : '',
  '',
  verdict.qualifies ? 'Every requirement of the proof is met.' : 'Not the proof, because:',
  ...verdict.reasons.map((reason) => `- ${reason}`),
  '',
  '## Builds',
  `- Electron: ${electron.bundleId} ${electron.version}, ${electron.signature}, team ${electron.teamId}${electron.synthetic ? ' (synthetic stand-in)' : ''}`,
  `- GPUI: ${gpui.bundleId} ${gpui.version}, ${gpui.signature}, team ${gpui.teamId}`,
  `- Bridge marker in the Electron build: ${marked ? 'yes' : 'no (the rehearsal variable and a loopback feed were used)'}`,
  '',
  '## Steps',
  ...steps.map((s) => `- ${s.name}: ${s.result}${s.detail ? ` (${s.detail})` : ''}`),
  '',
  '## Before and after',
  '| area | item | before | after | same |',
  '|---|---|---|---|---|',
  ...(comparison?.items ?? []).map(
    (item) =>
      `| ${item.area} | ${item.name} | ${cell(item.before)} | ${cell(item.after)} | ${item.same ? 'yes' : '**NO**'} |`
  ),
  '',
  '## What only the owner can do',
  ...ownerSteps().map((line) => `    ${line}`),
  ''
].join('\n')
writeFileSync(join(run, 'report.md'), md)
log(`evidence ${run}`)
log(
  passed
    ? verdict.qualifies
      ? 'PASS: QUALIFYING RUN'
      : `PASS (dry run, not the proof): ${verdict.reasons.length} reason(s) in report.md`
    : `FAIL: ${failure ?? 'a compared item changed'}`
)
process.exit(interrupted ? 130 : passed ? 0 : 1)
