#!/usr/bin/env node
// Plan 260 S4.M1 (review 2026-11-28, B3; owner R5: the opt-in beta waits for
// it): a crash of the GPUI app must not end the take or the stream.
//
//   pnpm smoke:gpui-app-crash-survival
//
// On the GPUI app (VIDEORC_APP=gpui is set for you; VIDEORC_GPUI_APP_BINARY
// runs a prebuilt one, e.g. the sentinel's ~/cloud-test/gpui-builds/latest):
// 1. launch on a fresh profile, a synthetic source, and start a take plus a
//    stream to a local RTMP receiver (ffmpeg -listen behind a tap that
//    timestamps the publisher's bytes; no cloud, no platform);
// 2. SIGKILL only the GPUI app's recorded PID (never its process group);
// 3. watch the backend PID it started, then relaunch the app on the same
//    profile;
// 4. judge (`lib/app-crash-survival.mjs`): the backend outlived the app, the
//    receiver's largest gap stayed inside VIDEORC_CRASH_SURVIVAL_MAX_GAP_MS,
//    the relaunched app is connected to that backend and shows the session,
//    Stop through the app works, and the take it finalizes is playable.
//
// With S4.M1 in (#2655, the backend holds the session; #2675, the relaunched
// app adopts it) it passes in both crash modes; a regression names its gaps
// (e.g. `backend-exited-with-the-app`). VIDEORC_CRASH_SURVIVAL_CRASH=panic
// crashes the app with a Rust panic on its UI thread (the debug-only
// `force-app-panic` smoke command) instead of SIGKILL, and also judges
// S4.M2's crash record and its one bell notice.
// Evidence: <state dir>/crash-survival-report.json.
// macOS, Linux and Windows (the hard kill is TerminateProcess there). App runs
// wait for a 1-minute load under VIDEORC_SMOKE_MAX_LOAD (default 30); Windows
// has no load average, so there is no wait there.

import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { loadavg, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import {
  CRASH_SMOKE_PLATFORMS,
  crashSurvivalGaps,
  formatCrashSurvivalGaps,
  hardKillName,
  largestByteGap,
  loadGateApplies,
  startByteTimelineTap,
  studioBackendPid,
  studioShowsSession
} from './lib/app-crash-survival.mjs'
import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { waitForOwnedTcpListener } from './lib/live-control-recycle-smoke.mjs'
import { processExists } from './lib/process-census.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import {
  isRetryableSmokeCommandError,
  requestSmokeCommand,
  requestSmokeCommandWithRetry
} from './lib/smoke-command-client.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const env = process.env
const number = (name, fallback) => {
  const value = Number(env[name] ?? fallback)
  if (!Number.isFinite(value) || value < 0) throw new Error(`${name} must be a number >= 0`)
  return value
}
const timeoutMs = number('VIDEORC_SMOKE_TIMEOUT_MS', 180_000)
const warmupMs = number('VIDEORC_CRASH_SURVIVAL_WARMUP_MS', 6_000)
const watchMs = number('VIDEORC_CRASH_SURVIVAL_WATCH_MS', 15_000)
const settleMs = number('VIDEORC_CRASH_SURVIVAL_SETTLE_MS', 6_000)
const gapBudgetMs = number('VIDEORC_CRASH_SURVIVAL_MAX_GAP_MS', 2_000)
// How the app dies: `sigkill` (default), or `panic`, a Rust panic on the
// app's UI thread through the debug-only `force-app-panic` smoke command; the
// panic mode also judges S4.M2's crash record and its one bell notice.
const crashMode = env.VIDEORC_CRASH_SURVIVAL_CRASH ?? 'sigkill'
if (!['sigkill', 'panic'].includes(crashMode)) {
  throw new Error(`VIDEORC_CRASH_SURVIVAL_CRASH must be sigkill or panic, not ${crashMode}`)
}
const APP_CRASH_TITLE = 'Videorc quit unexpectedly'
const FORCED_PANIC = 'forced app crash via the smoke command force-app-panic'
const maxLoad = number('VIDEORC_SMOKE_MAX_LOAD', 30)
const ffmpegPath = env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const receiverPort = number('VIDEORC_SMOKE_RTMP_PORT', 14935)
const tapPort = receiverPort + 1

if (!CRASH_SMOKE_PLATFORMS.includes(process.platform)) {
  throw new Error(
    `smoke:gpui-app-crash-survival runs on macOS, Linux and Windows, not ${process.platform}.`
  )
}
const HARD_KILL = hardKillName()
if (env.VIDEORC_APP && env.VIDEORC_APP !== 'gpui') {
  throw new Error(
    `smoke:gpui-app-crash-survival drives the GPUI app, not VIDEORC_APP=${env.VIDEORC_APP}.`
  )
}

const stateRoot = resolve(
  env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-gpui-crash-survival-${Date.now()}`)
)
const userDataDir = join(stateRoot, 'user-data')
const recordings = join(stateRoot, 'recordings')
mkdirSync(userDataDir, { recursive: true })
mkdirSync(recordings, { recursive: true })
const reportPath = join(stateRoot, 'crash-survival-report.json')
const appEnv = {
  VIDEORC_APP: 'gpui',
  VIDEORC_SMOKE_COMMAND_SERVER: '1',
  VIDEORC_SMOKE_PREVIEW_MOTION: '1',
  VIDEORC_SMOKE_STATE_DIR: stateRoot,
  VIDEORC_SMOKE_OUTPUT_DIR: stateRoot,
  VIDEORC_USER_DATA_DIR: userDataDir,
  VIDEORC_DATABASE_PATH: join(userDataDir, 'videorc.sqlite3')
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const log = (line) => console.log(`[crash-survival] ${line}`)

async function waitForQuietMac() {
  if (!loadGateApplies()) {
    log('no load average on Windows: the load gate is skipped')
    return null
  }
  const deadline = Date.now() + number('VIDEORC_SMOKE_MAX_LOAD_WAIT_MS', 3_600_000)
  for (;;) {
    const load = loadavg()[0]
    if (maxLoad === 0 || load < maxLoad) return load
    if (Date.now() > deadline) throw new Error(`1-minute load stayed at or above ${maxLoad}.`)
    log(`load ${load.toFixed(1)} >= ${maxLoad}; waiting 60 s before launching the app`)
    await sleep(60_000)
  }
}

/** A receiver that listens again after each publisher, so a reconnect is accepted too. */
function startReceiverLoop() {
  const loop = { segments: [], child: null, stopped: false, log: '' }
  const listen = () => {
    if (loop.stopped) return
    const path = join(recordings, `received-${loop.segments.length}.flv`)
    loop.segments.push(path)
    const child = spawn(
      ffmpegPath,
      [
        '-y',
        '-hide_banner',
        '-loglevel',
        'error',
        '-listen',
        '1',
        '-i',
        `rtmp://127.0.0.1:${receiverPort}/live/crash-survival`,
        '-c',
        'copy',
        '-f',
        'flv',
        path
      ],
      { stdio: ['ignore', 'ignore', 'pipe'] }
    )
    loop.child = child
    child.stderr.on('data', (text) => {
      loop.log = (loop.log + text).slice(-8000)
    })
    child.once('exit', () => setTimeout(listen, 100))
  }
  listen()
  loop.stop = async () => {
    loop.stopped = true
    const child = loop.child
    if (child && child.exitCode === null && child.signalCode === null) {
      // Windows answers EINVAL (or ESRCH) for a receiver that exited between the check and the kill: it is gone,
      // which is what stop wants.
      const kill = (signal) => {
        try {
          child.kill(signal)
        } catch (error) {
          if (!['EINVAL', 'ESRCH'].includes(error?.code)) throw error
        }
      }
      kill('SIGTERM')
      await Promise.race([new Promise((done) => child.once('exit', done)), sleep(3_000)])
      if (child.exitCode === null && child.signalCode === null) kill('SIGKILL')
    }
  }
  return loop
}

function sessionParams(outputDirectoryCapability) {
  const target = {
    id: 'crash-survival',
    platform: 'custom',
    label: 'Crash survival',
    enabled: true,
    serverUrl: `rtmp://127.0.0.1:${tapPort}/live`,
    streamKey: 'crash-survival',
    urlMode: 'server-and-key',
    streamKeyPresent: true,
    authMode: 'manual-rtmp',
    outputOrientation: 'horizontal',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z'
  }
  return {
    sources: { testPattern: true },
    layout: {
      layoutPreset: 'screen-only',
      cameraTransformMode: 'preset',
      cameraTransform: null,
      cameraCorner: 'bottom-right',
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
    },
    output: {
      recordEnabled: true,
      streamEnabled: true,
      outputDirectoryCapability,
      video: { preset: 'tutorial-1080p30', width: 1920, height: 1080, fps: 30, bitrateKbps: 6000 },
      rtmp: { preset: 'custom', serverUrl: target.serverUrl, streamKey: target.streamKey }
    },
    streaming: {
      enabled: true,
      mode: 'multi',
      targets: [target],
      enabledTargetIds: [target.id],
      defaultOutputPreset: 'tutorial-1080p30',
      defaultBitrateKbps: 6000
    }
  }
}

async function launch(label) {
  const launched = await launchDevApp({
    env: appEnv,
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: (line) => {
      if (/panic|error|orphan|supervisor|abort|recover/i.test(line))
        console.log(`[${label}] ${line}`)
    }
  })
  const smoke = launched.connections['preview-motion-ready']
  const appPid = launched.process.pid
  if (Number.isSafeInteger(smoke?.appPid) && smoke.appPid !== appPid) {
    throw new Error(
      `${label}: the smoke server reports app pid ${smoke.appPid}, the launcher ${appPid}.`
    )
  }
  return { launched, smoke, appPid, backend: launched.connections['backend-ready'] }
}

async function studioState(smoke) {
  return requestSmokeCommand(smoke, 'studio-state', {}, { timeoutMs: 10_000 })
}

async function waitForStudio(smoke, predicate, ms) {
  const deadline = Date.now() + ms
  let last = null
  for (;;) {
    try {
      last = await studioState(smoke)
      if (predicate(last)) return last
    } catch (error) {
      last = { error: String(error?.message ?? error) }
    }
    if (Date.now() > deadline) return last
    await sleep(500)
  }
}

const observed = {}
const report = { stateRoot, budgets: { gapBudgetMs, watchMs, warmupMs, settleMs }, observed }
let first = null
let second = null
let tap = null
let receiver = null
let ws = null

try {
  log(`evidence: ${stateRoot}`)
  receiver = startReceiverLoop()
  await waitForOwnedTcpListener({
    child: receiver.child,
    port: receiverPort,
    timeoutMs: 8_000,
    diagnostics: () => receiver.log
  })
  tap = await startByteTimelineTap({ listenPort: tapPort, targetPort: receiverPort })

  report.loadAtLaunch = await waitForQuietMac()
  first = await launch('first')
  log(`app pid ${first.appPid}, backend pid ${first.backend.pid}`)
  await requestSmokeCommandWithRetry(
    first.smoke,
    'enable-synthetic-source',
    { settleMs: 0 },
    {
      timeoutMs: 30_000,
      requestTimeoutMs: timeoutMs,
      isRetryable: (error) =>
        isRetryableSmokeCommandError(error) ||
        String(error?.message ?? error).includes('Could not find tab ')
    }
  )
  const directory = await requestSmokeCommand(
    first.smoke,
    'authorize-smoke-resource',
    { path: recordings, kind: 'output-directory' },
    { timeoutMs }
  )
  ws = await connectBackend(first.backend, timeoutMs)
  const started = await request(
    ws,
    timeoutMs,
    'session.start',
    sessionParams(directory.capabilityId)
  )
  assert.ok(started?.sessionId, 'session.start returned no session')
  report.session = { id: started.sessionId, state: started.state, outputPath: started.outputPath }
  observed.session = { id: started.sessionId }
  const showsOurSession = (state) => studioShowsSession(state, started.sessionId)
  log(`session ${started.sessionId} ${started.state}; warming up ${warmupMs} ms`)
  await sleep(warmupMs)
  assert.ok(tap.arrivals.length > 0, `the receiver got no bytes in ${warmupMs} ms of streaming`)
  observed.beforeCrash = {
    studioState: await waitForStudio(first.smoke, showsOurSession, 10_000)
  }
  ws.close()
  ws = null

  // The crash: the app's own PID only. Its backend and the backend's
  // children are left to do whatever they do.
  const backendPid = first.backend.pid
  const killedAtMs = Date.now()
  observed.crash = { mode: crashMode, platform: process.platform, hardKill: HARD_KILL }
  if (crashMode === 'panic') {
    try {
      await requestSmokeCommand(first.smoke, 'force-app-panic', {}, { timeoutMs: 5_000 })
    } catch (error) {
      // The app may die before its answer is out.
      observed.crash.answer = String(error?.message ?? error)
    }
    while (processExists(first.appPid) && Date.now() - killedAtMs < 10_000) await sleep(100)
    observed.crash.appExitedMs = processExists(first.appPid) ? null : Date.now() - killedAtMs
    if (observed.crash.appExitedMs == null) {
      process.kill(first.appPid, 'SIGKILL')
      throw new Error('the app did not die within 10 s of force-app-panic')
    }
    log(
      `app ${first.appPid} panicked (gone ${observed.crash.appExitedMs} ms after the command); watching backend ${backendPid} for ${watchMs} ms`
    )
  } else {
    // SIGKILL on POSIX, TerminateProcess on Windows: the app's own pid only.
    process.kill(first.appPid, 'SIGKILL')
    log(`${HARD_KILL} app ${first.appPid}; watching backend ${backendPid} for ${watchMs} ms`)
  }
  let exitedAtMs = null
  while (Date.now() - killedAtMs < watchMs) {
    if (!processExists(backendPid)) {
      exitedAtMs = Date.now()
      break
    }
    await sleep(250)
  }
  observed.backend = {
    pid: backendPid,
    aliveAfterMs: (exitedAtMs ?? Date.now()) - killedAtMs,
    exitedAtMs: exitedAtMs == null ? null : exitedAtMs - killedAtMs,
    watchMs
  }
  log(
    exitedAtMs == null
      ? `backend ${backendPid} outlived the app`
      : `backend ${backendPid} exited ${exitedAtMs - killedAtMs} ms after the app`
  )

  observed.relaunch = {}
  try {
    report.loadAtRelaunch = await waitForQuietMac()
    second = await launch('relaunch')
    log(`relaunched app pid ${second.appPid}, backend pid ${second.backend.pid}`)
    observed.relaunch.backendReadyPid = second.backend.pid
    observed.relaunch.studioState = await waitForStudio(second.smoke, showsOurSession, 20_000)
    if (crashMode === 'panic') {
      const notices = await requestSmokeCommand(
        second.smoke,
        'notifications-state',
        {},
        { timeoutMs: 10_000 }
      )
      const runtime = await requestSmokeCommand(
        second.smoke,
        'runtime-info',
        {},
        { timeoutMs: 10_000 }
      )
      const titled = (list) =>
        (Array.isArray(list) ? list : []).filter((entry) =>
          JSON.stringify(entry).includes(APP_CRASH_TITLE)
        )
      observed.crashNotice = {
        bellEntries: titled(notices?.entries ?? notices?.bell ?? []).length,
        toasts: titled(notices?.toasts ?? []).length,
        bellCount: notices?.bellCount ?? null,
        appCrashes: (runtime?.appCrashes ?? []).length,
        newestCrash: runtime?.appCrashes?.[0]?.message ?? null,
        raw: notices
      }
    }
  } catch (error) {
    observed.relaunch.error = String(error?.message ?? error)
  }

  const untilMs = Date.now()
  await sleep(settleMs)
  const windowEnd = Date.now()
  const gap = largestByteGap(tap.arrivals, { fromMs: killedAtMs - 1_000, untilMs: windowEnd })
  observed.stream = {
    ...gap,
    startMs: gap.startMs - killedAtMs,
    endMs: gap.endMs - killedAtMs,
    budgetMs: gapBudgetMs,
    resumed: tap.arrivals.some((arrival) => arrival.atMs >= untilMs),
    lastByteAfterKillMs: Math.max(...tap.arrivals.map((arrival) => arrival.atMs)) - killedAtMs,
    connections: tap.connections.map((connection) => ({
      ...connection,
      openedAtMs: connection.openedAtMs - killedAtMs,
      closedAtMs: connection.closedAtMs == null ? null : connection.closedAtMs - killedAtMs
    }))
  }

  // Stop: through the relaunched app, as the user would, and only when it
  // shows the session (its own Clips ring is not ours to stop).
  observed.stop = { route: 'none', sessionId: null, error: null }
  const statuses = []
  if (second) {
    ws = await connectBackend(second.backend, timeoutMs)
    ws.addEventListener('message', (event) => {
      try {
        const message = JSON.parse(event.data)
        if (message?.event === 'recording.status')
          statuses.push({ ...message.payload, receivedAt: Date.now() })
      } catch {
        // Not ours.
      }
    })
    if (showsOurSession(observed.relaunch.studioState)) {
      try {
        const stopped = await requestSmokeCommand(second.smoke, 'studio-stop', {}, { timeoutMs })
        observed.stop = {
          route: 'app',
          sessionId: started.sessionId,
          error: null,
          state: stopped?.state ?? null
        }
      } catch (error) {
        observed.stop = {
          route: 'app',
          sessionId: started.sessionId,
          error: String(error?.message ?? error)
        }
      }
    } else {
      observed.stop.note =
        'the relaunched app did not show the session, so its Stop had nothing of ours to stop'
    }
  }

  // The take: whether the file is playable. The verdict counts it only when a
  // Stop through the app finalized it; otherwise it says what is on disk (the
  // dying backend's own finalization, or the relaunch's recovery).
  const take = { path: null, pass: false, failures: [] }
  try {
    take.path = await resolveFinalRecordingPath({
      started,
      recordingStatusEvents: statuses,
      timeoutMs: observed.stop.route === 'app' ? 120_000 : 5_000
    })
  } catch (error) {
    take.failures.push(`no final take: ${error?.message ?? error}`)
  }
  if (!take.path && started.outputPath && existsSync(started.outputPath))
    take.path = started.outputPath
  if (take.path) {
    try {
      const quality = await analyzeRecording(take.path, {
        ffmpegPath,
        ffprobePath,
        intendedFps: 30,
        expectAudio: false,
        gates: { requireMotion: false }
      })
      take.analyzed = quality.verdict
      take.failures.push(...quality.verdict.failures)
      take.pass = quality.verdict.pass
    } catch (error) {
      take.failures.push(`not readable: ${error?.message ?? error}`)
    }
  }
  observed.take = take

  // M-CRASH-LIVE: verify the finalized take appears in the relaunched GPUI
  // app's Library UI (not just on disk).
  const collectUiNodes = (node, out = []) => {
    if (!node || typeof node !== 'object') return out
    out.push(node)
    for (const child of node.children ?? []) collectUiNodes(child, out)
    return out
  }
  observed.library = {
    checked: false,
    sessionFoundInBackend: false,
    visibleInUi: false,
    sessionActionsCount: 0,
    sampleLabels: [],
    error: null
  }
  if (second && observed.stop.route === 'app' && !observed.stop.error && take.pass) {
    observed.library.checked = true
    try {
      const deadline = Date.now() + 20_000
      while (Date.now() < deadline) {
        const listed = await request(ws, 15_000, 'sessions.list', { limit: 50 })
        const items = listed?.items ?? listed?.sessions ?? (Array.isArray(listed) ? listed : [])
        if (
          items.some(
            (item) => item?.id === started.sessionId || item?.sessionId === started.sessionId
          )
        ) {
          observed.library.sessionFoundInBackend = true
          break
        }
        await sleep(400)
      }
      await requestSmokeCommand(second.smoke, 'open-tab', { tab: 'library' }, { timeoutMs: 15_000 })
      const uiDeadline = Date.now() + 20_000
      while (Date.now() < uiDeadline) {
        try {
          const tree = await requestSmokeCommand(
            second.smoke,
            'ui-tree',
            { depth: 30, window: 'main' },
            { timeoutMs: 15_000 }
          )
          const nodes = collectUiNodes(tree?.root ?? tree)
          const actionButtons = nodes.filter(
            (n) => n.role === 'button' && n.label === 'Session actions'
          )
          observed.library.sessionActionsCount = actionButtons.length
          if (actionButtons.length >= 1) {
            observed.library.visibleInUi = true
            observed.library.sampleLabels = nodes
              .filter((n) => typeof n.label === 'string' && n.label.trim().length > 0)
              .map((n) => `${n.role}:${n.label}`)
              .slice(0, 25)
            break
          }
        } catch {
          // AccessKit tree may still be waking up on first query.
        }
        await sleep(500)
      }
      log(
        `library check: backend=${observed.library.sessionFoundInBackend}, ui=${observed.library.visibleInUi} (Session actions buttons=${observed.library.sessionActionsCount})`
      )
    } catch (error) {
      observed.library.error = String(error?.message ?? error)
    }
  }

  observed.relaunch.connectedBackendPid = studioBackendPid(observed.relaunch.studioState)
  report.gaps = crashSurvivalGaps(observed)
  if (observed.library.checked) {
    if (!observed.library.sessionFoundInBackend) {
      report.gaps.push({
        name: 'take-not-in-library-backend',
        detail: `session ${started.sessionId} did not appear in session.list after Stop`
      })
    }
    if (!observed.library.visibleInUi) {
      report.gaps.push({
        name: 'take-not-in-library-ui',
        detail: observed.library.error
          ? `Library UI check failed: ${observed.library.error}`
          : 'relaunched GPUI Library screen did not show a finalized take row (Session actions)'
      })
    }
  }
  if (crashMode === 'panic') {
    const notice = observed.crashNotice
    if (!notice)
      report.gaps.push({
        name: 'panic-notice-not-read',
        detail: 'the relaunched app was not asked for its notices'
      })
    else {
      if (notice.bellEntries !== 1)
        report.gaps.push({
          name: 'panic-notice-count',
          detail: `"${APP_CRASH_TITLE}" is behind the bell ${notice.bellEntries} times, not once`
        })
      if (notice.toasts !== 0)
        report.gaps.push({ name: 'panic-notice-toast', detail: 'the crash notice popped a toast' })
      if (!String(notice.newestCrash ?? '').includes(FORCED_PANIC))
        report.gaps.push({
          name: 'panic-not-recorded',
          detail: `the newest app crash record is ${JSON.stringify(notice.newestCrash)}`
        })
    }
  }
  report.verdict = report.gaps.length === 0 ? 'PASS' : 'FAIL'
} catch (error) {
  report.verdict = 'ERROR'
  report.error = String(error?.stack ?? error)
} finally {
  try {
    ws?.close()
  } catch {
    // Already closed.
  }
  // Only what this smoke launched: each launch's own stop (its process group,
  // which still holds a backend that outlived its app), then the receiver.
  for (const run of [second, first]) {
    if (!run) continue
    try {
      await run.launched.stop()
    } catch (error) {
      log(`stop failed: ${error?.message ?? error}`)
    }
  }
  await tap?.close()
  await receiver?.stop()
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`)
}

log(`report: ${reportPath}`)
if (report.verdict === 'ERROR') {
  console.error(
    `smoke:gpui-app-crash-survival ERROR (the run did not reach a verdict)\n${report.error}`
  )
  process.exitCode = 2
} else if (report.verdict === 'FAIL') {
  console.error(`smoke:gpui-app-crash-survival FAIL\n${formatCrashSurvivalGaps(report.gaps)}`)
  process.exitCode = 1
} else {
  console.log(
    'smoke:gpui-app-crash-survival PASS: the session outlived the app and the relaunch adopted it'
  )
}
