#!/usr/bin/env node
// Live macOS proof for the menu bar item (plan 265): the GPUI dev app's real
// NSStatusItem, read back from AppKit (`status-item-state`) and clicked
// through its own menu (`status-item-activate`, AppKit's
// `performActionForItemAtIndex:`, the path a click takes).
//
// - At launch in a fresh profile the item is in the menu bar (the setting
//   defaults to on), idle, with "Start recording", "Open Videorc" and
//   "Quit Videorc", and its status line is the status bar's own words.
// - The status line and the dimmed rows refuse a click; an unknown entry is
//   refused by name.
// - The `showMenuBarItem` setting (Settings' switch's key) off takes the item
//   away, on brings it back with the ⌘-drag position it saved.
// - "Start recording" starts a recording (never the Clips buffer, which is
//   saved off first); the item turns red (AppKit's image, not a template),
//   reads "Stop recording" and its clock ticks. "Stop recording" stops it;
//   with the main window closed, a start and a stop leave it closed.
// - While a seeded local live session runs (P1528's seed: no network, no
//   destination), "End livestream" asks the End livestream question in the
//   main window and never ends the livestream silently; "Keep streaming"
//   leaves it running.
// - "Open Videorc" brings a closed main window back, "Quit Videorc" quits
//   and keeps the saved ⌘-drag position.
// - The owner's ⌘-drag position is put back once the app has exited (and on
//   Ctrl-C, launch included); the run fails if it does not read as before.
//
// macOS only: Windows and Linux have no menu bar item yet, so the smoke SKIPs
// there naming why. It never goes live and never opens a real camera or
// microphone, nor a real display: the profile's scenes all show the test
// pattern before the app starts, and the smoke stops before any click or
// Record while a scene or a picked source is anything else. Isolated temporary
// profile; only the app's own PIDs are reaped.
//
//   pnpm smoke:status-item [-- --out <dir>] [-- --debug] [-- --hold]
//
// `--hold` stops twice (idle, and on a seeded on-air session) for the by-hand
// check in docs/gpui/menu-bar-check.md.

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

import { launchDevApp } from './lib/app-launcher.mjs'
import { enableTestPattern } from './lib/gpui-preview-probe.mjs'
import { readGpuiStatusBar } from './lib/gpui-status-bar.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { ALLOW_REAL_DEVICES_ENV, realDevicesAllowed } from './lib/smoke-fixture-devices.mjs'
import {
  MENU_SCENES,
  menuProblems,
  realSourceProblem,
  seedMenuProfile
} from './lib/status-item-smoke.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const { values } = parseArgs({
  // `pnpm smoke:status-item -- --out <dir>` hands the script a bare `--`.
  args: process.argv.slice(2).filter((arg) => arg !== '--'),
  options: {
    out: { type: 'string' },
    debug: { type: 'boolean', default: false },
    hold: { type: 'boolean', default: false }
  }
})

if (process.platform !== 'darwin') {
  console.log(
    `SKIP smoke:status-item: the menu bar item is macOS only (plan 265); ${process.platform} has no status item to read yet.`
  )
  process.exit(0)
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** The PIDs under `rootPid` (the app's backend and its children), read once. */
function descendants(rootPid) {
  let table = []
  try {
    table = execFileSync('ps', ['-axo', 'pid=,ppid='], { encoding: 'utf8' })
      .trim()
      .split('\n')
      .map((line) => line.trim().split(/\s+/).map(Number))
  } catch {
    return []
  }
  const out = []
  const walk = (pid) => {
    for (const [child, parent] of table) {
      if (parent === pid && !out.includes(child)) {
        out.push(child)
        walk(child)
      }
    }
  }
  walk(rootPid)
  return out
}

function signalOwnedPids(pids, signal) {
  for (const pid of pids) {
    if (!pid || pid === process.pid) continue
    try {
      process.kill(pid, signal)
    } catch {}
  }
}

/** A user default as `defaults read` prints it, or null when it is not set. */
function readDefault(domain, key) {
  try {
    return execFileSync('defaults', ['read', domain, key], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore']
    }).trim()
  } catch {
    return null
  }
}

/** Resolves true once the child exits, false at the deadline. */
function waitForExit(child, timeoutMs) {
  if (!child) return Promise.resolve(true)
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve(true)
  return new Promise((done) => {
    const timer = setTimeout(() => done(false), timeoutMs)
    child.once('exit', () => {
      clearTimeout(timer)
      done(true)
    })
  })
}

/**
 * `--hold`: the app stays as it is, for a person to look, until Enter. The run
 * ends at once if `check` throws meanwhile (a real source was picked).
 */
const holdForEyes = async (what, check) => {
  if (!values.hold) return
  console.log(`\nHOLD ${what}. Leave it as you found it, then press Enter.`)
  let holding = true
  process.stdin.resume()
  const entered = new Promise((done) => process.stdin.once('data', done))
  const watched = (async () => {
    while (holding) {
      await check()
      await sleep(500)
    }
  })()
  try {
    await Promise.race([entered, watched])
  } finally {
    holding = false
    process.stdin.pause()
  }
  await watched
}

const stateDir = mkdtempSync(join(tmpdir(), 'smoke-status-item-'))
const profileDir = join(stateDir, 'profile')
const shotsDir = join(stateDir, 'shots')
mkdirSync(profileDir, { recursive: true })
mkdirSync(shotsDir, { recursive: true })

let app = null
// The ⌘-drag position S3 seeds, and what was there before: put back only
// after the app has exited, so a running app never holds the stand-in
// afterwards (and on Ctrl-C too).
let seededPosition = null
/** Puts the owner's ⌘-drag position back; the problem, or null once it reads as before. */
const restorePosition = () => {
  if (!seededPosition) return null
  const { domain, key, prior } = seededPosition
  try {
    if (prior === null) {
      // `defaults delete` fails when the key is already gone, which is fine.
      try {
        execFileSync('defaults', ['delete', domain, key], { stdio: 'ignore' })
      } catch {}
    } else {
      execFileSync('defaults', ['write', domain, key, '-float', prior], { stdio: 'ignore' })
    }
  } catch (error) {
    return `could not put the ⌘-drag position in ${domain} back to ${prior}: ${error.message}`
  }
  const now = readDefault(domain, key)
  if (now !== prior) {
    return `the ⌘-drag position in ${domain} reads ${now}, was ${prior} before the run`
  }
  seededPosition = null
  return null
}
// The app's own children, recorded before Quit: once the app has exited they
// are no longer found under its PID.
let ownedAfterQuit = []
const results = []
/** App log lines that name a panic or a fatal error; any one fails the run. */
const fatalLines = []
const pass = (row, name, detail) => {
  results.push({ row, name, ok: true, detail })
  console.log(`PASS [${row}] ${name}: ${detail}`)
}

const stopApp = async (handle) => {
  if (!handle) return
  const pid = handle.process?.pid
  const kids = pid ? descendants(pid) : []
  try {
    await handle.stop()
  } catch {}
  const all = [...kids, ...(pid ? [pid] : [])]
  signalOwnedPids(all, 'SIGTERM')
  await sleep(300)
  signalOwnedPids(all, 'SIGKILL')
}

const cleanup = async () => {
  await stopApp(app)
  app = null
  if (ownedAfterQuit.length) {
    signalOwnedPids(ownedAfterQuit, 'SIGTERM')
    await sleep(300)
    signalOwnedPids(ownedAfterQuit, 'SIGKILL')
  }
  // Only once the app has exited: a running app would hold the stand-in.
  const restoreProblem = restorePosition()
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  return restoreProblem
}

/** Blocks for `ms`: the interrupt path must finish before anything else runs. */
const sleepSync = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms)

// The app's PID from its spawn, before the handshake hands over `app`.
let spawnedPid = null
let checksPassed = false
let interrupted = false
// Ctrl-C: everything synchronous, because the app-run lock's own handler
// exits the process as soon as it runs; an awaited cleanup would be cut
// short and leave the app running. Only the app's own PIDs are signalled.
const interrupt = (signal) => {
  if (interrupted) return
  interrupted = true
  console.error(`\n${signal}: stopping the app and putting the ⌘-drag position back`)
  const pid = app?.process?.pid ?? spawnedPid
  // The launcher makes the app the leader of its own process group, and the
  // backend it spawns stays in it: the group reaches a child spawned after
  // any snapshot of the tree. The listed PIDs cover one that left it.
  const signalGroup = (sig) => {
    if (!pid || process.platform === 'win32') return
    try {
      process.kill(-pid, sig)
    } catch {}
  }
  const owned = [...(pid ? [...descendants(pid), pid] : []), ...ownedAfterQuit]
  signalGroup('SIGTERM')
  signalOwnedPids(owned, 'SIGTERM')
  sleepSync(300)
  signalGroup('SIGKILL')
  signalOwnedPids([...owned, ...(pid ? descendants(pid) : [])], 'SIGKILL')
  const problem = restorePosition()
  if (problem) console.error(`FAIL ${problem}`)
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  process.exit(signal === 'SIGHUP' ? 129 : signal === 'SIGTERM' ? 143 : 130)
}
// SIGHUP too (a closed terminal): the app-run lock exits on all three.
process.on('SIGINT', interrupt)
process.on('SIGTERM', interrupt)
process.on('SIGHUP', interrupt)

try {
  assert.ok(
    !realDevicesAllowed(),
    `this smoke uses test sources only; unset ${ALLOW_REAL_DEVICES_ENV} to run it`
  )
  await seedMenuProfile(profileDir)
  app = await launchDevApp({
    onSpawn: (pid) => {
      spawnedPid = pid
    },
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: shotsDir,
      VIDEORC_USER_DATA_DIR: profileDir,
      VIDEORC_APP_DATA_DIR: profileDir,
      VIDEORC_SMOKE_SKIP_FIRST_RUN: '1',
      VIDEORC_PREMIUM_FEATURES: 'basic',
      VIDEORC_FIXTURE_CAMERA: join(repo, 'scripts', 'fixtures', 'camera-background'),
      // The dev app has no microphone grant; never a real microphone in a smoke.
      // The engine opens none at all, so a Record also drops the one picked.
      VIDEORC_SMOKE_DISABLE_NATIVE_MICROPHONE: '1',
      // Lists the synthetic microphone S9 picks.
      VIDEORC_CAPTION_CONTRACT_TEST: '1'
    },
    timeoutMs: 180_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready'],
    onLine: (line) => {
      // A panic anywhere fails the run, even when every step still answers.
      if (/panicked at|\bFATAL\b/.test(line)) fatalLines.push(line)
      if (
        values.debug ||
        line.includes('panic') ||
        line.includes('FATAL') ||
        line.includes('ERROR') ||
        line.includes('[videorc-app] Record:') ||
        line.includes('menu bar')
      ) {
        console.error('[app]', line)
      }
    }
  })

  const smokeConn = app.connections['preview-motion-ready']
  const send = (command, params = {}, timeoutMs = 30_000) =>
    requestSmokeCommand(smokeConn, command, params, { timeoutMs })
  /** Throws while the app could capture something real. */
  const testSourcesOnly = async (before) => {
    const problem = realSourceProblem(await send('studio-scenes-state'), await send('studio-state'))
    assert.equal(problem, null, `STOPPED before ${before}: ${problem}`)
  }
  // Every click in the menu and every Record goes through here.
  const smokeCommand = async (command, params, timeoutMs) => {
    if (command === 'status-item-activate' || command === 'studio-record') {
      await testSourcesOnly(params?.title ? `"${params.title}"` : command)
    }
    return send(command, params, timeoutMs)
  }
  const ui = createUiDriver(smokeConn, { app: 'gpui' })

  /** Polls `read` until `pred` holds; the timeout names the last answer. */
  const until = async (read, pred, label, timeoutMs = 20_000) => {
    const deadline = Date.now() + timeoutMs
    let last = null
    let lastError = null
    while (Date.now() < deadline) {
      try {
        last = await read()
        lastError = null
        if (pred(last)) return last
      } catch (error) {
        lastError = error
      }
      await sleep(150)
    }
    throw new Error(
      `Timed out waiting for ${label}; last ${JSON.stringify(last)}${lastError ? ` (last error: ${lastError.message})` : ''}`
    )
  }

  const studioState = () => smokeCommand('studio-state')
  const itemState = () => smokeCommand('status-item-state')
  const waitStudio = (pred, label, timeoutMs = 20_000) => until(studioState, pred, label, timeoutMs)
  const waitItem = (pred, label, timeoutMs = 20_000) => until(itemState, pred, label, timeoutMs)
  const idle = (s) => s.phase === 'idle' && !s.startPending && !s.stopPending
  /** Idle at every read for `steadyMs` in a row (a late Clips start included). */
  const waitSteadyIdle = async (label, steadyMs = 2_000, timeoutMs = 30_000) => {
    const deadline = Date.now() + timeoutMs
    let since = null
    let last = null
    while (Date.now() < deadline) {
      last = await studioState()
      if (!idle(last)) since = null
      else if (since === null) since = Date.now()
      else if (Date.now() - since >= steadyMs) return last
      await sleep(150)
    }
    throw new Error(`Timed out waiting for ${label}; last ${JSON.stringify(last)}`)
  }

  const PRIMARY_COMMANDS = new Set(['record', 'stop', 'stopCloudRecording'])
  const entries = (item) => (item?.entries ?? []).filter((e) => !e.separator)
  const entry = (item, title) => entries(item).find((e) => e.title === title) ?? null
  const statusLine = (item) => item?.entries?.[0] ?? null
  const primary = (item) => entries(item).find((e) => PRIMARY_COMMANDS.has(e.command)) ?? null
  // `template` is AppKit's own image: the idle ring takes the menu bar's
  // colour; a lit picture is the red one, never a template.
  const reads = (item, { icon, title, enabled = true }) =>
    item?.present === true &&
    item.icon === icon &&
    item.template === (icon === 'idle') &&
    primary(item)?.title === title &&
    primary(item)?.enabled === enabled

  // The main window up and the backend answering, as the OS-integration smoke waits.
  await until(
    () => smokeCommand('main-window-state'),
    (s) => s?.visible === true,
    'the main window'
  )

  // The synthetic test pattern is the scene's source, so Record can start
  // without a Screen Recording grant (as probe:library-player does).
  // The Clips buffer (which may start at launch) is off so every phase read
  // below is the recording's, never the buffer's. The switch is saved off
  // first: the launch's own arming reads it from the backend's first
  // `replay.status`, which may land after a run-only disarm and arm it again.
  await smokeCommand('studio-capture-configure', {
    config: { replayBuffer: { enabled: false, explicit: true } }
  })
  await smokeCommand('studio-replay-buffer', { armed: false })
  await enableTestPattern(smokeCommand)
  await until(
    () => testSourcesOnly('the first check').then(() => true),
    (ready) => ready,
    'the profile to hold test sources only',
    10_000
  )
  // Idle and staying so: a buffer start already sent ends only after it lands.
  await waitSteadyIdle('an idle session at launch')

  // ── S1: in the menu bar at launch, idle, reading the status bar's words ──
  let item = await waitItem(
    (i) => reads(i, { icon: 'idle', title: 'Start recording' }),
    'the menu bar item at launch (on by default in a fresh profile)',
    30_000
  )
  assert.equal(item.visible, true, 'the menu bar item must be visible')
  assert.equal(item.autosaveName, 'videorc.menu-bar-item', 'the ⌘-drag position autosave name')
  assert.equal(
    item.symbol,
    true,
    'the idle picture must be the SF Symbol (macOS 12+); false means the words fallback ran'
  )
  // Every row, in order, runs its own command through our target and selector
  // (a nil target would read null here); no microphone is picked, Clips is off
  // and nothing is recorded yet, so their rows are left out.
  const expectMenu = async (expected, label) => {
    try {
      return await waitItem((i) => menuProblems(i.entries, expected).length === 0, label, 10_000)
    } catch (error) {
      assert.deepEqual(menuProblems((await itemState()).entries, expected), [], label)
      throw error
    }
  }
  item = await expectMenu(
    [
      ['Start recording', 'record'],
      ['Hide screen', 'hideScreen'],
      ['Switch scene', MENU_SCENES],
      ['Open Videorc', 'openVideorc'],
      ['Open Notes', 'openNotes'],
      ['Open Stream Manager', 'openStreamManager'],
      ['Quit Videorc', 'quit']
    ],
    'the rows of a fresh profile, each with its own command'
  )
  const words = (await readGpuiStatusBar(ui, smokeCommand)).words
  item = await waitItem(
    (i) => statusLine(i)?.title === words,
    `the status line to read the status bar's "${words}"`
  )
  const line = statusLine(item)
  assert.equal(line.enabled, false, 'the status line is dimmed')
  assert.equal(line.command, null, 'the status line runs nothing')
  assert.equal(item.accessibilityLabel, `Videorc, ${words}`, 'the button is named by the state')
  assert.equal(item.toolTip, `Videorc, ${words}`, 'the tooltip says the state')
  pass(
    'S1',
    'Menu bar item at launch',
    `present, icon ${item.icon} (AppKit's image a template: ${item.template}), "${line.title}" = status bar "${words}", ${entries(
      item
    )
      .map((e) => `"${e.title}"${e.enabled ? '' : ' (dimmed)'}`)
      .join(', ')}`
  )

  // ── S2: dimmed rows and unknown entries refuse a click ──
  await assert.rejects(
    smokeCommand('status-item-activate', { title: line.title }),
    /disabled/,
    'the dimmed status line must refuse a click'
  )
  await assert.rejects(
    smokeCommand('status-item-activate', { title: 'No such entry' }),
    /has no "No such entry" entry/,
    'an unknown entry must be refused by name'
  )
  const afterRefused = await studioState()
  assert.ok(
    idle(afterRefused),
    `a refused click must leave the session idle; read ${JSON.stringify(afterRefused)}`
  )
  pass('S2', 'Dimmed and unknown entries refused', `"${line.title}" refused; unknown refused`)

  // ── S3: the setting takes the item away and brings it back with the
  // ⌘-drag position it saved (AppKit's removeStatusItem: and the item's
  // release forget it; the app puts it back). The setting is written through
  // the Studio's own write, under the key Settings' switch saves (the
  // shared `studio_switch`). The smoke reads the saved position, which
  // AppKit places the item by; where it lands is checked by eye. The
  // stand-in stays until after S8, which proves Quit keeps it too. ──
  const domain = item.defaultsDomain
  assert.ok(domain, 'status-item-state must name the app defaults domain')
  const positionKey = 'NSStatusItem Preferred Position videorc.menu-bar-item'
  seededPosition = { domain, key: positionKey, prior: readDefault(domain, positionKey) }
  // A stand-in for a ⌘-drag: AppKit's own key, in the app's own domain.
  execFileSync('defaults', ['write', domain, positionKey, '-float', '777'])
  await waitItem((i) => i.preferredPosition === 777, 'the seeded ⌘-drag position', 10_000)
  await smokeCommand('studio-put-setting', { key: 'showMenuBarItem', value: false })
  const gone = await waitItem((i) => i.present === false, 'the item to leave the menu bar')
  assert.deepEqual(gone.entries, [], 'an absent item has no entries')
  assert.equal(gone.preferredPosition, 777, 'turning the item off must keep its position')
  await smokeCommand('studio-put-setting', { key: 'showMenuBarItem', value: true })
  item = await waitItem(
    (i) => reads(i, { icon: 'idle', title: 'Start recording' }) && i.visible === true,
    'the item back in the menu bar'
  )
  assert.equal(item.preferredPosition, 777, 'the item must come back with its saved position')
  pass(
    'S3',
    'Setting off and on',
    `showMenuBarItem false -> absent; true -> present and idle; saved ⌘-drag position kept (${domain})`
  )

  // ── S4: "Start recording" records (never the Clips buffer) ──
  const started = await smokeCommand('status-item-activate', { title: 'Start recording' })
  assert.equal(started.command, 'record', `"Start recording" ran ${JSON.stringify(started)}`)
  const recording = await waitStudio(
    (s) => s.phase === 'recording' && s.status?.replayOnly !== true,
    'the recording the menu bar started',
    30_000
  )
  item = await waitItem(
    (i) => reads(i, { icon: 'recording', title: 'Stop recording' }),
    'the item to read "Stop recording" in red'
  )
  assert.equal(primary(item).command, 'stop', '"Stop recording" runs Stop')
  assert.equal(item.accessibilityLabel, 'Videorc, Recording', 'no clock in the name')
  const recWords = (await readGpuiStatusBar(ui, smokeCommand)).words
  // The clock appears once the session's start reads, then ticks each second.
  const clocked = await waitItem(
    (i) => /^Recording \d[\d:]*$/.test(statusLine(i)?.title ?? ''),
    'the status line clock',
    10_000
  )
  const firstClock = statusLine(clocked).title
  assert.ok(
    firstClock.startsWith(recWords),
    `the status line "${firstClock}" must start with the status bar's "${recWords}"`
  )
  const ticked = await waitItem(
    (i) => statusLine(i)?.title !== firstClock && /^Recording /.test(statusLine(i)?.title ?? ''),
    'the status line clock to tick',
    5_000
  )
  pass(
    'S4',
    '"Start recording" from the menu bar',
    `idle -> ${recording.sessionStatus}; icon ${item.icon} (AppKit's image a template: ${item.template}); "${firstClock}" -> "${statusLine(ticked).title}"`
  )

  // ── S5: "Stop recording" stops it, and with the main window closed both
  // start and stop leave it closed (the point of the menu bar item) ──
  const mainHidden = async (label) => {
    const state = await smokeCommand('main-window-state')
    assert.equal(state?.visible, false, `${label} must leave the main window closed`)
  }
  await smokeCommand('os-integration-parity-seed', { closeMain: true })
  await until(
    () => smokeCommand('main-window-state'),
    (s) => s?.visible === false,
    'the main window closed before Stop recording'
  )
  // A menu left open over one recording's end and the next one's start: its
  // Stop was for the first, so the second keeps going.
  const firstSession = (await studioState()).status?.sessionId
  assert.ok(firstSession, 'the recording must have a session id')
  await smokeCommand('status-item-activate', { title: 'Stop recording', phase: 'open' })
  await smokeCommand('studio-stop')
  await waitItem(
    (i) => reads(i, { icon: 'idle', title: 'Start recording' }),
    'the item idle while its menu is open'
  )
  // The row under the pointer now starts one: the menu was opened to stop.
  await smokeCommand('status-item-activate', { title: 'Start recording', phase: 'pick' })
  for (let reads = 0; reads < 5; reads += 1) {
    const still = await studioState()
    assert.ok(idle(still), 'a menu opened on Stop recording must not start one')
    await new Promise((resolve) => setTimeout(resolve, 200))
  }
  // The only recording so far has just ended: it is the last one, though the
  // Studio's session still names it.
  await waitItem(
    (i) => entry(i, 'Show last recording')?.enabled === true,
    '"Show last recording" for the recording that just ended'
  )
  await smokeCommand('studio-record')
  await waitItem(
    (i) => reads(i, { icon: 'recording', title: 'Stop recording' }),
    'the next recording while the menu is open'
  )
  await smokeCommand('status-item-activate', { title: 'Stop recording', phase: 'pick' })
  // A stop would read "stopping" within a moment of the click.
  for (let reads = 0; reads < 10; reads += 1) {
    const still = await studioState()
    assert.equal(still.phase, 'recording', 'a Stop for an ended recording must not stop the next')
    assert.notEqual(still.status?.sessionId, firstSession, 'the next recording has its own id')
    await new Promise((resolve) => setTimeout(resolve, 200))
  }
  const stopped = await smokeCommand('status-item-activate', { title: 'Stop recording' })
  assert.equal(stopped.command, 'stop', `"Stop recording" ran ${JSON.stringify(stopped)}`)
  await waitStudio(idle, 'the recording the menu bar stopped', 30_000)
  item = await waitItem(
    (i) => reads(i, { icon: 'idle', title: 'Start recording' }),
    'the item idle again'
  )
  await mainHidden('"Stop recording"')
  const restarted = await smokeCommand('status-item-activate', { title: 'Start recording' })
  assert.equal(restarted.command, 'record', `"Start recording" ran ${JSON.stringify(restarted)}`)
  await waitStudio(
    (s) => s.phase === 'recording' && s.status?.replayOnly !== true,
    'a recording started with the main window closed',
    30_000
  )
  await waitItem(
    (i) => reads(i, { icon: 'recording', title: 'Stop recording' }),
    'the item red with the main window closed'
  )
  await mainHidden('"Start recording"')
  await smokeCommand('status-item-activate', { title: 'Stop recording' })
  await waitStudio(idle, 'the second recording stopped', 30_000)
  item = await waitItem(
    (i) => reads(i, { icon: 'idle', title: 'Start recording' }),
    'the item idle after the second recording'
  )
  await mainHidden('the second "Stop recording"')
  pass(
    'S5',
    '"Stop recording" from the menu bar',
    `recording -> idle; "${statusLine(item).title}"; a menu left open never stopped the next recording; start and stop with the main window closed left it closed`
  )

  // ── S9: the quick actions and the doors (W62), the main window still
  // closed. Test sources only: the synthetic microphone, and the profile's own
  // scenes, which show the test pattern. "Show last recording" is read, never
  // clicked: it would open Finder. ──
  const row = (title) => (i) => entry(i, title)
  const activate = (title, phase) =>
    smokeCommand('status-item-activate', { title, ...(phase ? { phase } : {}) })
  await smokeCommand('select-microphone-device', {
    microphoneId: 'microphone:coreaudio:4294967295'
  })
  const fullMenu = [
    ['Start recording', 'record'],
    ['Hide screen', 'hideScreen'],
    ['Mute microphone', 'muteMicrophone'],
    ['Switch scene', MENU_SCENES],
    ['Open Videorc', 'openVideorc'],
    ['Open Notes', 'openNotes'],
    ['Open Stream Manager', 'openStreamManager'],
    ['Show last recording', 'showLastRecording'],
    ['Quit Videorc', 'quit']
  ]
  item = await expectMenu(fullMenu, 'the menu, with Clips off (no "Save clip")')

  // Mute, then unmute: the tick follows, from the menu and from elsewhere.
  assert.equal((await activate('Mute microphone')).command, 'muteMicrophone')
  await waitItem((i) => row('Mute microphone')(i)?.checked === true, 'the tick while muted')
  assert.equal((await studioState()).microphoneMuted, true, 'the Studio must be muted')
  await smokeCommand('studio-capture-configure', { config: { audio: { microphoneMuted: false } } })
  await waitItem((i) => row('Mute microphone')(i)?.checked === false, 'the tick gone from outside')

  // Hide, then a menu left open over a hide made since: Show ends only the
  // hide it opened on.
  assert.equal((await activate('Hide screen')).command, 'hideScreen')
  await waitItem((i) => row('Show screen')(i), '"Show screen" once hidden')
  await activate('Show screen', 'open')
  await smokeCommand('studio-screen-privacy', { hidden: false })
  const again = await smokeCommand('studio-screen-privacy', { hidden: true })
  assert.equal(again?.hidden, true, 'hidden again under the open menu')
  await activate('Show screen', 'pick')
  await sleep(700)
  assert.ok(row('Show screen')(await itemState()), 'a later hide must survive an older menu')
  await activate('Show screen')
  await waitItem((i) => row('Hide screen')(i), '"Hide screen" once shown')
  // Opened on Hide screen, hidden elsewhere meanwhile: the row holds still.
  await activate('Hide screen', 'open')
  await smokeCommand('studio-screen-privacy', { hidden: true })
  await sleep(500)
  assert.ok(row('Hide screen')(await itemState()), 'an open menu keeps "Hide screen"')
  await activate('Hide screen', 'pick')
  await waitItem((i) => row('Show screen')(i), 'the closed menu to say "Show screen"')
  await activate('Show screen')
  await waitItem((i) => row('Hide screen')(i), '"Hide screen" at the end')

  // The scenes, and the tick.
  const scenes = (i) => row('Switch scene')(i)?.entries ?? []
  const stored = (await smokeCommand('studio-scenes-state')).scenes.map((scene) => scene.name)
  assert.deepEqual(
    scenes(await itemState()).map((scene) => scene.title),
    stored,
    "the scenes, in the Studio's order"
  )
  assert.equal((await activate('Menu two')).command, 'switchScene')
  await waitItem(
    (i) => scenes(i).find((scene) => scene.title === 'Menu two')?.checked === true,
    'the tick on the scene the menu chose'
  )
  const onStream = (await smokeCommand('studio-scenes-state')).onStreamId
  assert.equal(onStream, 'menu-scene-2', 'the Studio must be on the scene the menu chose')
  await testSourcesOnly('going on after the scene switch')
  await mainHidden('the quick actions')

  // Each window comes to the front with the app, and only it: with the main
  // window closed, from the Dock, and with the main window open.
  const windowNamed = (i, title) => i?.app?.windows?.find((w) => w.title === title)
  const inFront = (i, title) => {
    const window = windowNamed(i, title)
    return i?.app?.active === true && window?.key && window.visible && !window.minimized
  }
  for (const [title, name] of [
    ['Open Notes', 'Notes'],
    ['Open Stream Manager', 'Stream Manager']
  ]) {
    await activate(title)
    await waitItem((i) => inFront(i, name), `"${title}" to bring ${name} to the front`)
    await sleep(500)
    await mainHidden(`"${title}"`)

    await smokeCommand('app-menu-activate', { path: ['Window', 'Minimize'] })
    await waitItem((i) => windowNamed(i, name)?.minimized === true, `${name} in the Dock`)
    await activate(title)
    await waitItem((i) => inFront(i, name), `"${title}" to bring ${name} back from the Dock`)
    await sleep(500)
    await mainHidden(`"${title}" from the Dock`)

    // The main window open: the window asked for comes over it. Whether the main
    // one stays behind another app is a check by hand: it was just raised here.
    // Read by the windows' order: "Open Videorc" may leave the keyboard in the
    // window that had it.
    const order = (i, window) => i.app.order.indexOf(window?.number)
    const mainOf = (i) => i?.app?.windows?.find((w) => w.visible && w.title.endsWith('Videorc'))
    const inFrontOf = (i, front, behind) => {
      const [at, below] = [order(i, front), order(i, behind)]
      return at >= 0 && below >= 0 && at < below
    }
    await activate('Open Videorc')
    await waitItem(
      (i) => i?.app?.active === true && inFrontOf(i, mainOf(i), windowNamed(i, name)),
      `the main window in front of ${name}`
    )
    await activate(title)
    await waitItem(
      (i) => inFront(i, name) && inFrontOf(i, windowNamed(i, name), mainOf(i)),
      `"${title}" to bring ${name} in front of the main window`
    )
    await smokeCommand('os-integration-parity-seed', { closeMain: true })
    await until(
      () => smokeCommand('main-window-state'),
      (s) => s?.visible === false,
      'the main window closed again'
    )
  }
  await smokeCommand('notes-window-close')
  await holdForEyes(
    'idle: the menu, a recording from it, the windows, the keyboard and VoiceOver',
    () => testSourcesOnly('going on: end of the hold')
  )
  await waitStudio(idle, 'idle again before the next step')
  pass(
    'S9',
    'Quick actions and doors',
    `${fullMenu.map(([title]) => title).join(' · ')}; tick, hide and show, scenes and both windows, with the main window closed throughout`
  )

  // ── S6: on air, "End livestream" asks and never ends it silently ──
  // P1528's seed: a local session reading live, with no RTMP and no destination.
  await smokeCommand('os-integration-parity-seed', { liveSessionStopTest: true })
  try {
    await waitStudio((s) => s.phase === 'live', 'the seeded live session')
    // The question lives in the main window: close it first, so the step proves
    // the menu bar brings it forward rather than finding it already shown.
    await smokeCommand('os-integration-parity-seed', { closeMain: true })
    await until(
      () => smokeCommand('main-window-state'),
      (s) => s?.visible === false,
      'the main window closed before End livestream'
    )
    item = await waitItem(
      (i) => reads(i, { icon: 'onAir', title: 'End livestream' }),
      'the item to read "End livestream" on air'
    )
    assert.ok(
      statusLine(item).title.startsWith('On air'),
      `the status line "${statusLine(item).title}" must say On air`
    )
    assert.equal(item.accessibilityLabel, 'Videorc, On air')
    await holdForEyes(
      'on air (a seeded session, nothing is sent): the menu, without ending it',
      () => testSourcesOnly('going on: end of the hold')
    )
    const ended = await smokeCommand('status-item-activate', { title: 'End livestream' })
    assert.equal(ended.command, 'stop', `"End livestream" ran ${JSON.stringify(ended)}`)
    await until(
      () => smokeCommand('main-window-state'),
      (s) => s?.visible === true,
      'the main window forward for the question'
    )
    await ui.waitFor({ name: 'End livestream?', role: 'dialog' }, { timeoutMs: 10_000 })
    const asking = await studioState()
    assert.equal(asking.phase, 'live', 'the livestream must still run while the question waits')
    assert.equal(asking.stopPending, false, 'no stop may be sent before the answer')
    await ui.click({ name: 'Keep streaming', role: 'button' })
    await ui.waitForGone({ name: 'End livestream?', role: 'dialog' }, { timeoutMs: 10_000 })
    await sleep(500)
    const kept = await studioState()
    assert.equal(kept.phase, 'live', '"Keep streaming" must leave the livestream running')
    pass(
      'S6',
      '"End livestream" from the menu bar asks first',
      'closed main window came forward with "End livestream?"; Keep streaming left it live'
    )
  } finally {
    await smokeCommand('os-integration-parity-seed', { liveSessionStopTest: false })
  }
  await waitStudio(idle, 'idle after the seeded livestream')
  await waitItem((i) => reads(i, { icon: 'idle', title: 'Start recording' }), 'the item idle')

  // ── S7: "Open Videorc" brings a closed main window back ──
  await smokeCommand('os-integration-parity-seed', { closeMain: true })
  await until(
    () => smokeCommand('main-window-state'),
    (s) => s?.visible === false,
    'the main window closed'
  )
  const opened = await smokeCommand('status-item-activate', { title: 'Open Videorc' })
  assert.equal(opened.command, 'openVideorc', `"Open Videorc" ran ${JSON.stringify(opened)}`)
  await until(
    () => smokeCommand('main-window-state'),
    (s) => s?.visible === true,
    'the main window back from the menu bar'
  )
  pass('S7', '"Open Videorc" from the menu bar', 'closed main window -> visible')

  // ── S8: "Quit Videorc" quits (idle, so nothing to ask) ──
  const child = app.process
  ownedAfterQuit = child?.pid ? descendants(child.pid) : []
  try {
    const quit = await smokeCommand('status-item-activate', { title: 'Quit Videorc' }, 10_000)
    assert.equal(quit.command, 'quit', `"Quit Videorc" ran ${JSON.stringify(quit)}`)
  } catch (error) {
    // The app may close its server before the answer leaves; the exit below is the proof.
    if (!/socket hang up|ECONNRESET|ECONNREFUSED|timed out/.test(String(error?.message))) {
      throw error
    }
  }
  assert.ok(await waitForExit(child, 20_000), '"Quit Videorc" must quit the app')
  // A crash also ends the process and drops the answer: only a clean exit passes.
  assert.equal(child?.signalCode ?? null, null, `the app died of ${child?.signalCode}`)
  assert.equal(child?.exitCode, 0, `the app exited with code ${child?.exitCode}`)
  // The process ending takes the item away without forgetting where it was
  // ⌘-dragged (plan 265 D7): read once the app is gone.
  const afterQuit = readDefault(domain, positionKey)
  assert.equal(afterQuit, '777', `Quit must keep the ⌘-drag position; it reads ${afterQuit}`)
  pass(
    'S8',
    '"Quit Videorc" from the menu bar',
    `app exited cleanly (code ${child?.exitCode}); ⌘-drag position kept across the quit`
  )
  app = null

  assert.deepEqual(fatalLines, [], 'the app logged a panic or a fatal error')
  checksPassed = true
} finally {
  // The run passes only once the owner's ⌘-drag position reads as before.
  const restoreProblem = await cleanup()
  if (restoreProblem) {
    console.error(`FAIL ${restoreProblem}`)
    process.exitCode = 1
  } else if (checksPassed) {
    if (values.out) {
      mkdirSync(values.out, { recursive: true })
      writeFileSync(
        join(values.out, 'status-item-checks.json'),
        JSON.stringify({ passed: results.length, failed: 0, checks: results }, null, 2)
      )
    }
    console.log(`\nALL ${results.length}/${results.length} MENU BAR ITEM CHECKS PASSED`)
  }
}
