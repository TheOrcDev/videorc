#!/usr/bin/env node
// `pnpm proof:parity`: the parity proof sweep (plan 260, slice C3). For each state of the GPUI app (a scenario: a page
// with some clicks, or a gallery screen) it shoots the Videorc window in dark, light and Increase Contrast, dumps the
// accessibility tree, and optionally walks Tab. It then judges each parity line (scripts/lib/parity-proof-rows.mjs)
// by the line's words, accessible name and `focus` action, and writes a summary a PR can cite.
//
//   pnpm proof:parity --build <dir with Videorc and videorc-backend> [--out <records dir>]
//   pnpm proof:parity --screens studio,sources      sweep gallery screens instead of the default 45 lines
//   pnpm proof:parity --keywalk                     also walk Tab and Shift-Tab with injected keys (no OS focus)
//   pnpm proof:parity --summarize <run dir>         rebuild the summary from existing records, no app
//   pnpm proof:parity --mitm --scenarios <file>     the proof launch runs behind scripts/backend-mitm.mjs: the
//                                                   scenarios file's `LAUNCH.initOverrides` apply from the first
//                                                   frame, and steps `{ mitm: { method: override } }`,
//                                                   `{ mitmClear: true }` and `{ event, payload }` force backend
//                                                   replies and events (the seeding launch never runs behind it)
//   PROOF_APP_LOG=1 pnpm proof:parity …             print the app's and backend's log lines (`[app] …`), to see
//                                                   why an app stopped answering (a debug panic)
//
// Records go OUTSIDE the repo (`--out`, else $VIDEORC_PARITY_PROOF_DIR, else ~/videorc-parity-proof); a folder inside
// the checkout is refused. States whose shots list the owner's open windows (PRIVATE_STATES) keep their records in
// `<run>/private/`, the summary cites them by state name only, and `private/` is deleted when the summary is written
// (`--keep-private` keeps it). Nothing in `private/` is ever copied elsewhere or committed.
//
// Safety: it takes the app run lock and waits for load under 30; it stops every app it launched on every exit path
// (a signal or an uncaught error included, by recorded pid, never by name); the Tab walk by real OS activation
// (`--tabwalk`, macOS only, needs PARITY_OWNER_AWAY=1) additionally waits while a person is at the machine
// (HIDIdleTime under 120 s). `--keywalk` sends keys into the Videorc process over its smoke socket and never takes OS focus.
//
// macOS shoots windows with `screencapture -l <window id>`; other platforms use the ui-driver's `capture-page` (on
// Windows a PrintWindow of the client area). Windows was first run on 2026-12-08 (#2786). Off macOS the scene picker has
// no app cards, so the picker scenarios seed fixture devices (`studio-screen-privacy-seed`) and pick two of them, and
// rows and scenarios for lines that are `n/a` on this platform (`platforms` in parity-proof-rows.mjs) are left out.

import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import net from 'node:net'
import { homedir, loadavg, tmpdir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'
import { launchDevApp } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { createMitmControl } from './lib/backend-mitm.mjs'
import { SCREENS, WINDOW, LOOKS } from './lib/gpui-gallery.mjs'
import {
  PROOF_LOOKS,
  SWAY_BOUNDS_COMMAND_ROLES,
  buildSwayBoundsCommand,
  buildSwayFocusCommand,
  buildVerdicts,
  collectNodes,
  createRestoreTracker,
  fieldsProblem,
  flatTree,
  focusedStop,
  focusedKey,
  isInside,
  lookParams,
  ownedProcessTree,
  platformModifiers,
  playerPictureProblem,
  parseHidIdleTime,
  parseProcessTable,
  PROCESS_TABLE_TIMEOUT_MS,
  renderSummary,
  rowSpecProblem,
  runCommandStep,
  runWithCleanup,
  selectSwayWindow,
  shiftTabExpectation,
  treeProblem,
  stopName,
  waitForQuiet,
  WINDOWS_PROCESS_TABLE_COMMAND,
  withPreservedClipboard,
  withScrollIntoView
} from './lib/parity-proof.mjs'
import { onPlatform, PRIVATE_STATES, ROWS, SCENARIOS } from './lib/parity-proof-rows.mjs'
import * as seedLib from './lib/rust-ui-baseline-profile.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { createUiDriver, gpuiSelector } from './lib/ui-driver.mjs'

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const { values } = parseArgs({
  allowNegative: true,
  options: {
    area: { type: 'string', default: 'parity' },
    screens: { type: 'string' },
    scenarios: { type: 'string' },
    rows: { type: 'string' },
    only: { type: 'string' },
    build: { type: 'string' },
    out: { type: 'string' },
    private: { type: 'string' },
    depth: { type: 'string', default: '40' },
    contrast: { type: 'boolean', default: true },
    tabwalk: { type: 'boolean', default: false },
    keywalk: { type: 'boolean', default: false },
    camera: { type: 'boolean', default: false },
    'real-devices': { type: 'boolean', default: false },
    mitm: { type: 'boolean', default: false },
    'max-tabs': { type: 'string', default: '120' },
    'keep-private': { type: 'boolean', default: false },
    summarize: { type: 'string' },
    overwrite: { type: 'boolean', default: false }
  }
})

const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const log = (line) => console.log(`proof: ${line}`)
const isMac = process.platform === 'darwin'
const looks = values.contrast ? PROOF_LOOKS : LOOKS

// `pathToFileURL`: a bare Windows path (C:...) is not an import specifier.
const loadModule = async (file, fallback) =>
  file ? await import(pathToFileURL(resolve(file)).href) : fallback
// A scenarios or rows file may export `SCENARIOS` / `ROWS` or, as the older scratch scenario files do, a default array.
// An entry with `platforms` runs only there (the default set is filtered already; an area file's is filtered here).
const scenarioModule = await loadModule(values.scenarios, { SCENARIOS })
const scenarioSet = (scenarioModule.SCENARIOS ?? scenarioModule.default).filter((entry) =>
  onPlatform(entry)
)
const rowModule = await loadModule(values.rows, { ROWS })
const rowSet = (rowModule.ROWS ?? rowModule.default).filter((row) => onPlatform(row))
// Fail closed before a sweep or a --summarize: a row that checks nothing would otherwise read as a pass.
const badRows = rowSet.flatMap((spec) => {
  const problem = rowSpecProblem(spec)
  return problem ? [`${spec?.row} (${spec?.title}): ${problem}`] : []
})
if (badRows.length > 0) throw new Error(`Rows that cannot be judged:\n${badRows.join('\n')}`)
// A scenarios or rows file's own PRIVATE_STATES are private too, without --private.
const privateStates = new Set([
  ...PRIVATE_STATES,
  ...(scenarioModule.PRIVATE_STATES ?? []),
  ...(rowModule.PRIVATE_STATES ?? []),
  ...(values.private ? values.private.split(',') : [])
])
const isPrivate = (id) => privateStates.has(id)
const launchOverrides = scenarioModule.LAUNCH?.initOverrides ?? null
// `LAUNCH.before({ profileDir })`: an async function run once before the proof launch (not the seeding one), answering a
// function that undoes it; the undo runs on every exit path. A state the app only reads at start that only another
// process can make (a global key another app holds), or a file in the run's profile the app reads at start.
const launchBefore = scenarioModule.LAUNCH?.before ?? null
let undoBefore = null
if (launchOverrides && !values.mitm) {
  throw new Error(
    'The scenarios file has launch overrides (LAUNCH.initOverrides): run it with --mitm.'
  )
}

// -- records ----------------------------------------------------------------------------------------------------------

const recordsRoot = resolve(
  values.out ?? process.env.VIDEORC_PARITY_PROOF_DIR ?? join(homedir(), 'videorc-parity-proof')
)
if (isInside(recordsRoot, repo)) {
  throw new Error(
    `Records go outside the repo (they hold window shots): ${recordsRoot} is inside ${repo}.`
  )
}

function recordReaders(runDir) {
  const base = (id) => (isPrivate(id) ? join(runDir, 'private') : runDir)
  const readJson = (path) => (existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : null)
  return (id) => {
    const tree = readJson(join(base(id), `${id}-tree.json`))
    return {
      nodes: tree ? collectNodes(tree) : [],
      result: readJson(join(base(id), `${id}-result.json`)) ?? {},
      shots: Object.fromEntries(
        PROOF_LOOKS.map((look) => [look, existsSync(join(base(id), `${id}-${look}.png`))])
      ),
      private: isPrivate(id)
    }
  }
}

function writeSummary(runDir, build) {
  const verdicts = buildVerdicts({ rows: rowSet, readState: recordReaders(runDir) })
  const title = 'Parity proof sweep'
  writeFileSync(
    join(runDir, 'summary.md'),
    renderSummary({ title, verdicts, runName: basename(runDir), build })
  )
  writeFileSync(join(runDir, 'summary.json'), `${JSON.stringify(verdicts, null, 2)}\n`)
  const passed = verdicts.filter((verdict) => verdict.pass).length
  log(
    `summary: PASS ${passed} / FAIL ${verdicts.length - passed} of ${verdicts.length} -> ${join(runDir, 'summary.md')}`
  )
  if (!values['keep-private']) {
    rmSync(join(runDir, 'private'), { recursive: true, force: true })
    log('private/ deleted (it listed personal window titles); use --keep-private to keep it')
  }
}

if (values.summarize) {
  const dir = resolve(values.summarize)
  // A finished run's private states are gone (their records were deleted with the summary), so a rebuilt summary
  // would judge those lines as missing: never replace the summary a run wrote unless asked.
  if (existsSync(join(dir, 'summary.md')) && !values.overwrite) {
    throw new Error(
      `${join(dir, 'summary.md')} exists; --summarize --overwrite replaces it (lines whose states were private will then read as missing).`
    )
  }
  writeSummary(dir, values.build)
  process.exit(0)
}

const runDir = join(recordsRoot, values.area)
mkdirSync(runDir, { recursive: true })
mkdirSync(join(runDir, 'private'), { recursive: true })
const recordPath = (id, name) => join(isPrivate(id) ? join(runDir, 'private') : runDir, name)

// -- guards -----------------------------------------------------------------------------------------------------------

if (values.tabwalk) {
  if (!isMac)
    throw new Error(
      '--tabwalk activates the app by OS focus and is macOS only; use --keywalk elsewhere.'
    )
  if (process.env.PARITY_OWNER_AWAY !== '1') {
    throw new Error(
      '--tabwalk activates the app and takes keyboard focus. Run it only with the owner away, with PARITY_OWNER_AWAY=1.'
    )
  }
}
const onAir = join(homedir(), 'Library', 'Application Support', 'Videorc', 'on-air.json')
if (isMac && existsSync(onAir))
  throw new Error('Videorc is on air (on-air.json exists): no app runs now.')
const idleSeconds = () => {
  if (!isMac) return null
  try {
    return parseHidIdleTime(
      execFileSync('ioreg', ['-c', 'IOHIDSystem', '-d', '4'], {
        encoding: 'utf8',
        maxBuffer: 16 * 1024 * 1024
      })
    )
  } catch {
    return null
  }
}
const waitForQuietMac = (label) => waitForQuiet({ read: idleSeconds, sleep, log, label })

// An app run starts only with the 1-minute load under 30 (checked again every minute).
while (loadavg()[0] >= 30) {
  log(`load ${loadavg()[0].toFixed(0)} is 30 or more; waiting a minute`)
  await sleep(60_000)
}
const lock = await requireAppRunLock({
  lane: 'parity-proof',
  onWait: (owner) =>
    log(
      `waiting for the app run lock (held by ${owner?.lane ?? 'someone'}${owner?.pid ? `, pid ${owner.pid}` : ''})`
    )
})

// -- the app ----------------------------------------------------------------------------------------------------------

const buildDir = realpathSync(
  resolve(values.build ?? process.env.VIDEORC_PARITY_PROOF_BUILD ?? join(repo, 'target', 'debug'))
)
const scratch = mkdtempSync(join(tmpdir(), 'parity-proof-bin-'))
const releaseDir = join(scratch, 'target', 'release')
mkdirSync(releaseDir, { recursive: true })
const place = (name) => {
  const target = join(releaseDir, name)
  try {
    linkSync(join(buildDir, name), target)
  } catch {
    copyFileSync(join(buildDir, name), target)
  }
  return target
}
const exe = process.platform === 'win32' ? '.exe' : ''
const bins = { app: place(`Videorc${exe}`), backend: place(`videorc-backend${exe}`) }
// Connect an agent's bridge beside the app, when the build has one: under `--mitm` the app's backend is Node, so the
// app looks for the bridge beside itself (`agent_bridge::bundled_dir`).
if (existsSync(join(buildDir, `videorc-mcp${exe}`))) place(`videorc-mcp${exe}`)
const stateDir = mkdtempSync(join(tmpdir(), 'parity-proof-'))
const shotsDir = join(stateDir, 'shots')
mkdirSync(shotsDir, { recursive: true })

const freePort = () =>
  new Promise((resolvePort, rejectPort) => {
    const server = net.createServer()
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => resolvePort(port))
    })
    server.on('error', rejectPort)
  })
// `--mitm`: the proof launch's backend proxy and its control client (the seeding launch never uses it).
let mitm = null
const mitmLaunch = async () => {
  const controlPort = await freePort()
  mitm = createMitmControl(controlPort)
  return {
    env: {
      VIDEORC_REAL_BACKEND: bins.backend,
      VIDEORC_MITM_CONTROL_PORT: String(controlPort),
      ...(launchOverrides ? { VIDEORC_MITM_INIT_OVERRIDES: JSON.stringify(launchOverrides) } : {}),
      ...mitmBackend().env
    },
    backend: mitmBackend().program
  }
}
// The proxy is a Node script the app starts as its backend. Windows can't start a .mjs as a program, and a .cmd shim
// would put cmd.exe between the app and Node: the app accepts only a backend that is its child or its child's child
// (`process.rs`, the OWNERSHIP lineage). So there the app starts this Node itself, with an empty main script (its
// stdin is null) and the proxy preloaded through NODE_OPTIONS, which the proxy removes before it starts the backend.
const mitmBackend = () => {
  const script = join(repo, 'scripts', 'backend-mitm.mjs')
  if (process.platform !== 'win32') return { program: script, env: {} }
  return {
    program: process.execPath,
    env: { NODE_OPTIONS: `--import="${pathToFileURL(script).href}"` }
  }
}

const launchRaw = (behindMitm = null) =>
  launchDevApp({
    env: {
      ...(behindMitm?.env ?? {}),
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: shotsDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_PREMIUM_FEATURES: 'basic',
      // `--real-devices`: the run opts in to a real camera or microphone (a scenario that needs the owner at one). The
      // launcher takes the opt-in only from the launch itself, never from the shell.
      ...(values['real-devices'] ? { VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1' } : {}),
      ...(values.camera
        ? { VIDEORC_FIXTURE_CAMERA: join(repo, 'scripts', 'fixtures', 'camera-background') }
        : {})
    },
    spawnSpec: {
      command: bins.app,
      args: ['--backend', behindMitm?.backend ?? bins.backend, '--workspace', repo],
      cwd: repo
    },
    timeoutMs: 180_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready'],
    ...(process.env.PROOF_APP_LOG ? { onLine: (line) => console.log(`[app] ${line}`) } : {})
  })

// Every exit path stops the apps this run launched, by recorded pid and its descendants (a SIGINT or an error thrown
// inside an event handler skips `finally`, and once left an app and its backend running under launchd). Nothing here
// matches processes by name. W198: an app is forgotten once it is stopped, and the pid walk only takes processes that
// the app (or one of its children) can have started (`ownedProcessTree`): on Windows a bare parent-pid walk from a
// dead app's number reached processes that were never ours, on a hosted runner the runner's own.
const isWindows = process.platform === 'win32'
const launched = new Set()
const launch = async (behindMitm = null) => {
  const notBefore = Date.now()
  const started = await launchRaw(behindMitm)
  const owned = { started, notBefore, exitedAt: null }
  started.process?.once('exit', () => {
    owned.exitedAt = Date.now()
  })
  launched.add(owned)
  return {
    ...started,
    stop: async () => {
      const result = await started.stop()
      launched.delete(owned)
      return result
    }
  }
}
const processTable = () => {
  try {
    // Windows has no ps: the same pid/parent table from Win32_Process, with each process's creation time.
    const listing = isWindows
      ? execFileSync('pwsh', ['-NoProfile', '-Command', WINDOWS_PROCESS_TABLE_COMMAND], {
          encoding: 'utf8',
          timeout: PROCESS_TABLE_TIMEOUT_MS,
          killSignal: 'SIGKILL'
        })
      : execFileSync('ps', ['-axo', 'pid=,ppid='], {
          encoding: 'utf8',
          timeout: PROCESS_TABLE_TIMEOUT_MS,
          killSignal: 'SIGKILL'
        })
    return parseProcessTable(listing)
  } catch {
    // No table (or a WMI query that hung past its timeout): the app's own stop() is all there is.
    return null
  }
}
const childAlive = (child) => child && child.exitCode == null && child.signalCode == null
const killRecorded = async ({ started, notBefore, exitedAt }) => {
  const root = started.process?.pid
  const table = processTable()
  if (!root || !table) return
  const pids = ownedProcessTree(table, root, {
    rootAlive: childAlive(started.process),
    notBefore,
    exitedAt,
    requireTimes: isWindows
  })
  if (pids.length > 0) log(`reaping recorded pid(s) ${pids.join(', ')}`)
  for (const target of pids) {
    try {
      process.kill(target, 'SIGTERM')
    } catch {
      /* Already gone. */
    }
  }
  // Windows' SIGTERM is TerminateProcess already, and a second pass by number could hit a pid reused in between.
  if (isWindows) return
  await sleep(3000)
  for (const target of pids) {
    try {
      process.kill(target, 0)
      process.kill(target, 'SIGKILL')
    } catch {
      /* Gone. */
    }
  }
}
const cleanup = async () => {
  for (const owned of [...launched]) {
    await Promise.race([owned.started.stop().catch(() => {}), sleep(15_000)])
    await killRecorded(owned)
    launched.delete(owned)
  }
  if (undoBefore) {
    const undo = undoBefore
    undoBefore = null
    await Promise.resolve()
      .then(undo)
      .catch((error) => log(`LAUNCH.before's undo failed: ${error.message}`))
  }
  rmSync(scratch, { recursive: true, force: true })
  rmSync(stateDir, { recursive: true, force: true })
  lock.release()
}
let dying = false
const die = async (why) => {
  if (dying) return
  dying = true
  log(`fatal (${why}); stopping the recorded app pids`)
  await cleanup()
  process.exit(1)
}
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(signal, () => die(signal))
process.on('uncaughtException', (error) => die(error?.stack ?? String(error)))
process.on('unhandledRejection', (error) => die(error?.stack ?? String(error)))

// The baseline's profile (the same backend seed and UI settings as the gallery).
async function seed(app) {
  const smoke = app.connections['preview-motion-ready']
  const { connectBackend, request } = await import('./smoke-recording-session.mjs')
  const socket = await connectBackend(app.connections['backend-ready'], 60_000)
  const rpc = (method, params = {}) => request(socket, 60_000, method, params)
  const command = (name, params = {}) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs: 60_000 })
  try {
    const recordingsDir = join(stateDir, 'recordings')
    mkdirSync(recordingsDir, { recursive: true })
    const fixtures = seedLib.baselineFixtureFiles(join(stateDir, 'fixtures'))
    const backend = await seedLib.seedBaselineBackend({
      rpc,
      smoke: command,
      fixtures,
      recordingsDir,
      log
    })
    const current = await rpc('ui.settings.get', { keys: ['videorc.captureConfig'] })
    const stored =
      current?.values?.['videorc.captureConfig'] ?? current?.entries?.['videorc.captureConfig']
    const config = typeof stored === 'string' ? JSON.parse(stored) : (stored ?? {})
    const patch = seedLib.baselineCaptureConfigPatch()
    const merged = { ...config, ...patch, sources: { ...config.sources, ...patch.sources } }
    delete merged.baselineSink
    const streaming = merged.streaming ?? { enabled: false, mode: 'single', targets: [] }
    streaming.enabled = true
    streaming.targets = (streaming.targets ?? []).map((target) => {
      if (!(target.id in backend.keys)) return target
      const seeded = {
        ...target,
        enabled: true,
        streamKey: '',
        streamKeyPresent: true,
        streamKeySecretRef: backend.keys[target.id],
        updatedAt: seedLib.BASELINE_SEED_TIME
      }
      if (target.id === 'custom') {
        seeded.serverUrl = patch.baselineSink.serverUrl
        seeded.urlMode = 'server-and-key'
        seeded.authMode = 'manual-rtmp'
      }
      return seeded
    })
    merged.streaming = streaming
    merged.layout = { ...merged.layout, layoutPreset: 'screen-only' }
    merged.lastHorizontalPreset = 'screen-only'
    const visual = { layout: merged.layout, sources: merged.sources, background: null }
    const scenes = seedLib.baselineScenes(visual)
    const workingScene = seedLib.baselineWorkingScene(visual)
    await rpc('ui.settings.set', {
      put: {
        ...seedLib.baselineUiSettings({ whatsNewVersion: '9999.0.0' }),
        'videorc.captureConfig': JSON.stringify(merged),
        'videorc.scene-presets.v1': JSON.stringify(scenes),
        'videorc.working-scene.v1': JSON.stringify(workingScene),
        'videorc.firstRun': JSON.stringify({
          version: 2,
          status: 'done',
          step: 'permissions',
          goal: 'stream',
          updatedAt: seedLib.BASELINE_SEED_TIME
        })
      },
      delete: ['videorc.scenes.v2']
    })
    const hold = await seedLib.holdSeededScenes({ rpc, scenes, workingScene })
    log(
      hold.held
        ? `seeded scenes held${hold.rewrites > 0 ? ` (written again ${hold.rewrites}x after the Studio's own save)` : ''}`
        : 'seeded scenes did NOT hold: the Studio kept writing its own; scene lines will fail'
    )
  } finally {
    socket.close()
  }
}

// -- the sweep --------------------------------------------------------------------------------------------------------

try {
  log('seeding')
  const seeding = await launch()
  try {
    await seed(seeding)
  } finally {
    await seeding.stop()
  }
  if (launchBefore) undoBefore = await launchBefore({ profileDir: join(stateDir, 'profile') })
  const app = await launch(values.mitm ? await mitmLaunch() : null)
  const smoke = app.connections['preview-motion-ready']
  const command = async (name, params = {}, timeoutMs = 30_000) => {
    try {
      return await requestSmokeCommand(smoke, name, params, { timeoutMs })
    } catch (error) {
      if (
        process.platform === 'linux' &&
        process.env.SWAYSOCK &&
        /Wayland/i.test(String(error?.message ?? error))
      ) {
        if (name === 'raise-window') {
          const swayTree = JSON.parse(
            execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' })
          )
          const target = selectSwayWindow(swayTree, {
            pid: app.process.pid,
            role: params?.role ?? null
          })
          const cmd = buildSwayFocusCommand(target?.id)
          if (cmd) {
            execFileSync('swaymsg', [cmd], { stdio: 'ignore' })
            return { ok: true, windowId: target.id, swayFocused: true }
          }
          return { ok: true, windowId: null }
        }
        const role = SWAY_BOUNDS_COMMAND_ROLES[name]
        if (role) {
          const swayTree = JSON.parse(
            execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' })
          )
          const target = selectSwayWindow(swayTree, { pid: app.process.pid, role })
          const cmd = buildSwayBoundsCommand(target?.id, params)
          if (cmd) {
            execFileSync('swaymsg', [cmd], { stdio: 'ignore' })
            return { ok: true, swayResized: true }
          }
        }
      }
      throw error
    }
  }
  const ui = createUiDriver(smoke, { app: 'gpui' })
  await command('resize-window', WINDOW)
  let mainWindowId = null
  const windowId = {}
  try {
    const raised = await command('raise-window', { role: 'main', level: 'floating', focus: false })
    mainWindowId = raised?.windowId == null ? null : String(raised.windowId)
  } catch (error) {
    log(`raise-window: ${error.message}`)
  }
  if (values.tabwalk) {
    if (!(await waitForQuietMac('activation')))
      throw new Error('a person stayed at the Mac for 30 min; no activation')
    execFileSync('osascript', [
      '-l',
      'JavaScript',
      '-e',
      `ObjC.import('AppKit'); $.NSRunningApplication.runningApplicationWithProcessIdentifier(${app.process.pid}).activateWithOptions($.NSApplicationActivateIgnoringOtherApps)`
    ])
    await sleep(1500)
  }
  await sleep(800)

  // One window picture. macOS: `screencapture -l <window id>` (twice, so a late repaint is in the second);
  // elsewhere: the ui-driver's capture-page (untested there).
  // Shots that could not be taken (a capture-protected window such as Notes cannot be captured from outside, and the app's
  // own capture-page goes through the same screencapture): recorded on the state's result, never silently skipped.
  const shotFailures = []
  const shootRaw = async (file, name) => {
    if (isMac) {
      let id = windowId.main
      if (currentWindow) {
        const raised = await command('raise-window', {
          role: currentWindow,
          level: 'floating',
          focus: false
        })
        id = raised?.windowId == null ? null : String(raised.windowId)
      }
      if (id) {
        try {
          execFileSync('screencapture', ['-x', '-o', '-l', id, file], { stdio: 'ignore' })
          await sleep(600)
          execFileSync('screencapture', ['-x', '-o', '-l', id, file], { stdio: 'ignore' })
          return
        } catch {
          // A capture-protected window (the Notes window is hidden from recordings and streams by design) cannot be
          // captured from outside: take the app's own picture of it instead.
          log(
            `${name}: screencapture could not capture the window; using the app's own capture-page`
          )
        }
      }
    }
    if (process.platform === 'linux' && process.env.SWAYSOCK) {
      const swayTree = JSON.parse(
        execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' })
      )
      const target = selectSwayWindow(swayTree, { pid: app.process.pid, role: currentWindow })
      if (target) {
        const { x, y, width, height } = target.rect
        const geom = `${x},${y} ${width}x${height}`
        execFileSync('grim', ['-g', geom, file], { stdio: 'ignore' })
        await sleep(250)
        execFileSync('grim', ['-g', geom, file], { stdio: 'ignore' })
        return
      }
    }
    const shot = await ui.capture(name, currentWindow ? { window: currentWindow } : {})
    copyFileSync(shot.file, file)
  }
  windowId.main = mainWindowId
  const shoot = async (file, name) => {
    try {
      await shootRaw(file, name)
    } catch (error) {
      shotFailures.push(
        `${name}: ${String(error?.message ?? error)
          .split('\n')[0]
          .slice(0, 140)}`
      )
      log(
        `${name}: no picture (${String(error?.message ?? error)
          .split('\n')[0]
          .slice(0, 100)})`
      )
    }
  }
  const closeDock = async () => {
    try {
      let state = await command('preview-window-state')
      for (let i = 0; state && !state.closed && i < 2; i++) {
        await command('preview-toggle-open')
        await sleep(800)
        state = await command('preview-window-state')
      }
    } catch (error) {
      log(`dock: ${error.message}`)
    }
  }
  await command('open-tab', { tab: 'studio' }).catch(() => {})
  await sleep(1500)
  await closeDock()

  // A scenario may read a secondary window (`window: 'notes'`): its tree, its shots and its Tab walk come from that window
  // (every ui request takes a `window` field), and `windowSteps` act inside it. Raw smoke commands, since the driver's
  // click and key helpers act on the main window.
  let currentWindow = null
  const inWindow = () => (currentWindow ? { window: currentWindow } : {})
  const pressKey = (key, mods = []) => {
    const modifiers = platformModifiers(mods)
    return currentWindow
      ? command('ui-key', { key, modifiers, window: currentWindow }).catch(() => {})
      : ui.press(key, modifiers.length > 0 ? { modifiers } : {}).catch(() => {})
  }

  const readTree = async () => {
    let tree
    let lastError
    for (let attempt = 0; attempt < 10 && !tree; attempt++) {
      tree = await command('ui-tree', { depth: Number(values.depth), ...inWindow() }, 25_000).catch(
        (error) => {
          lastError = error.message
          return null
        }
      )
      if (!tree) await sleep(800)
    }
    if (!tree) throw new Error(`no tree: ${lastError}`)
    return tree
  }
  const labelsIn = (tree) =>
    new Set(
      collectNodes(tree)
        .map((node) => node.label)
        .filter(Boolean)
    )

  const scrollViewport =
    (windowName) =>
    ({ dx, dy }) =>
      command('ui-scroll', {
        ...(dx ? { dx } : {}),
        ...(dy ? { dy } : {}),
        ...(windowName ? { window: windowName } : {})
      })

  let currentId = ''
  // The restores armed by the current scenario's steps (`createRestoreTracker`).
  const restores = createRestoreTracker()
  // The look the current pass runs in (`firstLook` steps run in the first only).
  let currentLook = looks[0]
  const runSteps = async (steps, { window: windowName } = {}) => {
    for (const step of steps ?? []) {
      // `firstLook: true` runs the step in the first look only: a step that plays a sound out loud (a pad, a preview)
      // is heard once a run, not once a look. Its check belongs beside it, also `firstLook`.
      if (step.firstLook && currentLook !== looks[0]) continue
      // `unless: '<label>'` skips the step when a node with that name is already in the tree (a row that opens itself
      // on one platform and has to be opened on another; clicking an open row would close it).
      if (step.unless) {
        const tree = await command('ui-tree', {
          depth: Number(values.depth),
          ...(windowName ? { window: windowName } : inWindow())
        }).catch(() => null)
        if (tree && labelsIn(tree).has(step.unless)) continue
      }
      // `gone: '<label>'` waits (up to `timeoutMs`, 15 s by default) for a node with that name to leave the tree, such
      // as a sync the tab started on open that keeps its controls busy. It never fails: a state still busy shows up in
      // its rows' verdicts.
      if (step.gone) {
        const deadline = Date.now() + (step.timeoutMs ?? 15000)
        while (Date.now() < deadline) {
          const tree = await command('ui-tree', {
            depth: Number(values.depth),
            ...(windowName ? { window: windowName } : inWindow())
          }).catch(() => null)
          if (tree && !labelsIn(tree).has(step.gone)) break
          await sleep(300)
        }
        continue
      }
      // `check: { cmd: [name, params], fields, has, lacks, focused, window }` proves what a key did: the command's
      // answer must hold `fields`, the tree (of `window`, else the step's) must have `has`, lack `lacks` and focus
      // `focused`. It retries for `timeoutMs` (4 s by default), then throws, so the state is not reached.
      if (step.check) {
        const { cmd, fields, window: checkWindow, timeoutMs = 4000, ...treeWants } = step.check
        const where = checkWindow ?? windowName
        const deadline = Date.now() + timeoutMs
        let problem
        do {
          problem = null
          if (cmd) {
            const answer = await command(cmd[0], cmd[1] ?? {}).catch((error) => ({
              error: error.message
            }))
            problem = answer?.error ? `${cmd[0]}: ${answer.error}` : fieldsProblem(answer, fields)
          }
          if (!problem && Object.keys(treeWants).length > 0) {
            const tree = await command('ui-tree', {
              depth: Number(values.depth),
              ...(where ? { window: where } : inWindow())
            }).catch((error) => ({ error: error.message }))
            problem = tree?.error ? `no tree: ${tree.error}` : treeProblem(tree, treeWants)
          }
          if (problem && Date.now() < deadline) await sleep(300)
        } while (problem && Date.now() < deadline)
        if (problem) throw new Error(`check failed: ${problem}`)
        await sleep(step.wait ?? 200)
        continue
      }
      if (step.group) {
        let failure
        for (let attempt = 0; attempt < 3; attempt++) {
          try {
            await runSteps(step.group, { window: windowName })
            failure = null
            break
          } catch (error) {
            failure = error
            await pressKey('Escape')
            await sleep(600)
          }
        }
        if (failure) throw failure
        continue
      }
      if (step.click) {
        try {
          const timeoutMs = step.opt ? 1500 : 4000
          await withScrollIntoView(
            () =>
              windowName
                ? command('ui-click', {
                    ...gpuiSelector(step.click),
                    timeoutMs,
                    window: windowName
                  })
                : ui.click(step.click, { timeoutMs }),
            { scroll: scrollViewport(windowName), sleep }
          )
          restores.landed(step)
        } catch (error) {
          if (!step.opt) throw error
        }
      } else if (step.drag) {
        // `drag: { from, to, steps? }`: a press on the centre of the `from` node, moved to the centre of `to` and let go
        // there (a row dragged onto another's place).
        const where = windowName ? { window: windowName } : {}
        const centre = async (selector) => {
          const { element } = await command('ui-find', { ...gpuiSelector(selector), ...where })
          const { x, y, width, height } = element.bounds
          return [Math.round(x + width / 2), Math.round(y + height / 2)]
        }
        const [fromX, fromY] = await centre(step.drag.from)
        const [toX, toY] = await centre(step.drag.to)
        await command('ui-drag', { fromX, fromY, toX, toY, steps: step.drag.steps ?? 12, ...where })
      } else if (step.hover) {
        // `hover: selector`: the pointer left over the node's centre, where it stays for the state's shots and tree (a
        // tooltip).
        await command('ui-hover', {
          ...gpuiSelector(step.hover),
          ...(windowName ? { window: windowName } : {})
        })
      } else if (step.shot)
        await shoot(
          recordPath(currentId, `${currentId}-${step.shot}.png`),
          `${currentId}-${step.shot}`
        )
      else if (step.at)
        await ui.clickAt(step.at[0], step.at[1], {
          timeoutMs: 4000,
          ...(windowName ? { window: windowName } : {})
        })
      else if (step.key) {
        // `release: true` lets the key go (a key up): a press alone never does, and a While held pad stops on it.
        if (windowName || step.release)
          await command('ui-key', {
            key: step.key,
            modifiers: platformModifiers(step.mods ?? []),
            ...(step.release ? { release: true } : {}),
            ...(windowName ? { window: windowName } : {})
          })
        else await ui.press(step.key, step.mods ? { modifiers: platformModifiers(step.mods) } : {})
      } else if (step.type) {
        await withScrollIntoView(
          () =>
            windowName
              ? command('ui-type', {
                  ...gpuiSelector(step.type.selector),
                  text: step.type.text,
                  window: windowName
                })
              : ui.type(step.type.selector, step.type.text),
          { scroll: scrollViewport(windowName), sleep }
        )
      } else if (step.run) {
        // `run: async ({ command, sleep, mitm, profileDir, appPid }) => …`: a step whose command needs an answer read at run time (a
        // fixture tone into the session that is recording, by its id). `appPid` is the launched app's own process, so a step that
        // reaches outside the app (a native dialog) touches only this run's windows. It throws to fail the state, unless `optional`.
        try {
          await step.run({
            command,
            sleep,
            mitm,
            profileDir: join(stateDir, 'profile'),
            appPid: app.process?.pid
          })
        } catch (error) {
          if (!step.optional) throw error
        }
      } else if (step.cmd) await runCommandStep(step, command)
      else if (step.mitm || step.mitmClear || step.event) {
        if (!mitm) throw new Error('A backend override or event step needs --mitm.')
        if (step.mitmClear) await mitm.clear()
        if (step.mitm) await mitm.set(step.mitm)
        if (step.event) await mitm.push(step.event, step.payload ?? null)
      } else if (step.scroll)
        await command('ui-scroll', {
          ...step.scroll,
          ...(windowName ? { window: windowName } : {})
        })
      await sleep(step.wait ?? 700)
    }
  }

  const walkKeys = async (scenarioId, tree, result) => {
    const maxTabs = Number(values['max-tabs'])
    const focusable = collectNodes(tree).filter((node) => node.focus && node.role !== 'window')
    const initial = focusedStop(tree)
    const walk = initial && initial !== '(none)' ? [initial] : []
    // The walk has cycled when the same node (by its place in the tree, `focusedKey`) has the focus again; two stops
    // may share a name.
    const firstKey = walk.length > 0 ? focusedKey(tree) : null
    let firstAfterTab = null
    for (let i = 0; i < maxTabs; i++) {
      await pressKey('Tab')
      await sleep(200)
      const now = await command('ui-tree', { depth: 40, ...inWindow() }).catch(() => null)
      const here = focusedStop(now)
      const key = focusedKey(now)
      if (firstKey && key === firstKey) break
      if (firstAfterTab && key === firstAfterTab) break
      if (i === 0 && here !== '(none)') firstAfterTab = key
      walk.push(here)
    }
    result.tabWalk = walk
    if (values.keywalk) {
      // Shift-Tab from the last stop must retrace the walk.
      const back = []
      const steps = Math.min(walk.length - 1, 12)
      for (let i = 0; i < steps; i++) {
        await pressKey('Tab', ['Shift'])
        await sleep(200)
        back.push(
          focusedStop(await command('ui-tree', { depth: 40, ...inWindow() }).catch(() => null))
        )
      }
      result.shiftTabWalk = back
      result.shiftTabIsReverse =
        JSON.stringify(back) === JSON.stringify(shiftTabExpectation(walk, steps, maxTabs))
    }
    const names = focusable.map(stopName)
    result.focusableByTree = names.length
    result.notReachedByTab = names.filter((name) => !walk.includes(name))
    result.walkedNotFocusable = walk.filter((stop) => !names.includes(stop) && stop !== '(none)')
    log(`${scenarioId}: walked ${walk.length} stop(s)`)
  }

  // A menu is walked with arrows (the WAI-ARIA menu pattern): ArrowDown `count` times from the open menu, recording the
  // focused item after each press. Injected keys only.
  const walkMenu = async (scenarioId, count, result) => {
    const walk = []
    for (let i = 0; i < count; i++) {
      await pressKey('ArrowDown')
      await sleep(250)
      walk.push(
        focusedStop(await command('ui-tree', { depth: 40, ...inWindow() }).catch(() => null))
      )
    }
    result.menuWalk = walk
    log(
      `${scenarioId}: arrow walk ${walk.length} step(s), ${walk.filter((stop) => stop !== '(none)').length} highlighted`
    )
  }

  // The person's clipboard text, kept across a scenario that copies (macOS pbpaste/pbcopy, Windows Get-/Set-Clipboard).
  const readClipboard = () => {
    try {
      if (process.platform === 'darwin') return execFileSync('pbpaste')
      if (process.platform === 'win32') {
        return execFileSync('pwsh', ['-NoProfile', '-Command', 'Get-Clipboard -Raw'], {
          encoding: 'utf8'
        })
      }
    } catch {
      /* Nothing kept. */
    }
    return null
  }
  const writeClipboard = (data) => {
    try {
      if (process.platform === 'darwin') execFileSync('pbcopy', [], { input: data })
      if (process.platform === 'win32') {
        execFileSync(
          'pwsh',
          ['-NoProfile', '-Command', 'Set-Clipboard -Value ([Console]::In.ReadToEnd())'],
          {
            input: data
          }
        )
      }
    } catch {
      /* Best-effort restore. */
    }
  }

  // A scenario's `picture: { samples = 2, gapMs = 1200 }` (gap B5, P1353): the open player's slot read `samples` times,
  // `gapMs` apart, through `session-player-sample`, once a run (the first look). The reads go on the state's result as
  // `picture`, which a row with `picture: true` judges (`playerPictureProblem`: lit, and moving between reads).
  const readPicture = async (scenarioId, { samples = 2, gapMs = 1200 } = {}) => {
    const reads = []
    for (let i = 0; i < samples; i++) {
      if (i > 0) await sleep(gapMs)
      reads.push(
        await command('session-player-sample', {}, 30_000).catch((error) => ({
          error: error.message
        }))
      )
    }
    const picture = { samples: reads }
    const problem = playerPictureProblem(picture)
    log(`${scenarioId}: player picture ${problem ? `FAIL ${problem}` : 'lit and moving'}`)
    return picture
  }

  const only = values.only ? values.only.split(',') : null
  for (const scenario of scenarioSet.filter((entry) => !only || only.includes(entry.id))) {
    currentId = scenario.id
    const result = { id: scenario.id, rows: scenario.rows ?? [], missing: [], found: [] }
    const outcome = await withPreservedClipboard({
      enabled: Boolean(scenario.preserveClipboard),
      read: readClipboard,
      write: writeClipboard,
      body: () =>
        runWithCleanup(
          async () => {
            for (const look of looks) {
              currentLook = look
              await command('ui-appearance', lookParams(look))
              await command('open-tab', scenario.open ?? { tab: 'studio' })
              await sleep(1500)
              await closeDock()
              await command('ui-scroll', { dy: -100000 }).catch(() => {})
              await sleep(300)
              await runSteps(scenario.steps)
              currentWindow = scenario.window ?? null
              if (currentWindow) {
                await sleep(1200)
                await runSteps(scenario.windowSteps, { window: currentWindow })
              }
              // `settleMs` (900 by default): how long the state settles before its shot and tree. A state whose words
              // last a moment (a 1.5 s "Copied") sets it low, so the tree is read while they show.
              await sleep(scenario.settleMs ?? 900)
              if (scenario.picture && look === looks[0]) {
                result.picture = await readPicture(scenario.id, scenario.picture)
              }
              await shoot(
                recordPath(scenario.id, `${scenario.id}-${look}.png`),
                `${scenario.id}-${look}`
              )
              if (look === 'dark') {
                const tree = await readTree()
                writeFileSync(
                  recordPath(scenario.id, `${scenario.id}-tree.txt`),
                  flatTree(tree).join('\n')
                )
                writeFileSync(
                  recordPath(scenario.id, `${scenario.id}-tree.json`),
                  JSON.stringify(tree, null, 1)
                )
                const have = labelsIn(tree)
                for (const expected of scenario.expect ?? []) {
                  const hit = [...have].some((label) =>
                    expected instanceof RegExp ? expected.test(label) : label === expected
                  )
                  ;(hit ? result.found : result.missing).push(String(expected))
                }
                // `absent`: words the state must NOT show (a row gone after its action, a clock
                // gone at Ready); one that shows is recorded as missing its absence.
                for (const unwanted of scenario.absent ?? []) {
                  const hit = [...have].some((label) =>
                    unwanted instanceof RegExp ? unwanted.test(label) : label === unwanted
                  )
                  if (hit) result.missing.push(`absent: ${String(unwanted)}`)
                  else result.found.push(`absent: ${String(unwanted)}`)
                }
                if (scenario.menuWalk && (values.tabwalk || values.keywalk)) {
                  await walkMenu(scenario.id, scenario.menuWalk, result)
                } else if (values.tabwalk || values.keywalk) {
                  if (values.tabwalk && !(await waitForQuietMac(scenario.id))) {
                    result.tabWalkSkipped =
                      'a person was at the Mac (HIDIdleTime under 120 s) for 30 min'
                    log(`${scenario.id}: Tab walk skipped, a person is at the Mac`)
                  } else {
                    if (values.tabwalk)
                      result.hidIdleSecondsBeforeWalk = Math.round(idleSeconds() ?? -1)
                    await walkKeys(scenario.id, tree, result)
                  }
                }
              }
              currentWindow = null
              await runSteps(scenario.close ?? [{ key: 'Escape' }])
              restores.closed()
              await ui.press('Escape').catch(() => {})
              await sleep(400)
            }
            if (shotFailures.length > 0) result.shotsUnavailable = shotFailures.splice(0)
            result.ok = result.missing.length === 0
          },
          async () => {
            // Always runs, even when a step threw: put back anything the scenario switched off
            // (for example the Notes window's capture protection).
            currentWindow = null
            // A look that threw after a step with a `restore` landed skipped its `close`: from the
            // scenario's tab, as a look starts, undo what is still armed (P607's banner order).
            const restore = restores.take()
            if (restore.length > 0) {
              await ui.press('Escape').catch(() => {})
              await command('open-tab', scenario.open ?? { tab: 'studio' })
              await sleep(1500)
              await closeDock()
              await command('ui-scroll', { dy: -100000 }).catch(() => {})
              await sleep(300)
              await runSteps(restore)
            }
            if (scenario.finally?.length) await runSteps(scenario.finally)
          }
        )
    })
    if (outcome.error) {
      result.error = outcome.error.message
      await ui.press('Escape').catch(() => {})
    }
    if (outcome.cleanupError) {
      result.cleanupError = outcome.cleanupError.message
      result.ok = false
    }
    writeFileSync(
      recordPath(scenario.id, `${scenario.id}-result.json`),
      JSON.stringify(result, null, 1)
    )
    log(
      `${scenario.id}: ${result.cleanupError ? `CLEANUP FAILED ${result.cleanupError.slice(0, 120)} ` : ''}${result.error ? `ERROR ${result.error.slice(0, 120)}` : result.ok ? 'ok' : `MISSING ${result.missing.join('; ')}`}`
    )
  }

  for (const id of values.screens ? values.screens.split(',') : []) {
    const screen = SCREENS.find((entry) => entry.id === id)
    if (!screen) {
      log(`unknown screen ${id}`)
      continue
    }
    for (const look of looks) {
      try {
        await command('ui-appearance', lookParams(look))
        await command('open-tab', screen.open)
        await sleep(screen.open.dialog ? 2300 : 1500)
        await closeDock()
        for (const step of screen.clicks ?? []) {
          let clicked = false
          for (const name of step.names) {
            try {
              await withScrollIntoView(
                () =>
                  ui.click(step.role ? { name, role: step.role } : { name }, { timeoutMs: 2500 }),
                { scroll: scrollViewport(null), sleep }
              )
              clicked = true
              break
            } catch {
              /* Try the next name. */
            }
          }
          if (!clicked) log(`${id}: click ${step.names} failed`)
        }
        await sleep(1200)
        await shoot(recordPath(id, `${id}-${look}.png`), `${id}-${look}`)
        if (look === 'dark') {
          const tree = await command('ui-tree', { depth: Number(values.depth) })
          writeFileSync(recordPath(id, `${id}-tree.json`), JSON.stringify(tree, null, 1))
          writeFileSync(recordPath(id, `${id}-tree.txt`), flatTree(tree).join('\n'))
        }
        if (screen.close)
          await ui.press(typeof screen.close === 'string' ? screen.close : 'Escape').catch(() => {})
        log(`${id}/${look} ok`)
      } catch (error) {
        log(`${id}/${look} FAILED ${error.message}`)
      }
    }
  }
} finally {
  await cleanup()
}
writeSummary(runDir, buildDir)
