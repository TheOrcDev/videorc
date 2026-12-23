#!/usr/bin/env node
// Plan 261: the GPUI app's user-felt performance, measured, repeatable.
//
//   pnpm perf:gpui -- --binary <target>/release/Videorc [--runs 3] [--out DIR]
//                     [--idle-s 60] [--rec-s 60] [--phases launch,idle,record,live,ui,library]
//                     (`--phases static` is asked for by name, never part of the default)
//                     [--devguard <bin>] [--seed <sqlite>] [--budgets scripts/perf-gpui-budgets.json]
//                     [--wait-min N]  (wait for another lane's Videorc to quit first)
//                     [--camera fixture]  (dev backend beside the app: the fixture camera moves)
//                     [--page-memory]  (Linux: the app's memory after each page's first visit)
//                     [--ring-light on|visible]  (plan 263: the ring light on for every window;
//                      `on` is the smoke's invisible presentation, `visible` draws it and is
//                      attended only: it needs --attended)
//
// What it measures (each run is a cold launch on a fresh isolated profile;
// medians and p95 over the runs or the repeats inside them):
//
// - launch: spawn → backend ready, → smoke server up (main window open),
//   → first preview frame presented, → interactive (the Record button in a
//   drawn frame; `ui` phase only, as it turns accessibility on).
// - idle: CPU of the app, the backend and their children over a window with
//   the Studio shown and the preview presenting (devices Off), whole-window
//   redraws a second (`main-window-state.shellRenders`), memory
//   (macOS footprint, Windows working set and private bytes, Linux PSS plus
//   wakeups a second and CPU by thread), and the backend's pushed events a second
//   and bytes a second on a listener of its own. On Windows the app picks the
//   first display itself, so this window shows a live screen capture: read
//   `sources`, recorded with every window, before calling a scene empty.
// - static: the same with the capture and the camera hidden in the layout, so
//   the scene draws nothing that moves (plan 272). A window that still drew one,
//   or could not say, is an error and gives no number. Linux still draws an
//   unchanged picture each tick: its number is a still scene's cost, no saving.
// - idle-pattern: the same with the test pattern moving in the preview.
// - record: CPU while recording the test pattern (Space, as a person does);
//   stop → final file ready; the backend's own stop phases.
//   On Windows the report also includes the actual compositor/encoder route
//   and a decoded file verdict. A pattern does not measure display capture.
// - live: CPU while streaming the test pattern to a local RTMP listener
//   (ffmpeg on 127.0.0.1, nothing leaves the machine).
// - ui: click → new page rendered for every sidebar page, the whole-window
//   frame build per page, keystroke → rendered, scene switch → presented.
// - prompter (only with --phases prompter): Notes playing a test script while
//   the test pattern records (plan 281): CPU with Notes in front, the text at
//   32 px, after a settle: paused, playing, playing, paused, so a CPU that
//   still drifts is in both halves. Playing that draws nothing fails the run.
// - library: a fresh launch with N recordings in the Library; click → rendered.
//
// Safety: a smoke launch (isolated profile under --out, fixture devices only,
// first camera and microphone withheld); refuses to start while another
// Videorc runs; an optional OS-level device guard (`--devguard`, any binary
// taking process groups) stops the run if a camera or microphone turns on.
// Load average is recorded with every window; numbers taken above
// --max-load are marked `loaded`.

import { execFileSync, spawn, spawnSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  statSync,
  writeFileSync
} from 'node:fs'
import { cpus, loadavg, release } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { SMOKE_FIXTURE_CAMERA_DIR, launchDevApp, signalProcessGroup } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { evaluateRecordingWallDuration } from './lib/recording-duration-gate.mjs'
import { playCost, playWindowFailures } from './lib/notes-prompter.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'
import {
  checkWindowsApp,
  labelPreviewBackstop,
  sceneSwitchHeldReason,
  takeOverrunFailures,
  windowsHostInfo,
  windowsMeasurement,
  windowsPreviewProgress,
  windowsRecordingSample,
  windowsSnapshot
} from './lib/perf-gpui-windows.mjs'
import {
  checkBudgets,
  summarizeAll,
  cpuBetween,
  drawnSources,
  parsePsRows,
  parseTimelineMarks,
  parseTopMem,
  processTree,
  round,
  summarize,
  isCargoProfileBinary,
  cargoBinaryLayout,
  binaryPredatesCheckoutHead,
  pythonCommand,
  stopSpawnedChild
} from './lib/perf-gpui-bench.mjs'
import { appMemoryMb, linuxMeasurement, linuxSnapshot } from './lib/perf-gpui-linux.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const windows = process.platform === 'win32'
const linux = process.platform === 'linux'
const bundledTool = (tool) => {
  const path = resolve('vendor/ffmpeg/windows-x64/bin', tool + '.exe')
  return windows && existsSync(path) ? path : tool
}
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? bundledTool('ffmpeg')
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? bundledTool('ffprobe')
const ALL_PHASES = ['launch', 'idle', 'record', 'live', 'ui', 'library']
/** Run only when named in --phases. */
const NAMED_PHASES = ['prompter', 'static']
/** How long the app's CPU keeps moving after a launch and Record. */
const PROMPTER_SETTLE_S = 30

function parseArgs(argv) {
  const args = {
    binary: process.env.VIDEORC_GPUI_APP_BINARY,
    runs: 3,
    out: null,
    idleS: 60,
    tourIdleS: 30,
    recS: 60,
    settleS: 15,
    phases: ALL_PHASES,
    devguard: null,
    seed: null,
    budgets: null,
    maxLoad: 10,
    libraryRows: 500,
    pageRepeats: 5,
    waitMin: 0,
    camera: 'none',
    ringLight: 'off',
    pageMemory: false,
    attended: false
  }
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i]
    const value = argv[i + 1]
    const take = () => {
      i += 1
      return value
    }
    if (key === '--') continue
    else if (key === '--binary') args.binary = take()
    else if (key === '--runs') args.runs = Number(take())
    else if (key === '--out') args.out = take()
    else if (key === '--idle-s') args.idleS = Number(take())
    else if (key === '--tour-idle-s') args.tourIdleS = Number(take())
    else if (key === '--rec-s') args.recS = Number(take())
    else if (key === '--settle-s') args.settleS = Number(take())
    else if (key === '--phases') args.phases = take().split(',')
    else if (key === '--devguard') args.devguard = take()
    else if (key === '--seed') args.seed = take()
    else if (key === '--budgets') args.budgets = take()
    else if (key === '--max-load') args.maxLoad = Number(take())
    else if (key === '--library-rows') args.libraryRows = Number(take())
    else if (key === '--page-repeats') args.pageRepeats = Number(take())
    else if (key === '--wait-min') args.waitMin = Number(take())
    else if (key === '--camera') args.camera = take()
    else if (key === '--ring-light') args.ringLight = take()
    else if (key === '--attended') args.attended = true
    else if (key === '--page-memory') args.pageMemory = true
    else throw new Error(`perf:gpui: unknown argument ${key}`)
  }
  if (!args.binary) throw new Error('perf:gpui: --binary <release Videorc> is required')
  if (windows && args.devguard) throw new Error('perf:gpui: --devguard needs POSIX process groups')
  if (windows && argv.includes('--max-load'))
    throw new Error('perf:gpui: --max-load needs a Unix load average')
  if (
    windows &&
    args.budgets &&
    resolve(args.budgets) === resolve('scripts/perf-gpui-budgets.json')
  )
    throw new Error('perf:gpui: the macOS budgets do not apply to Windows')
  if (linux && args.budgets && resolve(args.budgets) === resolve('scripts/perf-gpui-budgets.json'))
    throw new Error('perf:gpui: the macOS budgets do not apply to Linux')
  if (!['none', 'fixture'].includes(args.camera))
    throw new Error('perf:gpui: --camera is none or fixture')
  if (!['off', 'on', 'visible'].includes(args.ringLight))
    throw new Error('perf:gpui: --ring-light is off, on or visible')
  // Plan 263 STOP: a visible ring light lights the owner's screen, so only
  // an attended run with the owner's go draws it.
  if (args.ringLight === 'visible' && !args.attended)
    throw new Error(
      'perf:gpui: --ring-light visible draws on the screen; pass --attended (owner go only)'
    )
  args.binary = resolve(args.binary)
  if (!existsSync(args.binary)) throw new Error(`perf:gpui: ${args.binary} does not exist`)
  // A release binary outside cargo's `target/<profile>/` runs as a packaged
  // app (`apps/videorc/src/smoke/shell.rs` `packaged()`): its smoke server
  // stays off without the harness's capability, so none of the smoke run's
  // device protections apply and a fresh profile takes the real camera and
  // microphone (2026-12-14, plan 261 S3). Refuse it before anything launches.
  if (!isCargoProfileBinary(args.binary))
    throw new Error(
      `perf:gpui: ${args.binary} is not under a cargo target/<debug|release>/ folder; ` +
        'the app would run as packaged with its smoke server off. Point --binary at target/release/Videorc ' +
        '(a copy keeps that layout: <dir>/target/release/Videorc beside videorc-backend).'
    )
  for (const phase of args.phases) {
    if (![...ALL_PHASES, ...NAMED_PHASES].includes(phase))
      throw new Error(`perf:gpui: unknown phase ${phase}`)
  }
  args.out = resolve(
    args.out ??
      join(
        windows ? 'target' : 'output',
        `perf-gpui-${new Date().toISOString().slice(0, 19).replaceAll(':', '-')}`
      )
  )
  return args
}

const load1 = () => (windows ? null : round(loadavg()[0], 2))

/** What a Ctrl-C must stop: this run's own app, device guard and RTMP listener. */
const cleanups = new Set()
/** Device-guard trips across every launch of the run; any trip fails the run. */
const guardBreaches = []
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.on(signal, async () => {
    for (const cleanup of [...cleanups]) await Promise.resolve(cleanup()).catch(() => undefined)
    process.exit(130)
  })
}

function log(line) {
  console.log(`perf:gpui: ${line}`)
}

/** Refuses to run beside another Videorc (the owner's app, another lane's). */
function assertNoOtherVideorc() {
  if (windows) return checkWindowsApp()
  const found = spawnSync('pgrep', ['-x', 'Videorc'], { encoding: 'utf8' })
  const pids = found.stdout.trim()
  if (pids) {
    throw new Error(
      `perf:gpui: another Videorc is running (pid ${pids.split('\n').join(', ')}); ` +
        'measure on a quiet Mac with no other Videorc.'
    )
  }
}

function psSnapshot() {
  return parsePsRows(
    execFileSync('ps', ['-A', '-o', 'pid=,ppid=,time=,rss=,comm='], {
      encoding: 'utf8',
      maxBuffer: 16 * 1024 * 1024
    })
  )
}

/** phys_footprint (Activity Monitor's Memory) of each pid, in MB. */
function footprintMb(pids) {
  const args = ['-l', '1', '-stats', 'pid,mem']
  for (const pid of pids) args.push('-pid', String(pid))
  const text = execFileSync('top', args, { encoding: 'utf8' })
  const out = {}
  for (const line of text.split('\n')) {
    const match = line.trim().match(/^(\d+)\*?\s+(\S+)$/)
    if (match && pids.includes(Number(match[1]))) out[match[1]] = parseTopMem(match[2])
  }
  return out
}

function percent(n) {
  return n === null || n === undefined ? 'n/a' : `${n}`
}

/** One launch of the app: its connections, its pids, and its clients. */
/** Waits (up to `minutes`) for no other Videorc, e.g. another lane's soak holding the app lock. */
async function waitNoOtherVideorc(minutes) {
  const until = Date.now() + minutes * 60000
  let said = false
  for (;;) {
    try {
      await assertNoOtherVideorc()
      return
    } catch (error) {
      if (Date.now() > until) throw error
      if (!said) log(`${error.message.replace(/^perf:gpui: /, '')} Waiting up to ${minutes} min.`)
      said = true
      await sleep(15000)
    }
  }
}

async function launch({ args, runDir, label, env = {} }) {
  await waitNoOtherVideorc(args.waitMin)
  const stateDir = join(runDir, label)
  mkdirSync(stateDir, { recursive: true })
  const appDataDir = join(stateDir, 'app-data')
  mkdirSync(appDataDir, { recursive: true })
  // The GPUI backend keeps its database in the profile (VIDEORC_USER_DATA_DIR).
  if (args.seed) {
    mkdirSync(join(stateDir, 'profile'), { recursive: true })
    copyFileSync(args.seed, join(stateDir, 'profile', 'videorc.sqlite3'))
  }
  const lines = []
  const loadAtLaunch = load1()
  // Ctrl-C between spawn and readiness: the app is not in `cleanups` yet, so
  // stop its own tree here, but only while the child is still running (an
  // exited child's PID may be reused). Removed once the launch settles (`stop`
  // takes over).
  let spawnedChild = null
  const stopBeforeReady = () => {
    stopSpawnedChild(spawnedChild, signalProcessGroup)
  }
  let app
  try {
    app = await launchDevApp({
      onSpawn: (_pid, child) => {
        spawnedChild = child
        cleanups.add(stopBeforeReady)
      },
      env: {
        VIDEORC_APP: 'gpui',
        VIDEORC_GPUI_APP_BINARY: args.binary,
        VIDEORC_SMOKE_COMMAND_SERVER: '1',
        VIDEORC_SMOKE_STATE_DIR: stateDir,
        VIDEORC_APP_DATA_DIR: appDataDir,
        VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
        // No real camera or microphone ever. `--camera fixture` lists the
        // committed fixture camera (a dev backend only: a release backend
        // refuses it, and refuses test-pattern frames to the Preview).
        VIDEORC_FIXTURE_CAMERA: args.camera === 'fixture' ? SMOKE_FIXTURE_CAMERA_DIR : '',
        // The smoke run's ring light is invisible unless this asks (plan 263).
        ...(args.ringLight === 'visible' ? { VIDEORC_RING_LIGHT_VISIBLE: '1' } : {}),
        ...env
      },
      timeoutMs: 120000,
      requiredMarkers: ['backend-ready', 'preview-motion-ready'],
      onLine: (line) => {
        // The launcher consumes these handshakes. Never persist their tokens.
        if (
          !line.includes('[smoke] backend-ready') &&
          !line.includes('[smoke] preview-motion-ready')
        )
          lines.push(`${(performance.now() / 1000).toFixed(3)} ${line}`)
      }
    })
  } finally {
    cleanups.delete(stopBeforeReady)
  }
  const smoke = app.connections['preview-motion-ready']
  const backend = app.connections['backend-ready']
  // The app is up: from here a Ctrl-C or a failed connect stops it.
  let ws = null
  let guard = null
  const stop = async () => {
    cleanups.delete(stop)
    try {
      ws?.close()
    } catch {}
    await app.stop()
    if (guard && guard.exitCode === null) guard.kill('SIGTERM')
    writeFileSync(join(stateDir, 'app-output.log'), lines.join('\n'))
  }
  cleanups.add(stop)
  try {
    ws = await connectBackend(backend, 15000)
  } catch (error) {
    await stop()
    throw error
  }
  const rpc = (method, params = {}, timeoutMs = 15000) => request(ws, timeoutMs, method, params)
  const command = (name, params = {}, timeoutMs = 15000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  const appPid = app.process.pid
  const backendPid = Number(backend.pid)
  // A covered GPUI window stops drawing: keep ours in front for every window.
  await requestSmokeCommand(smoke, 'main-window-focus', {}).catch(() => undefined)
  if (args.devguard) {
    const groups = new Set([appPid])
    try {
      const pgid = Number(
        execFileSync('ps', ['-o', 'pgid=', '-p', String(backendPid)], { encoding: 'utf8' }).trim()
      )
      if (pgid > 0) groups.add(pgid)
    } catch {}
    guard = spawn(args.devguard, [...groups].map(String), { stdio: ['ignore', 'pipe', 'pipe'] })
    guard.stdout.setEncoding('utf8')
    guard.stdout.on('data', (text) => {
      lines.push(`[devguard] ${text.trim()}`)
      if (/BREACH/.test(text)) {
        // A camera or microphone turned on: the run fails, whatever it measured.
        guardBreaches.push({ label, text: text.trim() })
        log(`DEVICE GUARD TRIPPED: ${text.trim()}`)
      }
    })
  }
  return {
    app,
    smoke,
    backend,
    ws,
    rpc,
    command,
    appPid,
    backendPid,
    stop,
    stateDir,
    appDataDir,
    lines,
    loadAtLaunch,
    guardTripped: () => lines.some((line) => /DEVICE-BREACH|BREACH/.test(line))
  }
}

/** ms from the spawn to the first app output line matching `pattern`. */
function lineMs(session, pattern) {
  for (const line of session.lines) {
    const space = line.indexOf(' ')
    if (pattern.test(line.slice(space + 1))) {
      return round(Number(line.slice(0, space)) * 1000 - session.app.spawnedAt, 0)
    }
  }
  return null
}

function launchTimings(session) {
  return {
    backendReadyMs: lineMs(session, /backend: Backend ready/),
    backendConnectedMs: lineMs(session, /\] backend\.ready \(generation/),
    smokeServerMs: round(session.app.markerAt['preview-motion-ready'] - session.app.spawnedAt, 0),
    load1: session.loadAtLaunch
  }
}

/** Waits until the preview has presented a frame; answers the time it did. */
async function waitFirstPresent(session, budgetMs = 20000) {
  const until = performance.now() + budgetMs
  while (performance.now() < until) {
    const surface = await session.command('native-preview-surface-status').catch(() => null)
    if (Number(surface?.presentedFrameId ?? 0) > 0) return { at: performance.now(), surface }
    await sleep(10)
  }
  return { at: null, surface: null }
}

/** Counts the backend's pushed events on a listener of its own. */
function eventCounter(ws) {
  const counts = {}
  const bytes = {}
  let on = false
  const listener = (event) => {
    if (!on) return
    const text = String(event.data)
    let name = null
    try {
      name = JSON.parse(text).event ?? null
    } catch {}
    if (!name) return
    counts[name] = (counts[name] ?? 0) + 1
    bytes[name] = (bytes[name] ?? 0) + text.length
  }
  ws.addEventListener('message', listener)
  return {
    start() {
      for (const key of Object.keys(counts)) delete counts[key]
      for (const key of Object.keys(bytes)) delete bytes[key]
      on = true
    },
    stop(seconds) {
      on = false
      const rows = Object.entries(counts)
        .map(([name, n]) => ({
          name,
          perSecond: round(n / seconds, 2),
          bytesEach: Math.round(bytes[name] / n)
        }))
        .sort((a, b) => b.perSecond - a.perSecond)
      const total = Object.values(counts).reduce((a, b) => a + b, 0)
      const totalBytes = Object.values(bytes).reduce((a, b) => a + b, 0)
      return {
        perSecond: round(total / seconds, 2),
        kbPerSecond: round(totalBytes / 1024 / seconds, 2),
        events: rows
      }
    }
  }
}

/** What the scene draws, so a report never has to guess. */
async function compositorSources(session) {
  return drawnSources(await session.rpc('compositor.status').catch(() => null))
}

/** One measured window: CPU by role, redraws a second, events, memory, load. */
async function measureWindow(
  session,
  seconds,
  { events, preview = false, front = 'main-window-focus', reading } = {}
) {
  await session.command(front).catch(() => undefined)
  await sleep(500)
  const previewStart = windows && preview ? await previewSample(session) : null
  const loadBefore = load1()
  const statesBefore = await session.command('main-window-state').catch(() => null)
  const renderStart = performance.now()
  const snapshot = () => {
    if (windows) return windowsSnapshot()
    if (linux) return linuxSnapshot([session.appPid, session.backendPid])
    return psSnapshot()
  }
  // The phase's own reading spans the same time as the CPU's.
  const readBefore = await reading?.()
  const readAt = performance.now()
  const before = await snapshot()
  events?.start()
  const t0 = performance.now()
  await sleep(seconds * 1000)
  const after = await snapshot()
  const wall = (performance.now() - t0) / 1000
  const readAfter = await reading?.()
  const readSeconds = (performance.now() - readAt) / 1000
  const statesAfter = await session.command('main-window-state').catch(() => null)
  const renderSeconds = (performance.now() - renderStart) / 1000
  const eventStats = events?.stop(wall) ?? null
  const sources = await compositorSources(session)
  const progress = previewStart
    ? labelPreviewBackstop(
        windowsPreviewProgress(previewStart, await previewSample(session)),
        readBackendLog(session)
      )
    : null
  const measurement = windows
    ? windowsMeasurement(before, after, session)
    : linux
      ? linuxMeasurement(before, after, wall, session)
      : macMeasurement(before, after, wall, session)
  const renders =
    typeof statesBefore?.shellRenders === 'number' && typeof statesAfter?.shellRenders === 'number'
      ? round((statesAfter.shellRenders - statesBefore.shellRenders) / renderSeconds, 2)
      : null
  return {
    ...measurement,
    ...(progress ? { preview: progress } : {}),
    sources,
    seconds: round(measurement.seconds, 1),
    redrawsPerSecond: renders,
    ...(reading ? { reading: { before: readBefore, after: readAfter, seconds: readSeconds } } : {}),
    windowVisible: statesAfter?.visible ?? null,
    events: eventStats,
    load1: { before: loadBefore, after: load1() }
  }
}

function macMeasurement(before, after, seconds, { appPid, backendPid }) {
  const tree = processTree(after, [appPid, backendPid])
  const memory = footprintMb([appPid, backendPid])
  return {
    seconds,
    cpu: cpuBetween(before, after, seconds, { appPid, backendPid, tree }),
    memoryMb: { app: memory[appPid] ?? null, backend: memory[backendPid] ?? null }
  }
}

function readBackendLog(session) {
  const path = findBackendLog(session.stateDir)
  try {
    return path ? readFileSync(path, 'utf8') : ''
  } catch {
    return ''
  }
}

function findBackendLog(root) {
  const stack = [root]
  while (stack.length) {
    const dir = stack.pop()
    let entries = []
    try {
      entries = readdirSync(dir, { withFileTypes: true })
    } catch {
      continue
    }
    for (const entry of entries) {
      const path = join(dir, entry.name)
      if (entry.isDirectory()) stack.push(path)
      else if (entry.name === 'backend.log') return path
    }
  }
  return null
}

async function waitRecording(session, holds, budgetMs) {
  const until = performance.now() + budgetMs
  let seen = await session.rpc('recording.status')
  while (!holds(seen) && performance.now() < until) {
    await sleep(10)
    seen = await session.rpc('recording.status')
  }
  return holds(seen) ? seen : null
}

async function setClips(session, armed) {
  if (!windows) {
    await session.command('studio-replay-buffer', { armed }).catch(() => undefined)
    return
  }
  const reply = await session.command('studio-replay-buffer', { armed })
  if (reply?.armed !== armed) throw new Error('Clips switch was not acknowledged')
  const until = performance.now() + 30000
  do {
    const ring = await session.rpc('replay.status')
    if (armed ? ring?.state === 'on' && ring.replayOnly : ring?.state === 'off') return
    await sleep(100)
  } while (performance.now() < until)
  throw new Error(`Clips did not switch ${armed ? 'on' : 'off'}`)
}

async function previewSample(session) {
  const [surface, ring] = await Promise.all([
    session.command('native-preview-surface-status'),
    session.rpc('preview.cpu.status').catch(() => null)
  ])
  return {
    atMs: performance.now(),
    state: surface?.state,
    message: surface?.message ?? null,
    presented: surface?.presented,
    presentedFrameId: surface?.presentedFrameId,
    visible: surface?.bounds?.visible,
    ring
  }
}

const previewSuffix = (window) => (window.preview ? `, preview ${previewText(window.preview)}` : '')

function previewText(preview) {
  if (!preview) return 'n/a'
  const rate = preview.commitsPerSecond === null ? '' : ` ${preview.commitsPerSecond} commits/s`
  const reason = preview.reason ? ` (${preview.reason})` : ''
  const ring = preview.ring ? ` ring ${JSON.stringify(preview.ring)}` : ''
  return `${preview.state}${rate}${reason}${ring}`
}

async function recordingSample(session, sessionId) {
  const [status, stats] = await Promise.all([
    session.rpc('recording.status'),
    session.rpc('diagnostics.stats')
  ])
  return windowsRecordingSample(status, stats, sessionId)
}

async function checkWindowsTake(record, { activeMs, heldMs }) {
  const { before, after } = record
  if (
    !before?.targetFps ||
    before.targetFps !== after.targetFps ||
    before.compositor !== after.compositor ||
    before.encoder !== after.encoder ||
    before.d3d11?.generation !== after.d3d11?.generation
  )
    throw new Error('record: missing fps or recording route changed during the measurement')
  const { metrics, verdict } = await analyzeRecording(record.file, {
    ffmpegPath,
    ffprobePath,
    intendedFps: before.targetFps,
    // The benchmark selects no microphone. The synthetic track is silent.
    expectAudio: false
  })
  const failures = [
    ...verdict.failures,
    ...evaluateRecordingWallDuration({
      expectedDurationMs: activeMs,
      actualDurationSeconds: metrics.durationSeconds
    }),
    ...takeOverrunFailures({ heldMs, actualSeconds: metrics.durationSeconds })
  ]
  record.artifact = { metrics, warnings: verdict.warnings, failures, pass: failures.length === 0 }
  if (failures.length) throw new Error(`record: ${failures.join(', ')}`)
  log(
    `file: ${metrics.width}x${metrics.height}, ${metrics.observedFrames} frames, ${metrics.uniqueFrameCount} unique, ${before.compositor} compositor, ${before.encoder ?? before.videoOutput ?? 'unknown encoder'}`
  )
}

/**
 * Turns the bench's moving source on: the fixture camera, chosen by its own
 * id (never a selector-less pick, which can take a real camera), or the test
 * pattern. Answers what the scene's sources are.
 */
async function enableSource(session, args) {
  await setClips(session, false)
  if (args.camera !== 'fixture') {
    await session.command('enable-synthetic-source', { settleMs: 500 })
    return { kind: 'test-pattern', sources: { testPattern: true }, preset: 'screen-only' }
  }
  const devices = (await session.rpc('devices.list', {}, 30000))?.devices ?? []
  const camera = devices.find((d) => d.kind === 'camera' && d.id === FIXTURE_CAMERA_ID)
  if (!camera) throw new Error('the fixture camera is not listed (the backend must be a dev build)')
  await session.command('select-camera-device', { cameraId: camera.id, settleMs: 1000 })
  return {
    kind: 'fixture-camera',
    sources: { cameraId: camera.id },
    preset: 'camera-only',
    id: camera.id
  }
}

// ---------------------------------------------------------------- phases

async function quietRun({ args, runDir, results }) {
  const session = await launch({ args, runDir, label: 'quiet' })
  const r = {}
  // A step that fails is recorded by name (and fails the gate); the run's
  // other numbers are kept.
  const step = async (name, fn) => {
    try {
      await fn()
    } catch (error) {
      results.errors.push({ phase: name, error: error?.stack ?? String(error) })
      log(`${name} FAILED: ${error?.message ?? error}`)
    }
  }
  try {
    const first = await waitFirstPresent(session)
    r.launch = launchTimings(session)
    r.launch.firstPresentMs = first.at ? round(first.at - session.app.spawnedAt, 0) : null
    if (!first.at) results.errors.push({ phase: 'launch', error: 'no preview frame within 20 s' })
    log(
      `launch: backend ready ${r.launch.backendReadyMs} ms, connected ${r.launch.backendConnectedMs} ms, window+smoke ${r.launch.smokeServerMs} ms, first preview frame ${r.launch.firstPresentMs} ms (load ${r.launch.load1})`
    )
    const events = eventCounter(session.ws)
    if (args.ringLight !== 'off') {
      // On through the toggle's own path; past arming before any window.
      await session.command('ring-light-set', { on: true })
      await sleep(1500)
      r.ringLight = await session.command('ring-light-state')
      const want = args.ringLight === 'visible' ? 'visible' : 'invisible'
      if (r.ringLight?.state !== 'on' || r.ringLight?.presentation !== want)
        throw new Error(
          `ring light: expected on (${want}), got ${r.ringLight?.state} (${r.ringLight?.presentation})`
        )
      log(`ring light: on, ${r.ringLight.presentation}, ${r.ringLight.panel?.bands} bands`)
    }
    if (args.phases.includes('idle')) {
      if (windows) await setClips(session, false)
      await sleep(args.settleS * 1000)
      r.idle = await measureWindow(session, args.idleS, { events, preview: true })
      log(
        `idle: CPU ${percent(r.idle.cpu.totalPct)} % (${JSON.stringify(r.idle.cpu.byRolePct)}), redraws ${r.idle.redrawsPerSecond}/s, events ${r.idle.events.perSecond}/s ${r.idle.events.kbPerSecond} KB/s, mem ${JSON.stringify(r.idle.memoryMb)}${previewSuffix(r.idle)} (load ${r.idle.load1.before})`
      )
      r.previewRuntime = await session.command('inspect-native-preview-runtime').catch(() => null)
    }
    if (args.phases.includes('static'))
      await step('static', async () => {
        await setClips(session, false)
        const show = (sourceVisibility) =>
          session.command('studio-scene-layout', { patch: { sourceVisibility } })
        // A seeded profile may hide a source, or frame its camera, itself: put
        // back what was there.
        const { onStreamId: id, workingVisual: look } = await session.command('studio-scenes-state')
        if (!look) throw new Error('the scene has no look to put back')
        // Nothing drawn is nothing to hide. A profile that has picked no screen
        // is there already, and refuses a change of a layout that needs one.
        const hide = (await compositorSources(session))?.length !== 0
        const putBack = async () => {
          // The change above put the camera's own framing back to its preset, and
          // only the whole look brings it back. With the camera off nothing draws
          // that framing, and the app refuses the look.
          const framed = look.layout.cameraTransformMode === 'custom' && look.sources.cameraId
          if (!framed) return show(look.layout.sourceVisibility)
          const reply = await session
            .command('studio-scene-apply', { id, visual: look })
            .catch((error) => ({ message: error.message }))
          if (reply.applied) return
          await show(look.layout.sourceVisibility)
          throw new Error(`the camera's framing was not put back: ${reply.message ?? 'no reason'}`)
        }
        if (hide) await show({ camera: false, capture: false })
        let measured
        try {
          await sleep(args.settleS * 1000)
          measured = await measureWindow(session, args.idleS, { events, preview: true })
        } finally {
          if (hide) await putBack()
        }
        if (measured.sources?.length !== 0)
          throw new Error(
            `the window was not proven static: sources ${JSON.stringify(measured.sources)}`
          )
        r.idleStatic = measured
        log(
          `static: CPU ${percent(r.idleStatic.cpu.totalPct)} % (${JSON.stringify(r.idleStatic.cpu.byRolePct)}), redraws ${r.idleStatic.redrawsPerSecond}/s, sources ${JSON.stringify(r.idleStatic.sources)}${previewSuffix(r.idleStatic)} (load ${r.idleStatic.load1.before})`
        )
      })
    let source = null
    if (['idle', 'record', 'live', 'prompter'].some((p) => args.phases.includes(p))) {
      source = await enableSource(session, args)
      r.source = source.kind
      await sleep(args.settleS * 1000)
      if (args.phases.includes('idle')) {
        r.idlePattern = await measureWindow(session, args.idleS, { events, preview: true })
        r.previewPattern = await session.command('native-preview-surface-status').catch(() => null)
        log(
          `idle+${source.kind}: CPU ${percent(r.idlePattern.cpu.totalPct)} % (${JSON.stringify(r.idlePattern.cpu.byRolePct)}), redraws ${r.idlePattern.redrawsPerSecond}/s, events ${r.idlePattern.events.perSecond}/s${previewSuffix(r.idlePattern)} (load ${r.idlePattern.load1.before})`
        )
      }
      // The Clips ring is on by default: the same idle with it armed, so its
      // always-on encode shows.
      if (args.phases.includes('idle')) {
        await setClips(session, true)
        await sleep(args.settleS * 1000)
        r.idleClips = await measureWindow(session, args.idleS, { events, preview: true })
        await setClips(session, false)
        await sleep(3000)
        log(
          `idle+${source.kind}+Clips ring: CPU ${percent(r.idleClips.cpu.totalPct)} % (${JSON.stringify(r.idleClips.cpu.byRolePct)}), redraws ${r.idleClips.redrawsPerSecond}/s${previewSuffix(r.idleClips)} (load ${r.idleClips.load1.before})`
        )
      }
    }
    if (args.phases.includes('record'))
      await step('record', async () => {
        const ui = createUiDriver(session.smoke, { app: 'gpui' })
        const tStart = performance.now()
        // Selector-less Space: the key goes to the window, no accessibility tree.
        await ui.press('Space')
        const started = await waitRecording(
          session,
          (s) => s?.state === 'recording' && !s.replayOnly,
          15000
        )
        r.record = { startMs: started ? round(performance.now() - tStart, 0) : null }
        if (!started) {
          // Never measure an idle app as "recording": the phase fails by name.
          throw new Error('record: Space did not start a recording within 15 s')
        }
        const activeAt = performance.now()
        try {
          await sleep(5000)
          if (windows) r.record.before = await recordingSample(session, started.sessionId)
          r.record.window = await measureWindow(session, args.recS, { events, preview: true })
          if (windows) r.record.after = await recordingSample(session, started.sessionId)
        } catch (error) {
          // A failed sample can arrive after the session ended. Space would
          // start another take in that case, and a bare stop would end one
          // that started since: name this take (plan 265).
          await session
            .rpc('session.stop', { expectedSessionId: started.sessionId }, 60000)
            .catch(() => undefined)
          throw error
        }
        const tStop = performance.now()
        await ui.press('Space')
        const stopped = await waitRecording(session, (s) => s?.state !== 'recording', 60000)
        r.record.stopAckMs = stopped ? round(performance.now() - tStop, 0) : null
        const file = await resolveFinalRecordingPath({
          started,
          stopped,
          timeoutMs: 120000,
          pollMs: 10
        }).catch(() => null)
        r.record.stopToFileMs = file ? round(performance.now() - tStop, 0) : null
        if (!file) throw new Error('record: no final file within 120 s of Stop')
        r.record.file = file
        r.record.fileMb = file && existsSync(file) ? round(statSync(file).size / 1048576, 1) : null
        if (windows) {
          log(`record: preview ${previewText(r.record.window.preview)}`)
          await checkWindowsTake(r.record, { activeMs: tStop - activeAt, heldMs: tStop - tStart })
        }
        log(
          `record: start ${r.record.startMs} ms, CPU ${r.record.window.cpu.totalPct} % (${JSON.stringify(r.record.window.cpu.byRolePct)}), redraws ${r.record.window.redrawsPerSecond}/s, stop ack ${r.record.stopAckMs} ms, stop→file ${r.record.stopToFileMs} ms`
        )
        await sleep(3000)
      })
    if (args.phases.includes('prompter'))
      await step('prompter', async () => {
        r.prompter = await prompterPhase(session, args, events)
      })
    if (args.phases.includes('live')) {
      await step('live', async () => {
        r.live = await liveWindow({ session, args, events, source })
      })
    }
    const logPath = findBackendLog(session.stateDir)
    if (logPath) r.timeline = parseTimelineMarks(readFileSync(logPath, 'utf8'))
    r.guardTripped = session.guardTripped()
  } finally {
    await session.stop()
    results.quiet.push(r)
  }
}

async function liveWindow({ session, args, events, source }) {
  const port = 19000 + Math.floor(Math.random() * 900)
  const sinkDir = join(session.stateDir, 'rtmp-sink')
  mkdirSync(sinkDir, { recursive: true })
  const listener = spawn(
    ffmpegPath,
    [
      '-y',
      '-nostdin',
      '-hide_banner',
      '-loglevel',
      'error',
      '-listen',
      '1',
      '-i',
      `rtmp://127.0.0.1:${port}/live/bench`,
      '-c',
      'copy',
      '-f',
      'null',
      '-'
    ],
    { stdio: ['ignore', 'ignore', 'pipe'], windowsHide: true }
  )
  const stopListener = () => {
    if (listener.exitCode === null) listener.kill('SIGTERM')
  }
  cleanups.add(stopListener)
  await sleep(1000)
  const out = {}
  try {
    mkdirSync(join(session.stateDir, 'live-out'), { recursive: true })
    const authorization = await session.command('authorize-smoke-resource', {
      kind: 'output-directory',
      path: join(session.stateDir, 'live-out')
    })
    const t0 = performance.now()
    await session.rpc(
      'session.start',
      {
        sources: source?.sources ?? { testPattern: true },
        layout: benchLayout('bottom-right', source?.preset ?? 'screen-only'),
        output: {
          recordEnabled: false,
          streamEnabled: true,
          outputDirectoryCapability: authorization.capabilityId,
          video: BENCH_VIDEO,
          rtmp: {
            preset: 'custom',
            serverUrl: `rtmp://127.0.0.1:${port}/live`,
            streamKey: 'bench'
          }
        }
      },
      30000
    )
    out.startAckMs = round(performance.now() - t0, 0)
    await sleep(5000)
    out.window = await measureWindow(session, args.recS, { events })
    const t1 = performance.now()
    await session.rpc('session.stop', {}, 60000)
    out.stopAckMs = round(performance.now() - t1, 0)
    log(
      `live (local RTMP): start ${out.startAckMs} ms, CPU ${out.window.cpu.totalPct} % (${JSON.stringify(out.window.cpu.byRolePct)}), redraws ${out.window.redrawsPerSecond}/s, stop ${out.stopAckMs} ms`
    )
  } catch (error) {
    out.error = error?.message ?? String(error)
    log(`live: not measured: ${out.error}`)
    throw error
  } finally {
    cleanups.delete(stopListener)
    stopListener()
  }
  return out
}

/**
 * What playing costs over paused, during one recording. The app's CPU still
 * falls or rises in its first half minute, so it settles first and the four
 * windows run paused, playing, playing, paused.
 */
async function prompterPhase(session, args, events) {
  const play = (action) => session.command('notes-window-play', { action })
  const words =
    'I read every word of this test script at an even pace, and the text moves by itself.'
  await session.command('notes-window-open')
  await sleep(1500)
  await session.command('notes-window-save-document', {
    text: Array.from({ length: 200 }, () => words).join('\n\n'),
    fontScale: 'lg'
  })
  await session.command('studio-record', { timeoutMs: 20000 })
  // Notes in front for every window: a covered Notes pauses by itself.
  const measure = async (wanted) => {
    log(`prompter: ${wanted} for ${args.recS} s`)
    await session.command('notes-window-open')
    await sleep(500)
    if ((await play('state')).state !== wanted) await play('toggle')
    const { reading, ...window } = await measureWindow(session, args.recS, {
      events,
      front: 'notes-window-open',
      reading: () => play('state')
    })
    return {
      ...window,
      textRedraws: reading.after.draws - reading.before.draws,
      textSeconds: reading.seconds,
      failures: playWindowFailures({ ...reading, wanted })
    }
  }
  try {
    if ((await play('play')).asksFirst) await play('anyway')
    await sleep(Math.max(PROMPTER_SETTLE_S, args.settleS) * 1000)
    const windows = []
    for (const wanted of ['paused', 'playing', 'playing', 'paused'])
      windows.push({ wanted, ...(await measure(wanted)) })
    const out = { windows, ...playCost(windows) }
    log(
      `prompter: CPU ${windows.map((w) => `${w.wanted} ${w.cpu.totalPct} %`).join(', ')}: playing costs ${out.costPct} points, text redraws ${out.textRedrawsPerSecond}/s`
    )
    const failures = windows.flatMap((w, i) => w.failures.map((f) => `window ${i + 1}: ${f}`))
    if (failures.length) throw new Error(`prompter: not a measurement: ${failures.join('; ')}`)
    return out
  } finally {
    await session.command('studio-stop', { timeoutMs: 30000 }).catch(() => undefined)
    await play('edit').catch(() => undefined)
    await session.command('notes-window-close').catch(() => undefined)
  }
}

/** The full layout `scene.layout.apply_preview` and `session.start` take; only the corner moves. */
const benchLayout = (corner = 'bottom-right', layoutPreset = 'screen-only') => ({
  layoutPreset,
  cameraTransformMode: 'preset',
  cameraTransform: null,
  cameraCorner: corner,
  cameraSize: 'medium',
  cameraShape: 'rectangle',
  cameraMargin: 32,
  cameraFit: 'fill',
  cameraMirror: false,
  cameraZoom: 100,
  cameraOffsetX: 0,
  cameraOffsetY: 0,
  sideBySideSplit: '70-30',
  sideBySideCameraSide: 'right'
})
const BENCH_VIDEO = { preset: 'custom', width: 1920, height: 1080, fps: 30, bitrateKbps: 6000 }

/** A sidebar row by its accessible name. */
// Release builds carry no element ids in the tree, so rows go by name; the
// sidebar comes first in the tree, so its row is the first match.
const navRow = (name) => ({ name, role: 'button' })
const RECORD = { role: 'button', name: 'Record' }

/** The sidebar rows' accessible names (the pages a person can click). */
async function sidebarPages(ui) {
  const tree = await ui.tree().catch(() => null)
  const buttons = []
  const walk = (node) => {
    if (!node) return
    if (node.role === 'button' && node.label) buttons.push(node.label)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree)
  // The rows sit between the sidebar's Search and the account's Sign in.
  const from = buttons.indexOf('Search')
  const to = buttons.findIndex((label, i) => i > from && /^(Sign in|Account)/.test(label))
  return from >= 0 && to > from ? buttons.slice(from + 1, to) : buttons.slice(0, 12)
}

/** The page changed from `before`'s and a frame rendered after the click's press frame. */
async function waitPageRender(session, before, budgetMs = 3000) {
  const until = performance.now() + budgetMs
  while (performance.now() < until) {
    const state = await session.command('main-window-state').catch(() => null)
    if (state && state.page !== before.page && state.shellRenders >= before.shellRenders + 2)
      return { at: performance.now(), state }
    await sleep(1)
  }
  return { at: null, state: null }
}

async function waitRender(session, after, { page } = {}, budgetMs = 3000) {
  const until = performance.now() + budgetMs
  while (performance.now() < until) {
    const state = await session.command('main-window-state').catch(() => null)
    if (
      typeof state?.shellRenders === 'number' &&
      state.shellRenders > after &&
      (!page || state.page === page)
    )
      return { at: performance.now(), state }
    await sleep(1)
  }
  return { at: null, state: null }
}

async function uiRun({ args, runDir, results }) {
  const session = await launch({ args, runDir, label: 'ui' })
  const ui = createUiDriver(session.smoke, { app: 'gpui' })
  const r = { pages: {}, pagesInApp: {}, frameBuild: {}, keystroke: [], sceneSwitch: [] }
  try {
    await ui.waitFor(RECORD, { timeoutMs: 20000 })
    r.launch = launchTimings(session)
    r.launch.interactiveMs = round(performance.now() - session.app.spawnedAt, 0)
    log(`launch (ui): interactive Studio ${r.launch.interactiveMs} ms`)
    await sleep(args.settleS * 1000)

    // Round trip of one smoke command, to read the latencies below against.
    const rtts = []
    for (let i = 0; i < 30; i += 1) {
      const t = performance.now()
      await session.command('main-window-state')
      rtts.push(performance.now() - t)
    }
    r.smokeRttMs = summarize(rtts, 2)

    // Idle on the Studio before the page tour, and again after it (below):
    // leaving a page must stop its work at once (meters, polls, clocks), so
    // the two match (plan 261 S3).
    if (args.tourIdleS > 0) {
      r.idleBeforeTour = await measureWindow(session, args.tourIdleS)
      log(
        `ui: idle before the tour ${percent(r.idleBeforeTour.cpu.totalPct)} % (${JSON.stringify(r.idleBeforeTour.cpu.byRolePct)}, load ${r.idleBeforeTour.load1.before})`
      )
    }

    const pages = await sidebarPages(ui)
    r.pageNames = pages
    const studio = pages.find((name) => /studio/i.test(name)) ?? 'Studio'
    // One slow visit a page first, so what each page keeps has a name. Off by
    // default: it warms every page the tour below times.
    if (args.pageMemory && linux) {
      const app = () => appMemoryMb(session.appPid)
      r.pageMemoryMb = [{ page: 'launch', ...app() }]
      for (const name of pages) {
        await ui.click(navRow(name))
        await sleep(2500)
        r.pageMemoryMb.push({ page: name, ...app() })
      }
      await ui.click(navRow(studio))
      await sleep(500)
      log(
        `ui: app memory by first visit: ${r.pageMemoryMb.map((m) => `${m.page} ${m.anonymous}`).join(', ')} MB anonymous`
      )
    }
    for (let repeat = 0; repeat < args.pageRepeats; repeat += 1) {
      for (const name of pages) {
        if (name === studio) continue
        for (const target of [name, studio]) {
          const before = await session.command('main-window-state')
          const t0 = performance.now()
          await ui.click(navRow(target))
          // The click's press frame is one render; the new page is the next
          // one (it may land before the click command answers).
          const done = await waitPageRender(session, before)
          const clicked = done.state ?? before
          const ms = done.at ? done.at - t0 : null
          const key = target === studio ? `${studio} (back)` : target
          ;(r.pages[key] ??= []).push(round(ms, 1))
          // The app's own clock (plan 261 S3): navigate → the new page's
          // frame painted, read off the same frame (the state answers on the
          // UI thread, after that frame's paint). Absent on older builds.
          if (
            typeof clicked.pageFrames === 'number' &&
            clicked.pageFrames > (before.pageFrames ?? 0)
          )
            (r.pagesInApp[key] ??= []).push(round(clicked.pageFrameMs, 2))
          if (before.page === clicked.page && target !== studio) {
            r.pageWarnings ??= []
            r.pageWarnings.push(`${target}: page stayed ${clicked.page}`)
          }
          await sleep(150)
        }
      }
    }
    // Whole-window frame build on each page (layout, prepaint, paint; not
    // presented): what one wasted redraw costs there.
    for (const name of pages) {
      await ui.click(navRow(name))
      await sleep(400)
      const answer = await session
        .command('ui-scroll', { dx: 0, dy: 1, repeat: 30, timeoutMs: 5000 }, 20000)
        .catch((error) => ({ error: error.message }))
      r.frameBuild[name] = answer?.frameMs ?? answer
    }
    await ui.click(navRow(studio))
    await sleep(500)
    if (args.tourIdleS > 0) {
      await sleep(2000)
      r.idleAfterTour = await measureWindow(session, args.tourIdleS)
      log(
        `ui: idle after visiting every page ${percent(r.idleAfterTour.cpu.totalPct)} % (${JSON.stringify(r.idleAfterTour.cpu.byRolePct)}, redraws ${r.idleAfterTour.redrawsPerSecond}/s, load ${r.idleAfterTour.load1.before})`
      )
    }

    // Keystroke → rendered: letters typed into the open command palette,
    // as a person types right after opening it (the keys go to whatever has
    // the focus; the palette's field shows them). Idle draws ~0/s, so the
    // next render after the key is the key's frame.
    try {
      await ui.click(navRow('Search'))
      await sleep(400)
      for (let i = 0; i < 20; i += 1) {
        const state = await session.command('main-window-state')
        const t0 = performance.now()
        await session.command('ui-key', {
          key: String.fromCharCode(97 + (i % 26)),
          timeoutMs: 2000
        })
        const done = await waitRender(session, state.shellRenders)
        r.keystroke.push(done.at ? round(done.at - t0, 1) : null)
        await sleep(100)
      }
      const field = await session
        .command('ui-find', { role: 'text-input', label: 'Search', timeoutMs: 1000 })
        .catch(() => null)
      r.keystrokeFieldValue = field?.element?.value ?? null
      await ui.press('Escape')
    } catch (error) {
      r.keystrokeError = error?.message ?? String(error)
      await ui.press('Escape').catch(() => undefined)
    }

    // Scene switch → presented: a committed layout change.
    const source = await enableSource(session, args)
    r.source = source.kind
    await sleep(3000)
    const corners = ['top-left', 'top-right', 'bottom-left', 'bottom-right']
    for (let i = 0; i < 12; i += 1) {
      const t0 = performance.now()
      await session.rpc('scene.layout.apply_preview', {
        sources: source.sources,
        // The fixture's scene is camera-only (no screen exists in a smoke
        // run): its size and corner move instead.
        layout: {
          ...benchLayout(
            corners[i % corners.length],
            source.kind === 'fixture-camera' ? 'camera-only' : 'screen-only'
          ),
          cameraSize: ['small', 'medium', 'large'][i % 3]
        },
        video: BENCH_VIDEO
      })
      const ack = performance.now() - t0
      const target = (await session.rpc('compositor.status'))?.sceneRevision
      const until = performance.now() + 3000
      let presented = null
      while (performance.now() < until) {
        const surface = await session.command('native-preview-surface-status').catch(() => null)
        if (typeof target === 'number' && (surface?.presentedSceneRevision ?? 0) >= target) {
          presented = performance.now() - t0
          break
        }
        await sleep(2)
      }
      r.sceneSwitch.push({ ackMs: round(ack, 1), presentedMs: round(presented, 1) })
      await sleep(400)
    }
    const held = sceneSwitchHeldReason(r.sceneSwitch, readBackendLog(session))
    if (held) r.sceneSwitchHeld = held
    log(
      `ui: page switch median ${summarize(Object.entries(r.pages).flatMap(([, v]) => v)).median} ms, keystroke median ${summarize(r.keystroke).median} ms, scene switch presented ${r.sceneSwitchHeld ? `not measured (${r.sceneSwitchHeld})` : `median ${summarize(r.sceneSwitch.map((s) => s.presentedMs)).median} ms`}`
    )
    r.guardTripped = session.guardTripped()
  } finally {
    await session.stop()
  }
  results.ui.push(r)
}

/** A short take, then N copies of its row, then a fresh launch that opens the Library. */
async function libraryRun({ args, runDir, results }) {
  const seedSession = await launch({ args, runDir, label: 'library-seed' })
  let dbPath = null
  try {
    const isolation = await seedSession.command('inspect-backend-state-isolation', {})
    dbPath = isolation?.databasePath ?? isolation?.paths?.database ?? null
    await setClips(seedSession, false)
    await seedSession.command('enable-synthetic-source', { settleMs: 500 })
    await sleep(2000)
    const ui = createUiDriver(seedSession.smoke, { app: 'gpui' })
    await ui.press('Space')
    const started = await waitRecording(seedSession, (s) => s?.state === 'recording', 15000)
    // Never measure an empty Library: no seed take is a named error.
    if (!started) throw new Error('library: the seed take never started')
    await sleep(3000)
    await ui.press('Space')
    const stopped = await waitRecording(seedSession, (s) => s?.state !== 'recording', 60000)
    const file = await resolveFinalRecordingPath({
      started,
      stopped,
      timeoutMs: 120000,
      pollMs: 50
    }).catch(() => null)
    if (!file) throw new Error('library: the seed take left no final file')
    await sleep(3000)
  } finally {
    await seedSession.stop()
  }
  const cloned = cloneSessions(dbPath, args.libraryRows)
  log(`library: ${cloned} recordings in ${dbPath}`)
  if (cloned < args.libraryRows) {
    throw new Error(`library: ${cloned} rows seeded, ${args.libraryRows} asked for`)
  }
  const r = { rows: cloned, open: [] }
  // The same profile, relaunched: copy its database into the new launch's dir.
  const session = await launch({
    args: { ...args, seed: dbPath },
    runDir,
    label: 'library'
  })
  const ui = createUiDriver(session.smoke, { app: 'gpui' })
  try {
    await ui.waitFor(RECORD, { timeoutMs: 20000 })
    await sleep(5000)
    const pages = await sidebarPages(ui)
    const library = pages.find((name) => /library/i.test(name)) ?? 'Library'
    const studio = pages.find((name) => /studio/i.test(name)) ?? 'Studio'
    for (let i = 0; i < args.pageRepeats + 1; i += 1) {
      const before = await session.command('main-window-state')
      const t0 = performance.now()
      await ui.click(navRow(library))
      const done = await waitPageRender(session, before)
      r.open.push(done.at ? round(done.at - t0, 1) : null)
      await sleep(1500)
      await ui.click(navRow(studio))
      await sleep(500)
    }
    await ui.click(navRow(library))
    await sleep(1500)
    const answer = await session
      .command('ui-scroll', { dx: 0, dy: 120, repeat: 30, timeoutMs: 5000 }, 20000)
      .catch((error) => ({ error: error.message }))
    r.scrollFrameMs = answer?.frameMs ?? answer
    const idle = await measureWindow(session, Math.min(30, args.idleS))
    r.idleOnLibrary = idle
    log(
      `library (${cloned} rows): open median ${summarize(r.open).median} ms (first ${r.open[0]} ms), scroll frame p95 ${r.scrollFrameMs?.p95 ?? 'n/a'} ms, idle CPU ${idle.cpu.totalPct} %`
    )
  } finally {
    await session.stop()
  }
  results.library.push(r)
}

/** Copies the newest recording's row N-1 times, with new ids (a Python -I sqlite3 script). */
function cloneSessions(dbPath, n) {
  const script = `
import sqlite3, sys, uuid
db = sqlite3.connect(sys.argv[1])
cols = [r[1] for r in db.execute("pragma table_info(sessions)")]
row = db.execute("select * from sessions order by rowid desc limit 1").fetchone()
if row is None:
    print(0); sys.exit(0)
idx = cols.index('id')
for i in range(int(sys.argv[2]) - 1):
    values = list(row)
    values[idx] = str(uuid.uuid4())
    db.execute(f"insert into sessions ({','.join(cols)}) values ({','.join('?' * len(cols))})", values)
db.commit()
print(db.execute("select count(*) from sessions").fetchone()[0])
`
  const python = pythonCommand()
  const result = spawnSync(
    python.command,
    [...python.args, '-I', '-c', script, dbPath, String(n)],
    { encoding: 'utf8' }
  )
  if (result.error || result.status !== 0) {
    const detail = [result.error?.message, result.stderr].filter(Boolean).join(' ').trim()
    throw new Error(
      `library seed failed: could not run "${[python.command, ...python.args].join(' ')}" (${detail || `exit ${result.status}`}). ` +
        'Install Python 3 (on Windows, the python.org launcher `py -3`) or set VIDEORC_SMOKE_PYTHON_PATH.'
    )
  }
  return Number(result.stdout.trim())
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  mkdirSync(args.out, { recursive: true })
  const results = { quiet: [], ui: [], library: [], errors: [] }
  const layout = cargoBinaryLayout(args.binary)
  const binaryGit = (...gitArgs) =>
    layout.checkout
      ? spawnSync('git', ['-C', layout.checkout, ...gitArgs], { encoding: 'utf8' }).stdout?.trim()
      : ''
  const binaryModifiedAt = statSync(args.binary).mtime.toISOString()
  const binaryCheckoutHeadCommittedAt = binaryGit('log', '-1', '--format=%cI') || null
  const meta = {
    binary: args.binary,
    // The bench script's own revision. The `binaryCheckout*` fields are
    // checkout metadata, not verified build provenance: they describe the
    // checkout the binary sits in, which may have moved on since the build.
    // binaryPathProfile is the Cargo profile folder the binary sits in (e.g.
    // `release`), path-derived, not a verified property of the build.
    git: spawnSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).stdout.trim(),
    binaryCheckoutHead: binaryGit('rev-parse', 'HEAD') || null,
    binaryCheckoutHeadCommittedAt,
    // Tracked edits that may or may not be in the build.
    binaryCheckoutDirty: layout.checkout
      ? Boolean(binaryGit('status', '--porcelain', '--untracked-files=no'))
      : null,
    binaryModifiedAt,
    binaryPredatesCheckoutHead: binaryPredatesCheckoutHead({
      binaryModifiedAt,
      headCommittedAt: binaryCheckoutHeadCommittedAt
    }),
    binaryPathProfile: layout.profile,
    windowsHost: windows ? await windowsHostInfo() : null,
    startedAt: new Date().toISOString(),
    args: { ...args, binary: undefined },
    platform: process.platform,
    osRelease: release(),
    memoryMetric: windows ? 'workingSet' : linux ? 'pss' : 'phys_footprint',
    loadAtStart: windows ? null : loadavg(),
    host:
      windows || linux
        ? cpus()[0]?.model
        : execFileSync('sysctl', ['-n', 'machdep.cpu.brand_string'], {
            encoding: 'utf8'
          }).trim()
  }
  log(`out ${args.out}; load ${load1()}; ${meta.host}`)
  if (meta.binaryPredatesCheckoutHead) {
    log(
      'warning: the binary is older than its checkout HEAD commit, so it may not match that HEAD. Rebuild before comparing.'
    )
  }
  for (let run = 0; run < args.runs; run += 1) {
    const runDir = join(args.out, `run-${run + 1}`)
    mkdirSync(runDir, { recursive: true })
    log(`run ${run + 1}/${args.runs} (load ${load1()})`)
    // One phase's failure is recorded and the rest still run.
    const attempt = async (name, fn) => {
      try {
        await fn({ args, runDir, results })
      } catch (error) {
        results.errors.push({ run: run + 1, phase: name, error: error?.stack ?? String(error) })
        log(`run ${run + 1} ${name} FAILED: ${error?.message ?? error}`)
      }
      writeFileSync(join(args.out, 'raw.json'), JSON.stringify({ meta, results }, null, 2))
    }
    if (
      ['launch', 'idle', 'static', 'record', 'live', 'prompter'].some((p) =>
        args.phases.includes(p)
      )
    ) {
      await attempt('quiet', quietRun)
    }
    if (args.phases.includes('ui')) await attempt('ui', uiRun)
    if (args.phases.includes('library')) await attempt('library', libraryRun)
    writeFileSync(join(args.out, 'raw.json'), JSON.stringify({ meta, results }, null, 2))
  }
  const summary = summarizeAll(results)
  // Loaded when any measured window or launch ran above --max-load.
  const loads = []
  const collect = (node) => {
    if (!node || typeof node !== 'object') return
    if (node.load1 && typeof node.load1 === 'object')
      loads.push(node.load1.before, node.load1.after)
    else if (typeof node.load1 === 'number') loads.push(node.load1)
    for (const value of Object.values(node)) if (value && typeof value === 'object') collect(value)
  }
  collect(results)
  const loaded = loads.some((value) => typeof value === 'number' && value > args.maxLoad)
  meta.finishedAt = new Date().toISOString()
  meta.loaded = windows ? null : loaded
  meta.guardBreaches = guardBreaches
  let budgets = null
  if (args.budgets) {
    budgets = checkBudgets(summary, JSON.parse(readFileSync(args.budgets, 'utf8')))
    for (const f of budgets.failures)
      log(`OVER BUDGET ${f.name} ${f.stat} ${f.value}${f.unit} > ${f.max}${f.unit}`)
    if (budgets.missing.length) log(`not measured: ${budgets.missing.join(', ')}`)
  }
  writeFileSync(join(args.out, 'summary.json'), JSON.stringify({ meta, summary, budgets }, null, 2))
  writeFileSync(join(args.out, 'raw.json'), JSON.stringify({ meta, results }, null, 2))
  log(
    `summary ${join(args.out, 'summary.json')}${loaded ? ' (LOADED: some windows above --max-load)' : ''}`
  )
  for (const [name, s] of Object.entries(summary)) {
    log(`  ${name.padEnd(30)} median ${s.median ?? 'n/a'}  p95 ${s.p95 ?? 'n/a'}  (n=${s.n})`)
  }
  if (results.errors.length) log(`${results.errors.length} phase(s) failed; see raw.json errors`)
  for (const breach of guardBreaches)
    log(`FAIL: device guard tripped in ${breach.label}: ${breach.text}`)
  if (budgets?.missing.length)
    log(`FAIL: budgeted metrics not measured: ${budgets.missing.join(', ')}`)
  if (
    budgets?.failures.length ||
    budgets?.missing.length ||
    results.errors.length ||
    guardBreaches.length
  )
    process.exitCode = 1
}

main().catch((error) => {
  console.error(error?.stack ?? String(error))
  process.exitCode = 1
})
