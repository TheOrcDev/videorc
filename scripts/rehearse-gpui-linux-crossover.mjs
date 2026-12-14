#!/usr/bin/env node
// Plan 260 S5.0-X-LINUX: the Linux crossover, rehearsed with local files.
//
// Linux has no update feed (plan 257 S19 is unbuilt; Electron and the GPUI
// app only show "a newer version is available"), so the crossover is the
// documented manual path: the streamer downloads the GPUI AppImage, runs it,
// and deletes the Electron one. This script plays that streamer in a
// throwaway home and proves what carries over:
//
//   Library    0. the Electron AppImage's own backend (extracted, run headless
//                 on the default paths) imports a short clip, so Electron's
//                 Library holds a recording before its first run;
//   Electron   1. installs the Electron AppImage (a packaged test build,
//                 `pnpm --filter @videorc/desktop package:linux:test-hooks`,
//                 so it opens a DevTools port) under ~/Applications and runs
//                 it on the real default paths (no profile override);
//              2. finishes first-run setup (Skip), saves a scene, picks the
//                 light theme, renames a sound and turns Remote control on,
//                 as a person does in Settings, through the renderer's own
//                 backend connection; pairs a fake Stream Deck from the
//                 discovery file, reads what it sees (saved scenes, banners,
//                 sounds, takeovers, the saved Output and Destinations
//                 switches) and presses the saved scene;
//              3. quits (SIGTERM to its own process group, Electron's quit).
//   GPUI       4. the GPUI AppImage is "downloaded" to ~/Downloads, the
//                 Electron AppImage deleted, and the GPUI one run with no
//                 argument, on the same default paths;
//              5. the GPUI app's backend reopens Remote control with the SAME
//                 pairing token (the Stream Deck keeps working), the GPUI app
//                 publishes the same saved scenes, banners, sounds, takeovers
//                 and switches (same random ids: no fresh profile can match
//                 them), answers the same Stream Deck press as Electron did
//                 (both refuse it in a lab with no camera or screen), keeps
//                 the light theme and opens without first-run setup;
//              6. the managed `videorc.desktop` now runs the GPUI AppImage,
//                 `videorc://` stays Videorc's, and a link run through that
//                 entry reaches the running GPUI app;
//              7. quits; the GPUI AppImage's backend still lists Electron's
//                 recording (the same row, once, with its file), and Electron
//                 listed it too, in step 2.
//   Rollback   8. (--rollback) Electron, run again on the same data, sees the
//                 same remote surface (the last Electron build stays
//                 downloadable for one release cycle).
//
//   node scripts/rehearse-gpui-linux-crossover.mjs --electron <AppImage>
//        --gpui <AppImage> --home <new empty dir> --out <evidence dir>
//        [--rollback] [--timeout-ms N]
//
// Plan 262 C8 (--unmigrated-0371): public Linux Alpha users are on Electron
// 0.37.1-alpha.1 (commit 3aeaf6516, before S1.4), where UI settings live only
// in Chromium's LevelDB localStorage and `localStorageMigrated` is false.
// This mode seeds a synthetic 0.37.1-alpha.1 profile (from
// `scripts/fixtures/gpui-linux-crossover-0371/`) directly into `--home` and
// proves the GPUI AppImage imports every key, marks `localStorageMigrated`
// true, lifts the in-memory settings hold (a post-import write persists to
// SQLite), leaves LevelDB untouched on disk, and launches cleanly a second
// time without re-running the import:
//
//   node scripts/rehearse-gpui-linux-crossover.mjs --unmigrated-0371
//        --gpui <AppImage> --home <new empty dir> --out <evidence dir>
//        [--timeout-ms N]
//
// Run it inside a headless lab (`pnpm lab:linux-headless`, or Warchief's
// `videorc-lab`): it opens windows, and window shots come from `swaymsg` and
// `grim` when they are on PATH. It refuses to start unless it is provably in
// a lab (`labDisplayProblem`: LAB_DIR, the runtime dir and the display all
// the lab's, and for X11 the lab's own network namespace; never a desktop
// session's Wayland socket or X server), and
// refuses a --home that is (or holds) your own home. Without /dev/fuse (a lab), the AppImages run with
// APPIMAGE_EXTRACT_AND_RUN=1. Nothing is uploaded; nothing goes live.

import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { createHash, randomUUID } from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

import {
  expectedMigratedEntries,
  loadUnmigrated0371Profile,
  writeUnmigrated0371LevelDb
} from './fixtures/gpui-linux-crossover-0371/generate.mjs'
import {
  crossoverEnv,
  desktopEntryExecProgram,
  electron0371DesktopEntry,
  electron0371Mimeapps,
  firstRunSkippedEntries,
  labDisplayProblem,
  levelDbUntouchedProblems,
  LIGHT_THEME_MIN_LUMA,
  librarySavingScene,
  migrationLogProblems,
  mimeappsDefault,
  parseCrossoverArgs,
  ppmMeanLuma,
  remoteSnapshot,
  remoteSnapshotProblems,
  seededRecording,
  settingsJournalProblems,
  throwawayHomeProblem,
  unixSocketPaths,
  unmigratedImportProblems,
  windowMatchesEntry
} from './lib/gpui-linux-crossover.mjs'
import {
  connectRemote,
  remoteRequest,
  waitForRemoteDescribe,
  waitForRemoteEvent
} from './lib/remote-control-client.mjs'
import { startBackend } from './lib/backend-process.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const TAG = '[crossover]'
/** The recording put in Electron's Library before its first run (an import names it by its file). */
const SEEDED_RECORDING = 'crossover-electron-recording'
let seededRecordingId = null
const MIN_SHOT = { width: 1650, height: 962 }
const DEBUG_PORT = 9339
const RENAMED_SOUND = 'Crossover sound'
const SAVED_SCENE = 'Crossover scene'
let savedSceneId = null
let electronShotLuma = null

const options = parseCrossoverArgs(process.argv.slice(2), (value) => path.resolve(value))
const timeoutMs = options.timeoutMs
const home = options.home
const out = options.out
const report = { startedAt: new Date().toISOString(), steps: [], screenshots: [], pass: false }

function save() {
  fs.writeFileSync(path.join(out, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)
}

function step(id, ok, detail = {}) {
  report.steps.push({ id, ok, ...detail })
  console.log(`${TAG} ${ok ? 'PASS' : 'FAIL'} ${id}${detail.note ? `: ${detail.note}` : ''}`)
  save()
  if (!ok) throw new Error(`${id} failed: ${detail.note ?? JSON.stringify(detail)}`)
}

function sha256(file) {
  return createHash('sha256').update(fs.readFileSync(file)).digest('hex')
}

function readText(file) {
  try {
    return fs.readFileSync(file, 'utf8')
  } catch {
    return null
  }
}

async function waitFor(label, probe, { within = timeoutMs, every = 250 } = {}) {
  const deadline = Date.now() + within
  let last = null
  for (;;) {
    try {
      last = await probe()
      if (last) return last
    } catch (error) {
      last = error
    }
    if (Date.now() > deadline) {
      throw new Error(
        `timed out waiting for ${label} (last: ${last?.message ?? JSON.stringify(last)})`
      )
    }
    await delay(every)
  }
}

// ------------------------------------------------------------------ apps

/** Every app this run started and has not stopped yet. */
const running = []
const baseEnv = crossoverEnv(home, process.env)
const extractAndRun = !fs.existsSync('/dev/fuse')
if (extractAndRun) baseEnv.APPIMAGE_EXTRACT_AND_RUN = '1'

/** Starts an AppImage in its own process group; its output goes to `<label>.log`. */
function startApp(label, appImage, args = [], extraEnv = {}) {
  const log = fs.openSync(path.join(out, `${label}.log`), 'a')
  const child = spawn(appImage, args, {
    cwd: home,
    env: { ...baseEnv, ...extraEnv },
    detached: true,
    stdio: ['ignore', log, log]
  })
  fs.closeSync(log)
  const exited = new Promise((resolveExit) =>
    child.once('exit', (code, signal) => resolveExit({ code, signal }))
  )
  console.log(`${TAG} started ${label} (pid ${child.pid}) ${appImage}`)
  const app = { label, child, pid: child.pid, exited }
  running.push(app)
  return app
}

/** Stops only what we started: SIGTERM to our child's own process group. */
async function stopApp(app, label = app.label) {
  const at = running.indexOf(app)
  if (at !== -1) running.splice(at, 1)
  try {
    process.kill(-app.pid, 'SIGTERM')
  } catch {
    // Already gone.
  }
  const result = await Promise.race([app.exited, delay(45_000).then(() => null)])
  if (!result) {
    try {
      process.kill(-app.pid, 'SIGKILL')
    } catch {
      // Already gone.
    }
    await app.exited
    return { label, clean: false }
  }
  // The group's other members (the backend, helpers) end with the app.
  await waitFor(`${label}'s process group to end`, () => !groupAlive(app.pid), { within: 30_000 })
  return { label, clean: true, ...result }
}

function groupAlive(pgid) {
  try {
    process.kill(-pgid, 0)
    return true
  } catch {
    return false
  }
}

/** Our child and everything under it, from /proc (never a name match). */
function descendants(root) {
  const parents = new Map()
  for (const entry of fs.readdirSync('/proc')) {
    if (!/^\d+$/.test(entry)) continue
    const stat = readText(`/proc/${entry}/stat`)
    if (!stat) continue
    const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ')
    parents.set(Number(entry), Number(fields[1]))
  }
  const found = new Set([root])
  let grew = true
  while (grew) {
    grew = false
    for (const [pid, ppid] of parents) {
      if (found.has(ppid) && !found.has(pid)) {
        found.add(pid)
        grew = true
      }
    }
  }
  return found
}

function hasTool(name) {
  return spawnSync('sh', ['-c', `command -v ${name}`], { stdio: 'ignore' }).status === 0
}

/** Every Sway window owned by `app`'s process tree, largest first. */
function appWindows(app) {
  if (!hasTool('swaymsg')) return []
  let tree
  try {
    tree = JSON.parse(execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' }))
  } catch {
    return []
  }
  const pids = descendants(app.pid)
  const windows = []
  const walk = (node) => {
    if (node.pid && pids.has(node.pid) && node.rect?.width > 0) windows.push(node)
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) walk(child)
  }
  walk(tree)
  windows.sort((a, b) => b.rect.width * b.rect.height - a.rect.width * a.rect.height)
  return windows.map((window) => ({
    id: window.id,
    rect: window.rect,
    appId: window.app_id ?? null,
    x11Class: window.window_properties?.class ?? null,
    title: window.name ?? null
  }))
}

/** The largest Sway window owned by `app`'s process tree, or null. */
function appWindow(app) {
  return appWindows(app).find((window) => window.rect.width > 300) ?? null
}

/** The most windows `app` shows over `within` ms (a Preview popping out). */
async function mostWindows(app, within = 6000) {
  let most = appWindows(app)
  const deadline = Date.now() + within
  while (Date.now() < deadline) {
    await delay(250)
    const now = appWindows(app)
    if (now.length > most.length) most = now
  }
  return most
}

async function shoot(label, app) {
  let window = appWindow(app)
  if (!window || !hasTool('grim')) {
    report.screenshots.push({ label, skipped: window ? 'no grim' : 'no sway window' })
    save()
    return null
  }
  // Fullscreen for the shot: Sway tiles a second window (the Preview) beside
  // the Studio, and a shot must be at least 1650x962.
  execFileSync('swaymsg', [`[con_id=${window.id}]`, 'fullscreen', 'enable'], { stdio: 'ignore' })
  await delay(1200)
  window = appWindow(app) ?? window
  const { x, y, width, height } = window.rect
  const file = path.join(out, `${label}.png`)
  const geometry = `${x},${y} ${width}x${height}`
  execFileSync('grim', ['-g', geometry, file])
  // The same pixels as PPM, measured and dropped: the window's brightness.
  const ppm = execFileSync('grim', ['-t', 'ppm', '-g', geometry, '-'], {
    maxBuffer: 64 * 1024 * 1024
  })
  const luma = Number(ppmMeanLuma(ppm).toFixed(3))
  report.screenshots.push({
    label,
    file,
    width,
    height,
    luma,
    appId: window.appId,
    x11Class: window.x11Class,
    big: width >= MIN_SHOT.width && height >= MIN_SHOT.height
  })
  save()
  execFileSync('swaymsg', [`[con_id=${window.id}]`, 'fullscreen', 'disable'], { stdio: 'ignore' })
  return { file, luma }
}

// ------------------------------------------------------------- the paths

const configDir = path.join(home, '.config')
const userData = path.join(configDir, 'Videorc')
const backendData = path.join(home, '.videorc')
const desktopFile = path.join(home, '.local/share/applications/videorc.desktop')
const mimeapps = path.join(configDir, 'mimeapps.list')
const previewPrefsFile = path.join(userData, 'preview-window.json')

function discoveryFile() {
  return path.join(backendData, 'remote-control.json')
}

function readDiscovery() {
  const text = readText(discoveryFile())
  return text ? JSON.parse(text) : null
}

function desktopState(label) {
  const entry = readText(desktopFile)
  const state = {
    label,
    entryProgram: desktopEntryExecProgram(entry),
    managed: /^X-Videorc-Managed=true$/m.test(entry ?? ''),
    defaultHandler: mimeappsDefault(readText(mimeapps), 'x-scheme-handler/videorc')
  }
  report[`desktop-${label}`] = state
  save()
  return state
}

/** Every file under the shared data roots, with sizes (no contents). */
function dataInventory(label) {
  const inventory = {}
  for (const rootDir of [userData, backendData]) {
    const walk = (dir) => {
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name)
        if (entry.isDirectory()) walk(full)
        else if (entry.isFile()) inventory[path.relative(home, full)] = fs.statSync(full).size
      }
    }
    if (fs.existsSync(rootDir)) walk(rootDir)
  }
  fs.writeFileSync(
    path.join(out, `inventory-${label}.json`),
    `${JSON.stringify(inventory, null, 2)}\n`
  )
  return inventory
}

// -------------------------------------------------------------- Library

/** `members` of `appImage`, extracted by its own runtime into `dir` (never run). */
function extractMembers(appImage, dir, members) {
  fs.mkdirSync(dir, { recursive: true })
  // The runtime reads APPIMAGE_EXTRACT_AND_RUN as set whatever its value.
  const env = { ...baseEnv }
  delete env.APPIMAGE_EXTRACT_AND_RUN
  for (const member of members) {
    const result = spawnSync(appImage, ['--appimage-extract', member], {
      cwd: dir,
      env,
      encoding: 'utf8'
    })
    if (result.status !== 0 || !fs.existsSync(path.join(dir, 'squashfs-root', member))) {
      throw new Error(
        `could not extract ${member} from ${appImage}: ${result.error?.message ?? (result.stderr.trim() || `exit ${result.status}`)}`
      )
    }
  }
  return path.join(dir, 'squashfs-root')
}

/** An AppImage's bundled backend, on the throwaway home's default paths, headless. */
async function withPackagedBackend(label, binary, use) {
  const backend = await startBackend({
    binary,
    env: { ...baseEnv, VIDEORC_USAGE_STATS: '0', VIDEORC_STREAM_REPORT_EMAIL: '0' },
    log: (line) => console.log(`${TAG} ${label}: ${line}`)
  })
  try {
    return await use(backend)
  } finally {
    await backend.stop()
  }
}

/**
 * A recording in Electron's Library from before the switch: the Electron
 * build's own backend imports a short clip (Library → Import, without the file
 * picker a lab can't answer), on the default paths its app uses.
 */
async function seedElectronLibrary() {
  const root = extractMembers(options.electron, path.join(out, 'electron-extract'), [
    'resources/videorc-backend',
    'resources/ffmpeg/bin/ffmpeg',
    'resources/ffmpeg/bin/ffprobe'
  ])
  const ffmpeg = path.join(root, 'resources/ffmpeg/bin/ffmpeg')
  const clip = path.join(out, 'fixtures', `${SEEDED_RECORDING}.mp4`)
  fs.mkdirSync(path.dirname(clip), { recursive: true })
  execFileSync(ffmpeg, [
    ...['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30'],
    ...['-f', 'lavfi', '-i', 'sine=frequency=440', '-t', '2'],
    ...['-c:v', 'mpeg4', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', clip]
  ])
  return withPackagedBackend(
    'electron-backend',
    path.join(root, 'resources/videorc-backend'),
    async (backend) => {
      const source = await backend.rpcMain('resource.capability.issue', {
        kind: 'input-file',
        path: clip
      })
      await backend.rpc(
        'sessions.import',
        { sourceCapability: source.capabilityId, ffmpegPath: ffmpeg },
        timeoutMs
      )
      const page = await backend.rpc('sessions.list', { limit: 200 })
      fs.writeFileSync(
        path.join(out, 'library-electron-backend.json'),
        `${JSON.stringify(page, null, 2)}\n`
      )
      return seededRecording(page, SEEDED_RECORDING, { fileExists: fs.existsSync })
    }
  )
}

// ------------------------------------------------------------- Electron

async function cdpPage(port) {
  const targets = await waitFor('the Electron DevTools port', async () => {
    const response = await fetch(`http://127.0.0.1:${port}/json/list`)
    const list = await response.json()
    return list.find((target) => target.type === 'page' && /index\.html/.test(target.url ?? ''))
      ? list
      : null
  })
  const target = targets.find((item) => item.type === 'page' && /index\.html/.test(item.url ?? ''))
  const ws = new WebSocket(target.webSocketDebuggerUrl)
  await new Promise((resolveOpen, rejectOpen) => {
    ws.addEventListener('open', resolveOpen, { once: true })
    ws.addEventListener('error', () => rejectOpen(new Error('CDP connect failed')), { once: true })
  })
  let nextId = 1
  const pending = new Map()
  ws.addEventListener('message', (event) => {
    const message = JSON.parse(event.data)
    if (message.id && pending.has(message.id)) {
      pending.get(message.id)(message)
      pending.delete(message.id)
    }
  })
  const call = (method, params = {}) =>
    new Promise((resolveCall, rejectCall) => {
      const id = nextId++
      const timer = setTimeout(() => rejectCall(new Error(`${method} timed out`)), timeoutMs)
      pending.set(id, (message) => {
        clearTimeout(timer)
        if (message.error) rejectCall(new Error(message.error.message))
        else resolveCall(message.result)
      })
      ws.send(JSON.stringify({ id, method, params }))
    })
  const evaluate = async (expression) => {
    const result = await call('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true
    })
    if (result.exceptionDetails) {
      throw new Error(result.exceptionDetails.exception?.description ?? 'evaluate failed')
    }
    return result.result.value
  }
  return { call, evaluate, close: () => ws.close() }
}

/** The renderer's own backend connection (`window.videorc.getBackendConnection`). */
async function electronBackend(cdp) {
  const connection = await waitFor('the renderer backend connection', () =>
    cdp.evaluate('window.videorc?.getBackendConnection?.() ?? null')
  )
  return connectBackend(connection, timeoutMs)
}

async function pairDeck(token, expectToken = null) {
  const discovery = await waitFor('the remote-control discovery file', () => {
    const found = readDiscovery()
    return found && (!expectToken || found.token === expectToken) ? found : null
  })
  const mode = fs.statSync(discoveryFile()).mode & 0o777
  const deck = await connectRemote(discovery.host, discovery.port, token ?? discovery.token, {
    timeoutMs
  })
  return { discovery, deck, mode }
}

/** A Stream Deck press and the app's answer (`remote.ack`). */
async function deckPress(deck, intent) {
  const sent = await remoteRequest(deck, 'remote.intent', intent, { timeoutMs })
  const intentId = sent.payload?.intentId
  const ack = await waitForRemoteEvent(
    deck,
    'remote.ack',
    (payload) => payload.intentId === intentId,
    {
      timeoutMs
    }
  )
  return {
    accepted: sent.payload?.accepted === true,
    ok: ack.ok === true,
    message: ack.message ?? null
  }
}

async function runElectron(label, { firstRun }) {
  const app = startApp(label, installedElectron, [], {
    VIDEORC_REMOTE_DEBUG_PORT: String(DEBUG_PORT)
  })
  const cdp = await cdpPage(DEBUG_PORT)
  const backend = await electronBackend(cdp)
  if (firstRun) {
    // The recording seeded before this first run, in Electron's own Library.
    const listed = seededRecording(
      await request(backend, timeoutMs, 'sessions.list', { limit: 200 }),
      SEEDED_RECORDING,
      { id: seededRecordingId, fileExists: fs.existsSync }
    )
    step('electron-library-lists-recording', listed.problem === null, {
      note: listed.problem ?? `${listed.row.id} ${listed.row.mp4Path ?? listed.row.outputPath}`
    })
    // A streamer who skipped first-run setup (lib/first-run.ts), then the
    // light theme, a starter sound renamed and Remote control on, as in
    // Settings and the soundboard. (A banner needs main's file picker.)
    // A scene saved in the Studio: a copy of the first one under a new id
    // and name, as `use-scenes.ts` writes the library (`videorc.scenes.v2`).
    // The renderer writes the default library once its scenes hook loads.
    const library = await waitFor(
      'the renderer to save its scene library',
      async () => {
        const stored = await request(backend, timeoutMs, 'ui.settings.get', {})
        const parsed = JSON.parse(stored?.entries?.['videorc.scenes.v2'] ?? 'null')
        return parsed?.scenes?.length > 0 ? parsed : null
      },
      { within: 60_000 }
    ).catch(() => null)
    step('electron-scene-library', Array.isArray(library?.scenes) && library.scenes.length > 0, {
      note: `${library?.scenes?.length ?? 0} saved scenes`
    })
    savedSceneId = `scene-${randomUUID()}`
    const savedScene = { ...library.scenes[0], id: savedSceneId, name: SAVED_SCENE }
    library.scenes.push(savedScene)
    await request(backend, timeoutMs, 'ui.settings.set', {
      put: {
        ...firstRunSkippedEntries(new Date().toISOString()),
        'videorc.scenes.v2': JSON.stringify(library)
      }
    })
    await cdp.call('Page.reload')
    await delay(2000)
    // The reloaded renderer can still send the library its journal held
    // (without the saved scene) after the put: read the store until the
    // saved scene is there on two reads in a row, a second apart, putting
    // it back on top of what the store holds whenever it is not.
    let keptReads = 0
    let putsBack = 0
    const kept = await waitFor(
      'the saved scene to stay in the store',
      async () => {
        const stored = await request(backend, timeoutMs, 'ui.settings.get', {})
        const check = librarySavingScene(
          stored?.entries?.['videorc.scenes.v2'],
          savedScene,
          library
        )
        if (check.kept) return ++keptReads >= 2
        keptReads = 0
        putsBack += 1
        await request(backend, timeoutMs, 'ui.settings.set', {
          put: { 'videorc.scenes.v2': check.text }
        })
        return false
      },
      { within: 30_000, every: 1000 }
    ).catch(() => false)
    step('electron-saved-scene-stored', kept === true, {
      note: `"${SAVED_SCENE}" in the store; put back ${putsBack} time(s) after the reload`
    })
    await request(backend, timeoutMs, 'ui.settings.set', { put: { 'videorc.theme': 'light' } })
    const sounds = await request(backend, timeoutMs, 'sounds.list')
    const list = Array.isArray(sounds) ? sounds : (sounds?.sounds ?? [])
    step('electron-has-sounds', Boolean(list[0]?.id), { note: `${list.length} sounds` })
    await request(backend, timeoutMs, 'sounds.update', { id: list[0].id, name: RENAMED_SOUND })
    const status = await request(backend, timeoutMs, 'remote.control.enable')
    step('electron-remote-control-on', status?.enabled === true && Boolean(status?.token), {
      note: `port ${status?.port}`
    })
  }
  const settings = await request(backend, timeoutMs, 'ui.settings.get', {})
  report[`${label}-ui-settings-keys`] = Object.keys(settings?.entries ?? {}).sort()
  const { discovery, deck, mode } = await pairDeck(null)
  const payload = await waitForRemoteDescribe(deck, { timeoutMs })
  const snapshot = remoteSnapshot(payload)
  fs.writeFileSync(path.join(out, `remote-${label}.json`), `${JSON.stringify(payload, null, 2)}\n`)
  // The control for the GPUI app's answer: the same press on Electron.
  const scenePress = savedSceneId
    ? await deckPress(deck, { kind: 'sceneApply', sceneId: savedSceneId })
    : null
  report[`${label}-deck-scene-apply`] = scenePress
  // Where Electron shows its Preview (main's state, what the Studio draws).
  const preview = await cdp.evaluate(
    'window.videorc.getPreviewWindowState().then((state) => ({ open: state.open, mode: state.mode }))'
  )
  report[`${label}-preview`] = preview
  await delay(1500)
  const shot = await shoot(`${label}-studio`, app)
  if (label === 'electron') electronShotLuma = shot?.luma ?? null
  report[`${label}-window`] = appWindow(app)
  deck.close()
  backend.close()
  cdp.close()
  return {
    app,
    snapshot,
    discovery,
    mode,
    scenePress,
    preview,
    theme: settings?.entries?.['videorc.theme'] ?? null
  }
}

// -------------------------------------------------- unmigrated 0.37.1 mode

function directoryHashes(dir) {
  const hashes = {}
  if (!fs.existsSync(dir)) return hashes
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (!entry.isFile()) continue
    hashes[entry.name] = sha256(path.join(dir, entry.name))
  }
  return hashes
}

/** Polls `remote.describe` until `predicate(payload)` holds (race-free). */
async function waitForRemoteState(deck, label, predicate) {
  return waitFor(
    label,
    async () => {
      const response = await remoteRequest(deck, 'remote.describe', undefined, { timeoutMs })
      const payload = response.payload
      return payload?.state && predicate(payload) ? payload : null
    },
    { within: 30_000, every: 250 }
  )
}

/**
 * Plan 262 C8: crossover from a synthetic pre-S1.4 Electron 0.37.1-alpha.1
 * profile (Chromium LevelDB localStorage on disk, `localStorageMigrated`
 * false and zero rows in backend `ui.settings`).
 */
async function runUnmigrated0371Crossover() {
  const profile = loadUnmigrated0371Profile()
  const expectedEntries = expectedMigratedEntries(profile)
  const expectedCount = Object.keys(expectedEntries).length
  const forbiddenKeys = [
    ...(profile.walDeleteKeys ?? []),
    ...Object.keys(profile.ignoredFileOriginEntries ?? {})
  ]
  const leveldbDir = path.join(userData, 'Local Storage', 'leveldb')
  const journalFile = path.join(userData, 'ui-settings-journal.json')
  const previousElectronPath = path.join(
    home,
    'Applications',
    `Videorc-${profile.releaseVersion}-linux-x64.AppImage`
  )

  // 0. Seed synthetic 0.37.1-alpha.1 LevelDB + Electron-era desktop entry +
  //    mode-less preview-window.json (as Electron 0.37.1 leaves behind).
  writeUnmigrated0371LevelDb(leveldbDir, { profile, includeLockFile: true })
  fs.writeFileSync(previewPrefsFile, `${JSON.stringify({ open: true })}\n`)
  fs.writeFileSync(desktopFile, electron0371DesktopEntry(previousElectronPath))
  fs.writeFileSync(mimeapps, electron0371Mimeapps())
  const leveldbBefore = directoryHashes(leveldbDir)
  report['unmigrated-profile'] = {
    sourceCommit: profile.sourceCommit,
    releaseVersion: profile.releaseVersion,
    expectedKeyCount: expectedCount,
    customScene: profile.customScene,
    leveldbFiles: Object.keys(leveldbBefore).sort()
  }
  save()
  step('seed-0371-leveldb', Object.keys(leveldbBefore).length === 5, {
    note: `${expectedCount} synthetic ${profile.releaseVersion} keys in ${leveldbDir}`
  })

  // 1. Seed pre-crossover backend state (Library clip, renamed sound, Remote
  //    control enabled) while proving `ui.settings` starts empty and
  //    `localStorageMigrated` is false.
  const gpuiRoot = extractMembers(options.gpui, path.join(out, 'gpui-extract'), [
    'videorc-backend',
    'resources/ffmpeg/bin/ffmpeg',
    'resources/ffmpeg/bin/ffprobe'
  ])
  const gpuiBackendBinary = path.join(gpuiRoot, 'videorc-backend')
  const ffmpeg = path.join(gpuiRoot, 'resources/ffmpeg/bin/ffmpeg')
  const clip = path.join(out, 'fixtures', `${SEEDED_RECORDING}.mp4`)
  const soundClip = path.join(out, 'fixtures', 'crossover-sound.wav')
  fs.mkdirSync(path.dirname(clip), { recursive: true })
  execFileSync(ffmpeg, [
    ...['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30'],
    ...['-f', 'lavfi', '-i', 'sine=frequency=440', '-t', '2'],
    ...['-c:v', 'mpeg4', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', clip]
  ])
  execFileSync(ffmpeg, [
    ...['-v', 'error', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=1'],
    ...['-ar', '48000', '-ac', '2', soundClip]
  ])

  const seeded = await withPackagedBackend(
    'seed-0371-backend',
    gpuiBackendBinary,
    async (backend) => {
      const initialSettings = await backend.rpc('ui.settings.get', {})
      const source = await backend.rpcMain('resource.capability.issue', {
        kind: 'input-file',
        path: clip
      })
      await backend.rpc(
        'sessions.import',
        { sourceCapability: source.capabilityId, ffmpegPath: ffmpeg },
        timeoutMs
      )
      const page = await backend.rpc('sessions.list', { limit: 200 })
      const recording = seededRecording(page, SEEDED_RECORDING, { fileExists: fs.existsSync })
      const soundSource = await backend.rpcMain('resource.capability.issue', {
        kind: 'input-file',
        path: soundClip
      })
      await backend.rpc('sounds.import', { sourceCapability: soundSource.capabilityId }, timeoutMs)
      await backend.rpc('sounds.settings', { startersSeeded: true })
      const sounds = await backend.rpc('sounds.list')
      const list = Array.isArray(sounds) ? sounds : (sounds?.sounds ?? [])
      if (list[0]?.id) {
        await backend.rpc('sounds.update', { id: list[0].id, name: RENAMED_SOUND })
      }
      const remoteStatus = await backend.rpc('remote.control.enable')
      const afterSeedSettings = await backend.rpc('ui.settings.get', {})
      fs.writeFileSync(
        path.join(out, 'ui-settings-before-gpui.json'),
        `${JSON.stringify(afterSeedSettings, null, 2)}\n`
      )
      return {
        initialSettings,
        afterSeedSettings,
        recording,
        soundCount: list.length,
        token: remoteStatus?.token ?? null,
        port: remoteStatus?.port ?? null
      }
    }
  )
  seededRecordingId = seeded.recording.row?.id ?? null
  step(
    'seed-0371-unmigrated-store',
    seeded.initialSettings?.localStorageMigrated === false &&
      Object.keys(seeded.initialSettings?.entries ?? {}).length === 0 &&
      seeded.afterSeedSettings?.localStorageMigrated === false &&
      Object.keys(seeded.afterSeedSettings?.entries ?? {}).length === 0,
    {
      note: `localStorageMigrated=${seeded.afterSeedSettings?.localStorageMigrated}, entries=${Object.keys(seeded.afterSeedSettings?.entries ?? {}).length}`
    }
  )
  step('seed-0371-library-recording', seeded.recording.problem === null, {
    note:
      seeded.recording.problem ??
      `${seeded.recording.row.id} ${seeded.recording.row.mp4Path ?? seeded.recording.row.outputPath}`
  })
  step('seed-0371-remote-control', Boolean(seeded.token) && seeded.soundCount > 0, {
    note: `port ${seeded.port}, ${seeded.soundCount} sounds`
  })
  const before = dataInventory('before-gpui')

  // 2. First GPUI launch: must import LevelDB settings, mark migrated, lift
  //    the in-memory hold, and persist a new write (`micMute`) to SQLite.
  const downloaded = path.join(home, 'Downloads', path.basename(options.gpui))
  fs.copyFileSync(options.gpui, downloaded)
  fs.chmodSync(downloaded, 0o755)
  const gpuiFirst = startApp('gpui', downloaded)

  const gpuiPair1 = await pairDeck(seeded.token, seeded.token)
  step('gpui-same-pairing-token', gpuiPair1.discovery.token === seeded.token, {
    note: `port ${seeded.port} -> ${gpuiPair1.discovery.port}`
  })
  step('gpui-discovery-owner-only', gpuiPair1.mode === 0o600)
  const gpuiPayload1 = await waitForRemoteDescribe(gpuiPair1.deck, { timeoutMs })
  fs.writeFileSync(
    path.join(out, 'remote-gpui-first.json'),
    `${JSON.stringify(gpuiPayload1, null, 2)}\n`
  )
  const gpuiSnapshot1 = remoteSnapshot(gpuiPayload1)
  step(
    'gpui-imported-custom-scene',
    gpuiSnapshot1.savedScenes.some(
      (scene) => scene.id === profile.customScene.id && scene.name === profile.customScene.name
    ),
    { note: gpuiSnapshot1.savedScenes.map((scene) => `${scene.name} (${scene.id})`).join(', ') }
  )
  step(
    'gpui-imported-capture-switches',
    gpuiSnapshot1.recordEnabled === true &&
      gpuiSnapshot1.streamEnabled === false &&
      gpuiSnapshot1.micMuted === false,
    {
      note: `recordEnabled=${gpuiSnapshot1.recordEnabled}, streamEnabled=${gpuiSnapshot1.streamEnabled}, micMuted=${gpuiSnapshot1.micMuted}`
    }
  )
  step(
    'gpui-renamed-sound',
    gpuiSnapshot1.sounds.some((sound) => sound.name === RENAMED_SOUND),
    { note: gpuiSnapshot1.sounds.map((sound) => sound.name).join(', ') }
  )

  const gpuiWindows1 = await mostWindows(gpuiFirst)
  const gpuiPrefsText = readText(previewPrefsFile)
  report['preview-prefs-after-gpui'] = gpuiPrefsText
  report['gpui-windows'] = gpuiWindows1
  const gpuiPrefs = JSON.parse(gpuiPrefsText ?? 'null')
  step(
    'preview-docked-after-crossover',
    gpuiPrefs?.mode === 'docked' && gpuiPrefs?.gpuiAdopted === true && gpuiWindows1.length === 1,
    {
      note: `GPUI ${gpuiPrefsText}, ${gpuiWindows1.length} window(s)`
    }
  )

  await delay(1500)
  const gpuiShot1 = await shoot('gpui-first-studio', gpuiFirst)
  report['gpui-window'] = appWindow(gpuiFirst)
  if (gpuiShot1) {
    step('gpui-imported-light-theme', gpuiShot1.luma >= LIGHT_THEME_MIN_LUMA, {
      note: `GPUI launch 1 brightness ${gpuiShot1.luma} (light from ${LIGHT_THEME_MIN_LUMA})`
    })
  }
  step('gpui-studio-title', /Studio/.test(report['gpui-window']?.title ?? ''), {
    note: `window title "${report['gpui-window']?.title}", app_id ${report['gpui-window']?.appId}`
  })

  // Trigger a real settings write after import (`micMute` -> videorc.captureConfig).
  // If writes were still held in memory, SQLite after quit would still say false.
  const mutePress = await deckPress(gpuiPair1.deck, { kind: 'micMute' })
  report['gpui-first-mic-mute'] = mutePress
  step('gpui-first-post-import-write-acked', mutePress.accepted && mutePress.ok, {
    note: JSON.stringify(mutePress)
  })
  const mutedState = await waitForRemoteState(
    gpuiPair1.deck,
    'micMuted=true after post-import micMute',
    (payload) => payload.state.micMuted === true
  )
  step('gpui-first-post-import-write-applied', mutedState.state.micMuted === true)

  // Desktop entry and videorc:// handoff.
  const gpuiDesktop = await waitFor(
    'the GPUI app to register videorc://',
    () => {
      const state = desktopState('gpui')
      return state.entryProgram === downloaded ? state : null
    },
    { within: 30_000 }
  ).catch(() => desktopState('gpui'))
  step('gpui-desktop-entry-moved', gpuiDesktop.entryProgram === downloaded && gpuiDesktop.managed, {
    note: `${previousElectronPath} -> ${gpuiDesktop.entryProgram}`
  })
  step('gpui-link-handler', gpuiDesktop.defaultHandler === 'videorc.desktop', {
    note: gpuiDesktop.defaultHandler
  })
  const entryNow = readText(desktopFile)
  step('gpui-window-matches-launcher', windowMatchesEntry(report['gpui-window'], entryNow), {
    note: `window ${report['gpui-window']?.appId ?? report['gpui-window']?.x11Class}`
  })
  const link = startApp('gpui-link', gpuiDesktop.entryProgram, ['videorc://buddy'])
  const linkExit = await Promise.race([link.exited, delay(60_000).then(() => null)])
  if (!linkExit) await stopApp(link)
  step('gpui-link-reaches-the-app', linkExit?.code === 0, {
    note: `second launch with videorc://buddy exited ${JSON.stringify(linkExit)}`
  })
  gpuiPair1.deck.close()

  const gpuiFirstStop = await stopApp(gpuiFirst)
  step('gpui-first-quit', gpuiFirstStop.clean, { note: JSON.stringify(gpuiFirstStop) })

  // 3. Post-launch #1 verification: LevelDB untouched, logs clean, journal
  //    empty, SQLite marked migrated with every imported key AND micMuted=true.
  const leveldbAfterFirst = directoryHashes(leveldbDir)
  const leveldbProblems1 = levelDbUntouchedProblems(leveldbBefore, leveldbAfterFirst)
  step('gpui-first-leveldb-read-only', leveldbProblems1.length === 0, {
    note: leveldbProblems1.join('; ') || `${Object.keys(leveldbAfterFirst).length} files unchanged`
  })
  const logProblems1 = migrationLogProblems(readText(path.join(out, 'gpui.log')), {
    expectImported: true,
    expectedCount
  })
  step('gpui-first-migration-log-clean', logProblems1.length === 0, {
    note: logProblems1.join('; ') || `carried over ${expectedCount} of ${expectedCount}, no hold`
  })
  const journalProblems1 = settingsJournalProblems(readText(journalFile))
  step('gpui-first-no-held-journal-writes', journalProblems1.length === 0, {
    note: journalProblems1.join('; ') || 'journal empty/absent'
  })

  const afterFirst = await withPackagedBackend(
    'gpui-backend-after-first',
    gpuiBackendBinary,
    async (backend) => {
      const settingsSnapshot = await backend.rpc('ui.settings.get', {})
      fs.writeFileSync(
        path.join(out, 'ui-settings-after-first.json'),
        `${JSON.stringify(settingsSnapshot, null, 2)}\n`
      )
      const page = await backend.rpc('sessions.list', { limit: 200 })
      fs.writeFileSync(
        path.join(out, 'library-gpui-backend.json'),
        `${JSON.stringify(page, null, 2)}\n`
      )
      return {
        settingsSnapshot,
        recording: seededRecording(page, SEEDED_RECORDING, {
          id: seededRecordingId,
          fileExists: fs.existsSync
        })
      }
    }
  )
  step(
    'gpui-first-local-storage-migrated-true',
    afterFirst.settingsSnapshot?.localStorageMigrated === true,
    {
      note: `localStorageMigrated=${afterFirst.settingsSnapshot?.localStorageMigrated}, revision=${afterFirst.settingsSnapshot?.revision}`
    }
  )
  const importProblems1 = unmigratedImportProblems({
    snapshot: afterFirst.settingsSnapshot,
    expectedEntries,
    forbiddenKeys,
    expectedMicMuted: true,
    customScene: profile.customScene
  })
  step('gpui-first-settings-imported-and-write-persisted', importProblems1.length === 0, {
    note:
      importProblems1.join('; ') ||
      `${expectedCount} keys imported, forbidden keys absent, micMuted=true persisted in SQLite`
  })
  step('gpui-library-kept-recording', afterFirst.recording.problem === null, {
    note:
      afterFirst.recording.problem ?? `${afterFirst.recording.row.id}, listed once, file on disk`
  })

  const after1 = dataInventory('after-gpui-first')
  const kept = Object.keys(before).filter((file) => !(file in after1))
  step('gpui-kept-electron-files', kept.length === 0, {
    note: kept.length ? `gone: ${kept.join(', ')}` : `${Object.keys(before).length} files kept`
  })

  // 4. Second GPUI launch on the same profile (LevelDB still on disk): must
  //    skip the import, keep every setting and launch #1's micMuted=true write,
  //    and persist a new write (`micUnmute`) cleanly.
  const gpuiSecond = startApp('gpui-second', downloaded)
  const gpuiPair2 = await pairDeck(seeded.token, seeded.token)
  step('gpui-second-same-pairing-token', gpuiPair2.discovery.token === seeded.token)
  const gpuiPayload2 = await waitForRemoteDescribe(gpuiPair2.deck, { timeoutMs })
  fs.writeFileSync(
    path.join(out, 'remote-gpui-second.json'),
    `${JSON.stringify(gpuiPayload2, null, 2)}\n`
  )
  const gpuiSnapshot2 = remoteSnapshot(gpuiPayload2)
  const secondSurfaceProblems = remoteSnapshotProblems(gpuiSnapshot1, gpuiSnapshot2)
  step('gpui-second-same-remote-surface', secondSurfaceProblems.length === 0, {
    note:
      secondSurfaceProblems.join('; ') ||
      `${gpuiSnapshot2.savedScenes.length} scenes, ${gpuiSnapshot2.sounds.length} sounds preserved`
  })
  step('gpui-second-kept-first-launch-write', gpuiSnapshot2.micMuted === true, {
    note: `micMuted=${gpuiSnapshot2.micMuted}`
  })

  await delay(1500)
  const gpuiShot2 = await shoot('gpui-second-studio', gpuiSecond)
  report['gpui-second-window'] = appWindow(gpuiSecond)
  if (gpuiShot2) {
    step('gpui-second-light-theme', gpuiShot2.luma >= LIGHT_THEME_MIN_LUMA, {
      note: `GPUI launch 2 brightness ${gpuiShot2.luma}`
    })
  }
  step('gpui-second-studio-title', /Studio/.test(report['gpui-second-window']?.title ?? ''), {
    note: `window title "${report['gpui-second-window']?.title}"`
  })

  const unmutePress = await deckPress(gpuiPair2.deck, { kind: 'micUnmute' })
  step('gpui-second-write-acked', unmutePress.accepted && unmutePress.ok, {
    note: JSON.stringify(unmutePress)
  })
  await waitForRemoteState(
    gpuiPair2.deck,
    'micMuted=false after second-launch micUnmute',
    (payload) => payload.state.micMuted === false
  )
  gpuiPair2.deck.close()

  const gpuiSecondStop = await stopApp(gpuiSecond)
  step('gpui-second-quit', gpuiSecondStop.clean, { note: JSON.stringify(gpuiSecondStop) })

  const logProblems2 = migrationLogProblems(readText(path.join(out, 'gpui-second.log')), {
    expectImported: false
  })
  step('gpui-second-launch-clean-no-reimport', logProblems2.length === 0, {
    note: logProblems2.join('; ') || 'no re-import, no hold warning'
  })
  const journalProblems2 = settingsJournalProblems(readText(journalFile))
  step('gpui-second-no-held-journal-writes', journalProblems2.length === 0, {
    note: journalProblems2.join('; ') || 'journal empty/absent'
  })
  const leveldbAfterSecond = directoryHashes(leveldbDir)
  const leveldbProblems2 = levelDbUntouchedProblems(leveldbBefore, leveldbAfterSecond)
  step('gpui-second-leveldb-still-read-only', leveldbProblems2.length === 0, {
    note: leveldbProblems2.join('; ') || 'LevelDB untouched across both launches'
  })

  const afterSecondSettings = await withPackagedBackend(
    'gpui-backend-after-second',
    gpuiBackendBinary,
    async (backend) => {
      const settingsSnapshot = await backend.rpc('ui.settings.get', {})
      fs.writeFileSync(
        path.join(out, 'ui-settings-after-second.json'),
        `${JSON.stringify(settingsSnapshot, null, 2)}\n`
      )
      return settingsSnapshot
    }
  )
  const importProblems2 = unmigratedImportProblems({
    snapshot: afterSecondSettings,
    expectedEntries,
    forbiddenKeys,
    expectedMicMuted: false,
    customScene: profile.customScene
  })
  step('gpui-second-write-persisted', importProblems2.length === 0, {
    note: importProblems2.join('; ') || 'localStorageMigrated=true, micMuted=false persisted'
  })

  // 5. Control: a fresh GPUI profile opens dark, proving the light theme came
  //    from the unmigrated 0.37.1-alpha.1 LevelDB import.
  const fresh = startApp('gpui-fresh-profile', downloaded, [
    '--profile',
    path.join(home, 'fresh-profile')
  ])
  const freshWindow = await waitFor('the fresh GPUI window', () => appWindow(fresh), {
    within: 60_000
  })
  await delay(4000)
  const freshShot = await shoot('control-gpui-fresh-profile', fresh)
  report['control-fresh-window'] = appWindow(fresh) ?? freshWindow
  if (freshShot) {
    step('control-fresh-gpui-is-dark', freshShot.luma < LIGHT_THEME_MIN_LUMA, {
      note: `fresh profile brightness ${freshShot.luma}, title "${report['control-fresh-window']?.title}"`
    })
  }
  await stopApp(fresh)

  report.pass = report.steps.every((entry) => entry.ok)
  report.finishedAt = new Date().toISOString()
  save()
  console.log(`${TAG} ${report.pass ? 'PASS' : 'FAIL'} (${out}/report.json)`)
}

// ------------------------------------------------------------------ main

let installedElectron = null

function readOr(file) {
  try {
    return fs.readFileSync(file, 'utf8')
  } catch {
    return ''
  }
}

function readLinkOr(file) {
  try {
    return fs.readlinkSync(file)
  } catch {
    return ''
  }
}

async function main() {
  if (process.platform !== 'linux') throw new Error('the Linux crossover runs on Linux')
  // Fail closed before anything is written or started: a desktop session
  // (the person's own Wayland or X server) never passes.
  const labProblem = labDisplayProblem(process.env, {
    exists: (file) => fs.existsSync(file),
    unixSockets: unixSocketPaths(readOr('/proc/net/unix')),
    netns: readLinkOr('/proc/self/ns/net')
  })
  if (labProblem) throw new Error(`refusing to run outside a headless lab: ${labProblem}`)
  const homeProblem = throwawayHomeProblem(home, os.homedir())
  if (homeProblem) throw new Error(homeProblem)
  if (fs.existsSync(home) && fs.readdirSync(home).length > 0) {
    throw new Error(`--home ${home} is not empty: give a new folder`)
  }
  fs.mkdirSync(home, { recursive: true })
  fs.mkdirSync(out, { recursive: true })
  for (const dir of ['Applications', 'Downloads', '.config', '.local/share/applications']) {
    fs.mkdirSync(path.join(home, dir), { recursive: true })
  }
  report.inputs = {
    mode: options.unmigrated0371 ? 'unmigrated-0371' : 'electron-migrated',
    ...(options.electron
      ? { electron: { file: options.electron, sha256: sha256(options.electron) } }
      : {}),
    gpui: { file: options.gpui, sha256: sha256(options.gpui) },
    home,
    extractAndRun,
    session: process.env.WAYLAND_DISPLAY ? 'wayland' : 'x11'
  }
  save()

  if (options.unmigrated0371) {
    await runUnmigrated0371Crossover()
    return
  }

  // 0. A recording already in the Library (made with the Electron build's backend).
  const seeded = await seedElectronLibrary()
  seededRecordingId = seeded.row?.id ?? null
  step('electron-backend-seeds-library', seeded.problem === null, {
    note: seeded.problem ?? `${seeded.row.id} ${seeded.row.mp4Path ?? seeded.row.outputPath}`
  })

  // 1. Electron installed the way its Linux users have it.
  installedElectron = path.join(home, 'Applications', path.basename(options.electron))
  fs.copyFileSync(options.electron, installedElectron)
  fs.chmodSync(installedElectron, 0o755)
  const electron = await runElectron('electron', { firstRun: true })
  step('electron-remote-surface', electron.snapshot.savedScenes.length > 0, {
    note: `${electron.snapshot.savedScenes.length} scenes, ${electron.snapshot.banners.length} banners, ${electron.snapshot.sounds.length} sounds`
  })
  step('electron-discovery-owner-only', electron.mode === 0o600, {
    note: `mode ${electron.mode.toString(8)}`
  })
  const electronDesktop = await waitFor(
    'Electron to register videorc://',
    () => {
      const state = desktopState('electron')
      return state.entryProgram === installedElectron && state.defaultHandler ? state : null
    },
    { within: 30_000 }
  )
  step('electron-desktop-entry', electronDesktop.managed, { note: electronDesktop.entryProgram })
  const electronWindow = report['electron-window']
  step(
    'electron-window-matches-launcher',
    windowMatchesEntry(electronWindow, readText(desktopFile)),
    {
      note: `window ${electronWindow?.appId ?? electronWindow?.x11Class}`
    }
  )
  // The baseline for the Preview step below: a new install docks it.
  step(
    'electron-preview-docked',
    electron.preview?.open === true && electron.preview?.mode === 'docked',
    { note: JSON.stringify(electron.preview) }
  )
  const electronStop = await stopApp(electron.app)
  step('electron-quit', electronStop.clean, { note: JSON.stringify(electronStop) })
  step('electron-discovery-removed-at-quit', !fs.existsSync(discoveryFile()))
  const before = dataInventory('after-electron')
  // What Electron left: no mode, while its Preview was docked.
  report['preview-prefs-after-electron'] = readText(previewPrefsFile)

  // 4. The manual crossover: download, delete the old AppImage, run.
  const downloaded = path.join(home, 'Downloads', path.basename(options.gpui))
  fs.copyFileSync(options.gpui, downloaded)
  fs.chmodSync(downloaded, 0o755)
  fs.rmSync(installedElectron)
  const gpuiApp = startApp('gpui', downloaded)

  // 5. The same pairing token, then the same surface the GPUI app publishes.
  const gpuiPair = await pairDeck(electron.discovery.token, electron.discovery.token)
  step('gpui-same-pairing-token', gpuiPair.discovery.token === electron.discovery.token, {
    note: `port ${electron.discovery.port} -> ${gpuiPair.discovery.port}`
  })
  step('gpui-discovery-owner-only', gpuiPair.mode === 0o600)
  const gpuiPayload = await waitForRemoteDescribe(gpuiPair.deck, { timeoutMs })
  fs.writeFileSync(path.join(out, 'remote-gpui.json'), `${JSON.stringify(gpuiPayload, null, 2)}\n`)
  const gpuiSnapshot = remoteSnapshot(gpuiPayload)
  const problems = remoteSnapshotProblems(electron.snapshot, gpuiSnapshot)
  step('gpui-same-remote-surface', problems.length === 0, {
    note:
      problems.join('; ') ||
      `${gpuiSnapshot.savedScenes.length} scenes, ${gpuiSnapshot.sounds.length} sounds, ${gpuiSnapshot.takeovers.length} takeovers, ${gpuiSnapshot.banners.length} banners, same ids`
  })
  step(
    'gpui-saved-scene',
    gpuiSnapshot.savedScenes.some(
      (scene) => scene.id === savedSceneId && scene.name === SAVED_SCENE
    ),
    { note: gpuiSnapshot.savedScenes.map((scene) => `${scene.name} (${scene.id})`).join(', ') }
  )
  step(
    'gpui-renamed-sound',
    gpuiSnapshot.sounds.some((sound) => sound.name === RENAMED_SOUND),
    { note: gpuiSnapshot.sounds.map((sound) => sound.name).join(', ') }
  )

  // The Preview where Electron showed it: docked in the Studio, one window,
  // and the choice saved with the GPUI app's mark (plan 260 S5.0-X-LINUX).
  const gpuiWindows = await mostWindows(gpuiApp)
  const gpuiPrefsText = readText(previewPrefsFile)
  report['preview-prefs-after-gpui'] = gpuiPrefsText
  report['gpui-windows'] = gpuiWindows
  const gpuiPrefs = JSON.parse(gpuiPrefsText ?? 'null')
  step(
    'preview-docked-after-crossover',
    gpuiPrefs?.mode === 'docked' && gpuiPrefs?.gpuiAdopted === true && gpuiWindows.length === 1,
    {
      note: `Electron left ${report['preview-prefs-after-electron']}; GPUI ${gpuiPrefsText}, ${gpuiWindows.length} window(s): ${gpuiWindows.map((window) => `"${window.title}" ${window.rect.width}x${window.rect.height}`).join(', ')}`
    }
  )

  // A Stream Deck press the GPUI app carries out: the saved scene on stream.
  // It must answer as Electron did on this computer (a lab with no camera or
  // screen refuses the switch in both, each in its own words).
  const gpuiPress = await deckPress(gpuiPair.deck, { kind: 'sceneApply', sceneId: savedSceneId })
  report['gpui-deck-scene-apply'] = gpuiPress
  step(
    'gpui-deck-scene-apply',
    gpuiPress.accepted && electron.scenePress?.accepted && gpuiPress.ok === electron.scenePress.ok,
    {
      note: `Electron ${electron.scenePress?.ok ? 'switched' : `refused (${electron.scenePress?.message})`}; GPUI ${gpuiPress.ok ? 'switched' : `refused (${gpuiPress.message})`}`
    }
  )

  // The light theme Electron saved, painted by the GPUI app (a fresh GPUI
  // profile opens dark). No first-run setup: the window is the Studio.
  await delay(1500)
  const gpuiShot = await shoot('gpui-studio', gpuiApp)
  report['gpui-window'] = appWindow(gpuiApp)
  if (gpuiShot) {
    step(
      'gpui-light-theme',
      electronShotLuma >= LIGHT_THEME_MIN_LUMA && gpuiShot.luma >= LIGHT_THEME_MIN_LUMA,
      {
        note: `window brightness: Electron ${electronShotLuma}, GPUI ${gpuiShot.luma} (light from ${LIGHT_THEME_MIN_LUMA})`
      }
    )
  }
  step('gpui-studio-title', /Studio/.test(report['gpui-window']?.title ?? ''), {
    note: `window title "${report['gpui-window']?.title}", app_id ${report['gpui-window']?.appId}`
  })

  // 6. The launcher entry and the link handler move to the GPUI AppImage.
  const gpuiDesktop = await waitFor(
    'the GPUI app to register videorc://',
    () => {
      const state = desktopState('gpui')
      return state.entryProgram === downloaded ? state : null
    },
    { within: 30_000 }
  ).catch(() => desktopState('gpui'))
  step('gpui-desktop-entry-moved', gpuiDesktop.entryProgram === downloaded && gpuiDesktop.managed, {
    note: `${electronDesktop.entryProgram} -> ${gpuiDesktop.entryProgram}`
  })
  step('gpui-link-handler', gpuiDesktop.defaultHandler === 'videorc.desktop', {
    note: gpuiDesktop.defaultHandler
  })
  // A pinned Videorc must show the GPUI window, not a generic one.
  const gpuiWindow = report['gpui-window']
  const entryNow = readText(desktopFile)
  step('gpui-window-matches-launcher', windowMatchesEntry(gpuiWindow, entryNow), {
    note: `window ${gpuiWindow?.appId ?? gpuiWindow?.x11Class}, entry ${entryNow?.match(/^StartupWMClass=.*$/m)?.[0] ?? 'no StartupWMClass'}`
  })
  const link = startApp('gpui-link', gpuiDesktop.entryProgram, ['videorc://buddy'])
  const linkExit = await Promise.race([link.exited, delay(60_000).then(() => null)])
  if (!linkExit) await stopApp(link)
  step('gpui-link-reaches-the-app', linkExit?.code === 0, {
    note: `second launch with videorc://buddy exited ${JSON.stringify(linkExit)}`
  })
  gpuiPair.deck.close()

  // 7. Quit.
  const gpuiStop = await stopApp(gpuiApp)
  step('gpui-quit', gpuiStop.clean, { note: JSON.stringify(gpuiStop) })
  const after = dataInventory('after-gpui')
  const kept = Object.keys(before).filter((file) => !(file in after))
  step('gpui-kept-electron-files', kept.length === 0, {
    note: kept.length ? `gone: ${kept.join(', ')}` : `${Object.keys(before).length} files kept`
  })
  // The Library the GPUI app shows is its backend's `sessions.list`, read from
  // the database beside the discovery file it reopened above with Electron's
  // token. Its own backend, on the same paths, still lists Electron's
  // recording: the same row, once, with its file.
  const gpuiRoot = extractMembers(options.gpui, path.join(out, 'gpui-extract'), ['videorc-backend'])
  const gpuiLibrary = await withPackagedBackend(
    'gpui-backend',
    path.join(gpuiRoot, 'videorc-backend'),
    async (backend) => {
      const page = await backend.rpc('sessions.list', { limit: 200 })
      fs.writeFileSync(
        path.join(out, 'library-gpui-backend.json'),
        `${JSON.stringify(page, null, 2)}\n`
      )
      return seededRecording(page, SEEDED_RECORDING, {
        id: seededRecordingId,
        fileExists: fs.existsSync
      })
    }
  )
  step('gpui-library-kept-recording', gpuiLibrary.problem === null, {
    note: gpuiLibrary.problem ?? `${gpuiLibrary.row.id}, listed once, file on disk`
  })

  // 8. Rollback: Electron on the same data.
  if (options.rollback) {
    fs.copyFileSync(options.electron, installedElectron)
    fs.chmodSync(installedElectron, 0o755)
    const back = await runElectron('electron-rollback', { firstRun: false })
    const rollbackProblems = remoteSnapshotProblems(electron.snapshot, back.snapshot)
    step('rollback-same-remote-surface', rollbackProblems.length === 0, {
      note: rollbackProblems.join('; ') || 'same scenes, banners, sounds and switches'
    })
    step('rollback-same-pairing-token', back.discovery.token === electron.discovery.token)
    // The docked choice the GPUI app saved is a mode Electron honours too.
    step(
      'rollback-preview-docked',
      back.preview?.open === true && back.preview?.mode === 'docked',
      { note: `${JSON.stringify(back.preview)} from ${readText(previewPrefsFile)}` }
    )
    const backStop = await stopApp(back.app)
    step('rollback-quit', backStop.clean)
  }

  // The control: the same GPUI AppImage on a fresh profile opens in its own
  // default look (dark) with first-run setup, so the light Studio above came
  // from Electron's data, not from the app.
  const fresh = startApp('gpui-fresh-profile', downloaded, [
    '--profile',
    path.join(home, 'fresh-profile')
  ])
  const freshWindow = await waitFor('the fresh GPUI window', () => appWindow(fresh), {
    within: 60_000
  })
  await delay(4000)
  const freshShot = await shoot('control-gpui-fresh-profile', fresh)
  report['control-fresh-window'] = appWindow(fresh) ?? freshWindow
  if (freshShot) {
    step('control-fresh-gpui-is-dark', freshShot.luma < LIGHT_THEME_MIN_LUMA, {
      note: `fresh profile brightness ${freshShot.luma}, title "${report['control-fresh-window']?.title}"`
    })
  }
  await stopApp(fresh)

  report.pass = report.steps.every((entry) => entry.ok)
  report.finishedAt = new Date().toISOString()
  save()
  console.log(`${TAG} ${report.pass ? 'PASS' : 'FAIL'} (${out}/report.json)`)
}

try {
  await main()
} catch (error) {
  report.error = error instanceof Error ? error.message : String(error)
  report.pass = false
  if (fs.existsSync(out)) save()
  console.error(`${TAG} FAIL: ${report.error}`)
  process.exitCode = 1
} finally {
  for (const app of [...running].reverse()) await stopApp(app).catch(() => {})
}
