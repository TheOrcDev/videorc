// Record start/stop latency smoke (instant-record plan, Phase 0).
//
// Drives the REAL dev app through the renderer's Record path: a fake Stream
// Deck client sends `recordStart` / `recordStop` remote intents, which the
// renderer executes with the same `startSession` / `stopSession` the Record
// button uses. Per cycle it measures, on the backend socket:
//
//   click → recording.status(starting) → recording.status(recording) → remote.ack
//   stop  → recording.status(stopping) → terminal idle             → remote.ack
//   idle  → MP4 published (finalization)
//
// and verifies every artifact with the recording analyzer, the first-2-seconds
// startup-resolution gate and the wall-duration gate, so speed can never trade
// correctness. Cycle 1 is "cold" (first start in the process); later cycles
// are "warm" and are the ones the OBS-parity budgets apply to.
//
// Default mode is report-only. `--enforce` fails the run against the host's
// budget set, recordLatencyBudgetsFor(process.platform) in
// scripts/lib/record-latency-gate.mjs (Windows has its own, #1068); the budgets
// are only meant to be enforced once `calibratedFrom` names a calibration doc.
//
// The isolated profile has no persisted output directory, so the renderer's
// default output falls back to the smoke-owned VIDEORC_RECORDINGS_DIR derived
// by smokeAppEnv from VIDEORC_SMOKE_STATE_DIR. No resource capability is needed.

import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { cpus, hostname, release, tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { parseArgs } from 'node:util'

import { launchDevApp, repoRoot, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { describeNotifications, READ_NOTIFICATIONS_CODE } from './lib/notifications-smoke.mjs'
import { siblingFfprobePath } from './lib/ffmpeg-sibling-paths.mjs'
import {
  BackendEventRecorder,
  disposeRecordLatencyRun,
  startRecordLatencyCycle,
  stopRecordLatencyCycle,
  waitForPublishedMp4,
  warningEvents
} from './lib/record-latency-events.mjs'
import {
  evaluateRecordLatencyBudget,
  formatMs,
  formatSummaryTable,
  nextCycleDelayMs,
  readBudgetOverrides,
  recordLatencyBudgetsFor,
  summarizeRecordCycles,
  timelinePhaseDeltas
} from './lib/record-latency-gate.mjs'
import { analyzeRecording, writeReports } from './lib/recording-analyzer.mjs'
import { evaluateRecordingWallDuration } from './lib/recording-duration-gate.mjs'
import { judgedTakeCanvas } from './lib/recording-step-down.mjs'
import {
  connectRemote,
  enableRemoteControl,
  waitForRemoteDescribe
} from './lib/remote-control-client.mjs'
import { defaultRingVerdict, syntheticCompositorReady } from './lib/remote-control-smoke-gates.mjs'
import { requestSmokeCommand, waitForRendererHook } from './lib/smoke-command-client.mjs'
import {
  analyzeStartupResolution,
  writeStartupReports
} from './lib/startup-resolution-analyzer.mjs'
import { RELOAD_KEEPING_SEED_JS, UI_SETTINGS_READY_JS } from './lib/renderer-profile-seed.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'
import { removeProfileDir } from './lib/profile-dir-removal.mjs'
import {
  describeWindowsMicrophoneRoute,
  windowsDevMicrophoneRoute,
  workerFallbackCount
} from './lib/windows-microphone-route.mjs'
import {
  summarizeWindowsMediaPaths,
  windowsMediaPathFrom
} from './lib/record-latency-media-path.mjs'
import { selectWindowsHideScreen } from './lib/hide-screen-windows-gates.mjs'
import { scenePresetStateReadCode } from './lib/scene-presets-smoke-state.mjs'
import {
  RECORD_LATENCY_OUTCOME_FILE,
  RECORD_LATENCY_OUTCOME_JSON,
  githubAnnotation,
  recordLatencyOutcomeLine
} from './lib/record-latency-outcome.mjs'
import {
  launchWindowsFixtureWindow,
  stopWindowsFixtureWindow
} from './lib/windows-fixture-window-process.mjs'

const { values: args } = parseArgs({
  options: {
    cycles: { type: 'string', default: '5' },
    'recording-ms': { type: 'string', default: '4000' },
    'idle-gap-ms': { type: 'string', default: '1500' },
    'finalization-timeout-ms': { type: 'string', default: '30000' },
    fps: { type: 'string', default: '30' },
    // Renderer video profile seeded into the isolated profile before the first
    // cycle. The fresh default (1440p30) is above the basic-tier recording
    // limits, which refuses Record before any backend request; 1080p30 records
    // on every tier and is the shipping default output preset.
    profile: { type: 'string', default: 'tutorial-1080p30' },
    'expect-width': { type: 'string' },
    'expect-height': { type: 'string' },
    report: { type: 'string' },
    enforce: { type: 'boolean', default: false },
    // Plan 069 S4: seed System audio On so every cycle also starts the
    // system-audio capture after publication. The budgets must not move.
    'system-audio': { type: 'boolean', default: false },
    // Plan 181 (redesign R2): the ring runs by default, so every Record hands
    // over from a buffer-only session and carries the ring, and after every
    // Stop the renderer re-arms it. --no-replay-buffer turns the switch off
    // first for the bare baseline. Both are reported against the same budgets.
    'no-replay-buffer': { type: 'boolean', default: false },
    // Windows (#1267): record the real primary display instead of the
    // renderer's test pattern. The test pattern keeps every Record on the CPU
    // compositor (`windows-d3d11-media-scene-features-unsupported`); a real
    // screen takes the D3D11 media path, which builds its encoder on its own.
    'real-screen': { type: 'boolean', default: false },
    debug: { type: 'boolean', default: false }
  },
  strict: true
})

const cycles = positiveInteger(args.cycles, 'cycles')
const recordingMs = positiveInteger(args['recording-ms'], 'recording-ms')
const idleGapMs = positiveInteger(args['idle-gap-ms'], 'idle-gap-ms')
const finalizationTimeoutMs = positiveInteger(
  args['finalization-timeout-ms'],
  'finalization-timeout-ms'
)
const VIDEO_PROFILES = Object.freeze({
  'tutorial-1080p30': {
    preset: 'tutorial-1080p30',
    width: 1920,
    height: 1080,
    fps: 30,
    bitrateKbps: 6000
  },
  'tutorial-1440p30': {
    preset: 'tutorial-1440p30',
    width: 2560,
    height: 1440,
    fps: 30,
    bitrateKbps: 8000
  }
})
const videoProfile = VIDEO_PROFILES[args.profile]
if (!videoProfile) fail(`--profile must be one of ${Object.keys(VIDEO_PROFILES).join(', ')}`)
const intendedFps = args.fps === '30' ? videoProfile.fps : positiveInteger(args.fps, 'fps')
const explicitWidth = optionalPositiveInteger(args['expect-width'], 'expect-width')
const explicitHeight = optionalPositiveInteger(args['expect-height'], 'expect-height')
// Sizes passed on the command line are judged as given. The profile's own
// size gives way only to a Windows step-down the backend announces
// (recording-step-down.mjs judgedTakeCanvas): no hardware encoder, a
// record-only take made smaller on purpose.
const expectedWidth = explicitWidth ?? videoProfile.width
const expectedHeight = explicitHeight ?? videoProfile.height
const enforce = args.enforce
const systemAudio = args['system-audio']
const replayBuffer = !args['no-replay-buffer']
const realScreen = args['real-screen']
// Plan 260 Phase 3: VIDEORC_APP=gpui drives the GPUI app; its seed, clip buffer and
// failure readout go through the Studio smoke handler instead of eval-js.
const gpuiApp = smokeAppIsGpui()
if (realScreen && process.platform !== 'win32') fail('--real-screen is Windows only')
// The Windows budgets are calibrated on the test pattern (CPU compositor).
if (realScreen && enforce) fail('--real-screen is report-only; drop --enforce')
const REPLAY_BUFFER_SECONDS = 30
const debug = args.debug || process.env.VIDEORC_RECORD_LATENCY_DEBUG === '1'
const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 120000)
// The startup analyzer inspects the first two seconds of the file.
if (recordingMs < 2000) fail('--recording-ms must be at least 2000')

const outputDirectory = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-record-latency-${Date.now()}`)
)
const userDataDir = mkdtempSync(join(tmpdir(), 'videorc-record-latency-user-data-'))
const reportPath = resolve(args.report ?? join(outputDirectory, 'record-latency-report.json'))
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = siblingFfprobePath(ffmpegPath) ?? 'ffprobe'
const budgets = readBudgetOverrides(process.env, recordLatencyBudgetsFor(process.platform))
// Windows: the packaged app's microphone runs through the capture worker; a
// dev app without one falls back to FFmpeg's DirectShow input, which sits on
// every start's critical path. Say which one this run measures, and never
// gate the shipped budgets on the fallback.
const windowsMicrophoneRoute =
  process.platform === 'win32' ? windowsDevMicrophoneRoute(repoRoot) : null

// W198: where the run is, for the one-line outcome (record-latency-outcome.mjs).
let phase = 'start'
let steppedDownTo = null

function fail(message) {
  throw new Error(`record-latency smoke FAIL: ${message}`)
}

function positiveInteger(raw, name) {
  const value = Number(raw)
  if (!Number.isInteger(value) || value <= 0) fail(`--${name} must be a positive integer`)
  return value
}

function optionalPositiveInteger(raw, name) {
  return raw === undefined ? null : positiveInteger(raw, name)
}

function sleep(ms) {
  return new Promise((resolveSleep) => setTimeout(resolveSleep, ms))
}

function log(message) {
  console.log(`record-latency: ${message}`)
}

/**
 * The renderer keeps its capture config in the UI settings store (lib/capture.ts
 * STORAGE_KEYS.captureConfig, plan 220 S1.4b) and merges it over the defaults on load. Seed the
 * requested video profile and reload so the Record path uses it.
 */
async function seedRendererVideoProfile(smoke) {
  if (gpuiApp) {
    // The GPUI app: the same seed through the Studio smoke handler, which
    // merges it over the capture config; no reload is needed.
    await requestSmokeCommand(
      smoke,
      'studio-capture-configure',
      {
        config: {
          video: videoProfile,
          layout: { layoutPreset: 'screen-only' },
          recordEnabled: true,
          streamEnabled: false,
          ...(systemAudio ? { audio: { systemAudioEnabled: true } } : {})
        }
      },
      { timeoutMs }
    )
    return
  }
  await requestSmokeCommand(
    smoke,
    'eval-js',
    {
      code: `
        const settings = await ${UI_SETTINGS_READY_JS};
        const key = 'videorc.captureConfig';
        let current = {};
        try { current = JSON.parse(settings.getItem(key) ?? '{}') ?? {}; } catch {}
        // Screen-only scene: the dev app has no camera permission grant and the
        // renderer auto-selects the first listed camera, which would make the
        // start preflight refuse ("camera preview source produced no frames")
        // whenever any camera device happens to be attached. The synthetic
        // diagnostic pattern replaces the screen, so the scene is fully
        // deterministic.
        const layout = { ...(current.layout ?? {}), layoutPreset: 'screen-only' };
        const seeded = { ...current, video: params.video, layout, recordEnabled: true, streamEnabled: false };
        if (params.systemAudio) seeded.audio = { ...(current.audio ?? {}), systemAudioEnabled: true };
        settings.setItem(key, JSON.stringify(seeded));
        ${RELOAD_KEEPING_SEED_JS}
        return true;
      `,
      video: videoProfile,
      systemAudio
    },
    { timeoutMs }
  )
  // The reload tears the renderer down; give it a moment before the smoke
  // command server is asked for anything else.
  await sleep(2500)
}

/**
 * --real-screen: the Studio's own Screen picker path for the first available
 * DXGI display, Camera Off, full-bleed. Picked explicitly (as
 * smoke:hide-screen:windows does) so every cycle records the same scene.
 */
async function selectRealScreen(smoke) {
  const devices = await request(renderer, timeoutMs, 'devices.list', { ffmpegPath })
  const picked = selectWindowsHideScreen(devices?.devices ?? [])
  if (picked.skip) fail(`BLOCKED: --real-screen needs a DXGI display: ${picked.skip.reason}`)
  const screen = picked.screen
  if (gpuiApp) {
    // The GPUI app: the same picks through the Studio smoke handler.
    await requestSmokeCommand(
      smoke,
      'select-camera-device',
      { off: true, settleMs: 0 },
      { timeoutMs }
    )
    await requestSmokeCommand(
      smoke,
      'select-screen-device',
      { sourceId: screen.id, settleMs: 0 },
      { timeoutMs }
    )
    await requestSmokeCommand(
      smoke,
      'select-layout-preset',
      { preset: 'screen-only', settleMs: 0 },
      { timeoutMs }
    )
    const state = await requestSmokeCommand(smoke, 'studio-scenes-state', {}, { timeoutMs })
    const visual = state?.visual
    if (
      visual?.screenId !== screen.id ||
      visual?.windowId ||
      visual?.cameraOff !== true ||
      visual?.layoutPreset !== 'screen-only'
    ) {
      fail(`could not select ${screen.id} on the GPUI app: ${JSON.stringify(visual)}`)
    }
    return screen
  }
  const evaluate = async (code) => {
    const response = await requestSmokeCommand(smoke, 'eval-js', { code }, { timeoutMs })
    return response && typeof response === 'object' && 'result' in response
      ? response.result
      : response
  }
  await requestSmokeCommand(
    smoke,
    'open-tab',
    { tab: 'studio', waitFor: '[data-videorc-preview-card]' },
    { timeoutMs }
  )
  await evaluate(`
    const current = window.__videorcSmokeScenePresets.state();
    window.__videorcSmokeScenePresets.configure({sources: {
      ...current.visual.sources, cameraId: undefined, cameraName: undefined, cameraOff: true
    }});
    return true;
  `)
  await requestSmokeCommand(
    smoke,
    'select-screen-device',
    { sourceId: screen.id, settleMs: 0 },
    { timeoutMs }
  )
  await evaluate(
    `window.__videorcSmokeScenePresets.layout(${JSON.stringify({ layoutPreset: 'screen-only' })}); return true`
  )
  const deadline = Date.now() + timeoutMs
  let last = null
  while (Date.now() < deadline) {
    try {
      last = await evaluate(scenePresetStateReadCode)
    } catch (error) {
      if (!/not ready|destroyed|navigation|context/i.test(String(error))) throw error
    }
    const sources = last?.visual?.sources
    if (
      sources?.screenId === screen.id &&
      !sources.windowId &&
      sources.cameraOff === true &&
      last.visual.layout?.layoutPreset === 'screen-only'
    ) {
      return screen
    }
    await sleep(100)
  }
  fail(`timed out selecting ${screen.id}; last renderer sources: ${JSON.stringify(last?.visual)}`)
}

/** Best-effort: the renderer's visible start-failure copy, for diagnostics. */
async function describeRendererFailure(smoke) {
  if (gpuiApp) {
    try {
      const state = await requestSmokeCommand(smoke, 'studio-state', {}, { timeoutMs: 5000 })
      const said = [state?.startFailure, state?.lastError].filter(Boolean)
      return said.length > 0 ? ` The Studio says: ${said.join(' | ')}` : ''
    } catch {
      return ''
    }
  }
  try {
    const response = await requestSmokeCommand(
      smoke,
      'eval-js',
      {
        code: `
          const nodes = Array.from(document.querySelectorAll('[role="alert"], [data-sonner-toast], [data-videorc-start-failure]'));
          const texts = nodes.map((node) => node.textContent?.trim()).filter(Boolean).slice(0, 4);
          // Plan 250: what Videorc noticed on its own is behind the bell now.
          const notifications = await (async () => {${READ_NOTIFICATIONS_CODE}})();
          return { texts, notifications };
        `
      },
      { timeoutMs: 5000 }
    )
    const texts = response?.result?.texts
    const said =
      Array.isArray(texts) && texts.length > 0 ? ` Renderer says: ${texts.join(' | ')}` : ''
    return `${said}${describeNotifications(response?.result?.notifications)}`
  } catch {
    return ''
  }
}

/** Plan 181: the ring must be on (a buffer-only session) before a cycle. */
async function waitForReplayBufferOn(label) {
  await waitForBackendState(
    renderer,
    'replay.status',
    (ring) => ring?.state === 'on' && ring?.replayOnly === true,
    `replay buffer on for ${label}`
  )
}

async function waitForBackendState(ws, method, predicate, label) {
  const deadline = Date.now() + timeoutMs
  let last = null
  while (Date.now() < deadline) {
    last = await request(ws, timeoutMs, method)
    if (predicate(last)) return last
    await sleep(100)
  }
  fail(`timed out waiting for ${label}; last ${method}: ${JSON.stringify(last)}`)
}

/** The size a cycle's take is judged at (see judgedTakeCanvas). */
function cycleCanvas({ cycleIndex, sessionId }) {
  const canvas = judgedTakeCanvas({
    explicitWidth,
    explicitHeight,
    scenario: {
      label: `cycle ${cycleIndex}`,
      width: videoProfile.width,
      height: videoProfile.height
    },
    healthEvents: recorder.events
      .filter((record) => record.event === 'health.event')
      .map((record) => record.payload),
    sessionId,
    platform: process.platform
  })
  if (canvas.failure) fail(canvas.failure)
  return canvas
}

async function verifyArtifact({ mp4Path, cycleIndex, sessionId }) {
  if (!mp4Path || !existsSync(mp4Path)) fail(`artifact missing for cycle ${cycleIndex}: ${mp4Path}`)
  const canvas = cycleCanvas({ cycleIndex, sessionId })
  const expectedWidth = canvas.width
  const expectedHeight = canvas.height
  if (canvas.steppedDown) {
    steppedDownTo = `${expectedWidth}x${expectedHeight}`
    log(
      `cycle ${cycleIndex}: the backend recorded ${expectedWidth}x${expectedHeight} instead of ${videoProfile.width}x${videoProfile.height} (recording-output-stepped-down: ${canvas.steppedDown.message}); judged at ${expectedWidth}x${expectedHeight}`
    )
  }
  const [startupReport, qualityReport] = await Promise.all([
    analyzeStartupResolution(mp4Path, {
      ffmpegPath,
      ffprobePath,
      intendedFps,
      ...(expectedWidth ? { expectedWidth } : {}),
      ...(expectedHeight ? { expectedHeight } : {})
    }),
    analyzeRecording(mp4Path, {
      ffmpegPath,
      ffprobePath,
      intendedFps,
      expectAudio: false,
      gates: { requireMotion: false }
    })
  ])
  const [startupPaths, qualityPaths] = await Promise.all([
    writeStartupReports(startupReport, { ffmpegPath, outDir: join(outputDirectory, 'reports') }),
    Promise.resolve(writeReports(qualityReport, { outDir: join(outputDirectory, 'reports') }))
  ])
  if (!startupReport.verdict.pass) {
    fail(
      `cycle ${cycleIndex} startup-resolution gate failed: ${startupReport.verdict.failures.join('; ')} (report: ${startupPaths.mdPath})`
    )
  }
  if (!qualityReport.verdict.pass) {
    fail(
      `cycle ${cycleIndex} recording quality gate failed: ${qualityReport.verdict.failures.join('; ')} (report: ${qualityPaths.mdPath})`
    )
  }
  const { width, height, durationSeconds } = qualityReport.metrics
  if (expectedWidth && expectedHeight && (width !== expectedWidth || height !== expectedHeight)) {
    fail(
      `cycle ${cycleIndex} artifact is ${width}x${height}, expected ${expectedWidth}x${expectedHeight}`
    )
  }
  const durationFailures = evaluateRecordingWallDuration({
    expectedDurationMs: recordingMs,
    actualDurationSeconds: durationSeconds
  })
  if (durationFailures.length > 0) {
    fail(`cycle ${cycleIndex} duration gate failed: ${durationFailures.join('; ')}`)
  }
  return {
    width,
    height,
    durationSeconds,
    ...(canvas.steppedDown
      ? { steppedDownFrom: `${videoProfile.width}x${videoProfile.height}` }
      : {})
  }
}

function timelineSnapshotFor(recorder, key, sessionId) {
  const snapshot = recorder.latestDiagnostics?.payload?.[key]
  if (!snapshot) return null
  if (snapshot.sessionId && snapshot.sessionId !== sessionId) return null
  return snapshot
}

async function runCycle({ cycleIndex, renderer, remote, recorder, smoke }) {
  const cold = cycleIndex === 0
  const cycleLabel = `cycle ${cycleIndex + 1}/${cycles}`
  phase = `${cycleLabel} start`
  const { clickAt, sessionId, startAck, startingRecord, recordingRecord } =
    await startRecordLatencyCycle({
      remote,
      recorder,
      smoke,
      timeoutMs,
      describeRendererFailure,
      fail,
      sleep
    })
  const startTimeline = timelineSnapshotFor(recorder, 'recordingStartTimeline', sessionId)

  await sleep(recordingMs)
  // The latest diagnostics snapshot is from inside this take (they publish
  // about once a second): name the Windows media path it ran on.
  const windowsMediaPath =
    process.platform === 'win32'
      ? windowsMediaPathFrom(recorder.latestDiagnostics?.payload)
      : undefined

  phase = `${cycleLabel} stop`
  const { stopClickAt, terminalRecord, stopAck, stoppingRecord } = await stopRecordLatencyCycle({
    remote,
    recorder,
    smoke,
    sessionId,
    timeoutMs,
    describeRendererFailure,
    fail,
    sleep
  })

  phase = `${cycleLabel} finalization`
  const finalization = await waitForPublishedMp4({
    ws: renderer,
    recorder,
    sessionId,
    idleRecord: terminalRecord,
    finalizationTimeoutMs,
    timeoutMs,
    fail,
    sleep
  })
  // Diagnostics publish is asynchronous; give the last stop snapshot a moment.
  await sleep(300)
  const stopTimeline = timelineSnapshotFor(recorder, 'recordingStopTimeline', sessionId)
  phase = `${cycleLabel} verify`
  const artifact = await verifyArtifact({ mp4Path: finalization.mp4Path, cycleIndex, sessionId })
  const compositor = compositorPathForSession(recorder, sessionId)

  const cycle = {
    index: cycleIndex,
    cold,
    sessionId,
    clickToStartingMs: startingRecord ? round(startingRecord.at - clickAt) : null,
    clickToRecordingMs: round(recordingRecord.at - clickAt),
    clickToAckMs: round(startAck.at - clickAt),
    stopClickToStoppingMs: stoppingRecord ? round(stoppingRecord.at - stopClickAt) : null,
    stopClickToIdleMs: round(terminalRecord.at - stopClickAt),
    stopClickToAckMs: round(stopAck.at - stopClickAt),
    idleToFinalizedMs: round(finalization.finalizedAt - terminalRecord.at),
    finalizationSource: finalization.source,
    mp4Path: finalization.mp4Path,
    compositorPath: compositor.path,
    compositorPathDetail: compositor.detail,
    ...(windowsMediaPath ? { windowsMediaPath } : {}),
    artifact,
    backend: {
      startTimeline,
      stopTimeline,
      startPhases: startTimeline ? timelinePhaseDeltas(startTimeline.marks) : null,
      stopPhases: stopTimeline ? timelinePhaseDeltas(stopTimeline.marks) : null
    }
  }
  log(
    `cycle ${cycleIndex + 1}/${cycles} (${cold ? 'cold' : 'warm'}) ` +
      `start click→starting ${formatMs(cycle.clickToStartingMs)} click→recording ${formatMs(cycle.clickToRecordingMs)} · ` +
      `stop click→stopping ${formatMs(cycle.stopClickToStoppingMs)} click→idle ${formatMs(cycle.stopClickToIdleMs)} · ` +
      `idle→mp4 ${formatMs(cycle.idleToFinalizedMs)} (${finalization.source}) · ${artifact.width}x${artifact.height} ${artifact.durationSeconds.toFixed(2)}s · ` +
      `compositor ${compositor.path ?? 'unknown'}` +
      (windowsMediaPath ? ` · media ${windowsMediaPath.path ?? 'unknown'}` : '')
  )
  return cycle
}

/**
 * Instant-record P4.1: the backend logs whether the live preview compositor
 * was armed in place (`recording-compositor-armed`) or a recording run was
 * started instead (`recording-compositor-restarted`, with the refusal
 * reason). Report-only: both paths are valid, but the armed path is what the
 * warm budget is calibrated against.
 */
function compositorPathForSession(recorder, sessionId) {
  const entry = recorder.events.find(
    (record) =>
      record.event === 'session.log' &&
      record.payload?.sessionId === sessionId &&
      (record.payload?.code === 'recording-compositor-armed' ||
        record.payload?.code === 'recording-compositor-restarted')
  )
  if (!entry) return { path: null, detail: null }
  return {
    path: entry.payload.code === 'recording-compositor-armed' ? 'armed' : 'restarted',
    detail: entry.payload.message ?? null
  }
}

function round(value) {
  return Number.isFinite(value) ? Math.round(value) : null
}

function gitHead() {
  const result = spawnSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' })
  return result.status === 0 ? result.stdout.trim() : null
}

let stopApp = null
let fixture = null
let renderer = null
let remote = null
let recorder = null
let runError = null
let ringGuardReason = null
const measured = []
try {
  mkdirSync(outputDirectory, { recursive: true })
  if (windowsMicrophoneRoute) {
    log(describeWindowsMicrophoneRoute(windowsMicrophoneRoute))
    if (enforce && windowsMicrophoneRoute.route !== 'capture-worker') {
      fail(
        `BLOCKED: --enforce gates the packaged app's start, but this dev app would measure the DirectShow fallback (${windowsMicrophoneRoute.reason})`
      )
    }
  }
  phase = 'launch'
  const launch = await launchDevApp({
    env: {
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      // --real-screen: never 1, it swaps the screen capture for a synthetic
      // pattern (the D3D11 Record then encodes black after its first frames).
      VIDEORC_SMOKE_PREVIEW_MOTION: realScreen ? '0' : '1',
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_USER_DATA_DIR: userDataDir,
      // The dev app has no microphone permission grant; the renderer still
      // auto-selects a microphone and the CoreAudio open would wait on the OS
      // permission check. Measure the video path honestly instead.
      VIDEORC_SMOKE_DISABLE_NATIVE_MICROPHONE: '1'
    },
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: (line) => {
      if (debug) console.log('[app]', line)
    }
  })
  stopApp = launch.stop
  renderer = await connectBackend(launch.connections['backend-ready'], timeoutMs)
  const smoke = launch.connections['preview-motion-ready']
  recorder = new BackendEventRecorder(renderer, { debug, timeoutMs })

  phase = 'seed'
  const health = await request(renderer, timeoutMs, 'health.ping', { ffmpegPath })
  if (!health?.ffmpeg?.available) {
    fail(health?.ffmpeg?.message ?? 'FFmpeg is unavailable for the latency smoke.')
  }

  await seedRendererVideoProfile(smoke)
  log(
    `seeded renderer video profile ${videoProfile.preset} (${videoProfile.width}x${videoProfile.height}@${videoProfile.fps})${systemAudio ? ' with System audio on' : ''}`
  )

  if (realScreen) {
    // The fresh profile's default source is the primary display; the Clips
    // ring below proves a session runs on it before any cycle. Desktop
    // Duplication only delivers changed frames, so a still desktop would fail
    // the startup repeated-frame gate: the fixture window (#1088) covers the
    // display with an animation that changes every frame.
    fixture = await launchWindowsFixtureWindow({ displayIndex: 0, color: 'blue' })
    const screen = await selectRealScreen(smoke)
    log(`real screen: ${screen.id} (${screen.name}), Camera Off, full-bleed`)
    log(
      `real screen: fixture window ${fixture.ready.hwnd} (pid ${fixture.pid}) animates the primary display; Records take the D3D11 media path when it accepts the scene`
    )
  } else {
    // Arm the renderer-owned test pattern so the Record button has a source, and
    // prove the compositor renders it before measuring anything.
    const compositorBefore = await request(renderer, timeoutMs, 'compositor.status')
    await requestSmokeCommand(smoke, 'enable-synthetic-source', { settleMs: 500 }, { timeoutMs })
    await waitForBackendState(
      renderer,
      'compositor.status',
      (compositor) => syntheticCompositorReady(compositor, compositorBefore),
      'synthetic compositor readiness'
    )
    log('synthetic source live; preview compositor rendering')
  }

  phase = 'remote pairing'
  const { discovery } = await enableRemoteControl(renderer, { timeoutMs })
  remote = await connectRemote(discovery.host, discovery.port, discovery.token, { timeoutMs })
  await waitForRemoteDescribe(remote, { timeoutMs })
  log(`remote surface paired; running ${cycles} record cycle(s) of ${recordingMs}ms`)

  phase = 'clip buffer'
  // The Output switch's own path, through the renderer's smoke hook: on at
  // the measured length (the default already armed it), or off for the bare
  // baseline.
  if (gpuiApp) {
    const armed = await requestSmokeCommand(
      smoke,
      'studio-replay-buffer',
      { armed: replayBuffer, seconds: REPLAY_BUFFER_SECONDS },
      { timeoutMs }
    )
    if (armed?.armed !== replayBuffer)
      fail(`the clip buffer did not switch: ${JSON.stringify(armed)}`)
  } else {
    await waitForRendererHook(smoke, '__videorcSmokeSetReplayBuffer', { timeoutMs })
    const switched = await requestSmokeCommand(
      smoke,
      'eval-js',
      {
        code: `return window.__videorcSmokeSetReplayBuffer?.(${replayBuffer}, ${REPLAY_BUFFER_SECONDS}) ?? null`
      },
      { timeoutMs }
    )
    if (switched?.result !== true) fail('the renderer has no clip buffer smoke hook')
  }
  // Plan 181's guard: on a software encoder (OpenH264, software Media
  // Foundation, x264) the backend refuses the automatic ring and says why in
  // replay.status. The buffer-only handover cannot be measured there; the
  // cycles still run, as bare Records, and the report says so.
  if (replayBuffer) {
    const ring = await waitForBackendState(
      renderer,
      'replay.status',
      (status) => defaultRingVerdict(status) !== null,
      'the clip buffer on, or refused by the software encoder guard'
    )
    const ringVerdict = defaultRingVerdict(ring)
    if (ringVerdict.kind === 'guarded') {
      ringGuardReason = ringVerdict.reason
      log(
        `SKIP buffer-only handover: the backend keeps the clip buffer off here: ${ringGuardReason}`
      )
      log('cycles run as bare Records from an idle backend')
    } else {
      await waitForReplayBufferOn('the first buffer-only session')
      log(`clip buffer on (${REPLAY_BUFFER_SECONDS} s); every Record hands over from it`)
    }
  }
  const handover = replayBuffer && ringGuardReason === null
  if (!replayBuffer) {
    await waitForBackendState(
      renderer,
      'replay.status',
      (ring) => ring?.state === 'off',
      'the ring off for the bare baseline'
    )
    await waitForBackendState(
      renderer,
      'recording.status',
      (status) => status?.state === 'idle',
      'an idle backend for the bare baseline'
    )
    log('clip buffer off: the bare Record baseline')
  }

  for (let cycleIndex = 0; cycleIndex < cycles; cycleIndex += 1) {
    if (cycleIndex > 0) await sleep(nextCycleDelayMs({ idleGapMs }))
    // With the ring on, a cycle starts from a running buffer-only session,
    // exactly as a gamer's Record does; the re-arm after the previous Stop
    // must have landed first or the handover is not what is measured.
    if (handover) await waitForReplayBufferOn(`cycle ${cycleIndex + 1}'s buffer-only session`)
    else if (ringGuardReason !== null) {
      await waitForBackendState(
        renderer,
        'recording.status',
        (status) => status?.state === 'idle',
        `an idle backend for cycle ${cycleIndex + 1}`
      )
    }
    measured.push(await runCycle({ cycleIndex, renderer, remote, recorder, smoke }))
  }
  phase = 'report'
  if (handover) {
    await waitForReplayBufferOn('the re-armed buffer after the last Stop')
    const ring = await request(renderer, timeoutMs, 'replay.status')
    if (ring?.replayOnly !== true)
      fail(`the ring after the last Stop is not buffer-only: ${JSON.stringify(ring)}`)
  }

  const summary = summarizeRecordCycles(measured)
  const verdict = evaluateRecordLatencyBudget(summary, budgets)
  // What System audio actually did: whether sessions mixed it, or why not
  // (without the dev binary's Screen Recording grant every start reports
  // system-audio-unavailable, and the cycles still measure its start cost).
  const systemAudioEvidence = {
    mixedStatuses: recorder.events.filter(
      (record) =>
        record.event === 'recording.status' &&
        (record.payload?.audioTracks ?? []).some((track) =>
          (track.mixSources ?? []).includes('system-audio')
        )
    ).length,
    unavailable: recorder.events.filter(
      (record) =>
        record.event === 'health.event' && record.payload?.code === 'system-audio-unavailable'
    ).length,
    lost: recorder.events.filter(
      (record) => record.event === 'health.event' && record.payload?.code === 'system-audio-lost'
    ).length
  }
  const warnings = warningEvents(recorder.events)
  const windowsMediaPaths =
    process.platform === 'win32' ? summarizeWindowsMediaPaths(measured) : undefined
  const microphoneRoute = windowsMicrophoneRoute
    ? {
        ...windowsMicrophoneRoute,
        // A present worker can still fail to start and fall back per session.
        workerFallbacks: workerFallbackCount(recorder.events)
      }
    : undefined
  const report = {
    generatedAt: new Date().toISOString(),
    commit: gitHead(),
    host: { hostname: hostname(), osRelease: release(), cpu: cpus()[0]?.model ?? null },
    settings: {
      cycles,
      recordingMs,
      idleGapMs,
      profile: videoProfile.preset,
      intendedFps,
      expectedWidth,
      expectedHeight,
      systemAudio,
      replayBuffer,
      realScreen
    },
    // Asked for, but refused by the software encoder guard: the cycles are
    // bare Records, not buffer-only handovers.
    ...(ringGuardReason !== null
      ? { replayBufferSkipped: { reason: ringGuardReason, cycles: 'bare Record' } }
      : {}),
    systemAudioEvidence: systemAudio ? systemAudioEvidence : undefined,
    microphoneRoute,
    windowsMediaPaths,
    warnings,
    budgets,
    enforce,
    verdict,
    summary,
    cycles: measured
  }
  mkdirSync(dirname(reportPath), { recursive: true })
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`)

  console.log('')
  console.log(formatSummaryTable(summary))
  console.log('')
  const armedCycles = measured.filter((cycle) => cycle.compositorPath === 'armed').length
  const restartedCycles = measured.filter((cycle) => cycle.compositorPath === 'restarted').length
  log(
    `compositor path: ${armedCycles} armed in place, ${restartedCycles} restarted, ${measured.length - armedCycles - restartedCycles} unknown`
  )
  if (windowsMediaPaths) {
    log(
      `windows media path: ${windowsMediaPaths.d3d11} D3D11, ${windowsMediaPaths['cpu-compositor']} CPU compositor, ${windowsMediaPaths.unknown} unknown`
    )
  }
  if (systemAudio) {
    log(
      `system audio: ${systemAudioEvidence.mixedStatuses} mixed status event(s), ${systemAudioEvidence.unavailable} unavailable, ${systemAudioEvidence.lost} lost`
    )
  }
  log(
    warnings.length === 0
      ? 'warnings: none'
      : `warnings: ${warnings.length} (${warnings.map((entry) => `${entry.level} ${entry.code}`).join(', ')})`
  )
  if (microphoneRoute) {
    log(
      `${describeWindowsMicrophoneRoute(microphoneRoute)}; ${microphoneRoute.workerFallbacks} worker fallback(s) this run`
    )
  }
  log(`report written to ${reportPath}`)
  if (enforce && microphoneRoute?.workerFallbacks > 0) {
    fail(
      `--enforce gates the packaged app's start, but ${microphoneRoute.workerFallbacks} session start(s) fell back from the capture worker to DirectShow`
    )
  }
  log(`budgets: ${budgets.calibratedFrom}`)
  if (!verdict.pass) {
    for (const failure of verdict.failures) log(`budget: ${failure}`)
  }
  if (enforce && !verdict.pass) {
    fail(`budgets exceeded (${verdict.failures.length})`)
  }
  log(
    verdict.pass
      ? `PASS${enforce ? ' in enforce mode' : ' (report-only; budgets also met)'}`
      : 'PASS (report-only; budgets NOT met, see above)'
  )
} catch (error) {
  runError = error
  console.error(error instanceof Error ? (error.stack ?? error.message) : String(error))
  process.exitCode = 1
} finally {
  // A teardown failure of the fixture window (--real-screen) fails the run
  // and its outcome line, like the app's own teardown (W198b).
  const fixtureFailures = []
  if (fixture) {
    await stopWindowsFixtureWindow(fixture).catch((error) => {
      console.error(`record-latency: could not stop the fixture window: ${error.message}`)
      fixtureFailures.push({ owner: 'fixture window', error })
      process.exitCode = 1
    })
  }
  const cleanup = await disposeRecordLatencyRun({
    recorder,
    renderer,
    remote,
    stopApp,
    removeProfile: () => removeProfileDir(userDataDir, { label: 'record-latency' })
  })
  for (const failure of cleanup.failures) {
    console.error(
      `record-latency: cleanup failed for ${failure.owner}: ${failure.error?.message ?? failure.error}`
    )
    process.exitCode = 1
  }
  writeOutcome([...fixtureFailures, ...cleanup.failures])
}

/**
 * W198: how the run ended, in one line, next to its records and (on GitHub)
 * as an annotation, so a run whose logs are lost still says why it was red.
 * On a failure the JSON also keeps the cycles measured so far and the Warn and
 * Error events the backend sent, since the full report is only written on a
 * pass.
 */
function writeOutcome(cleanupFailures) {
  const line = recordLatencyOutcomeLine({
    error: runError,
    phase,
    cyclesDone: measured.length,
    cycles,
    ringGuarded: ringGuardReason !== null,
    steppedDown: steppedDownTo,
    cleanupFailures
  })
  const failed = line.startsWith('FAIL')
  try {
    mkdirSync(outputDirectory, { recursive: true })
    writeFileSync(join(outputDirectory, RECORD_LATENCY_OUTCOME_FILE), `${line}\n`)
    writeFileSync(
      join(outputDirectory, RECORD_LATENCY_OUTCOME_JSON),
      `${JSON.stringify(
        {
          outcome: failed ? 'fail' : 'pass',
          line,
          phase,
          commit: gitHead(),
          ringGuardReason,
          steppedDownTo,
          cycles: measured,
          warnings: recorder ? warningEvents(recorder.events) : [],
          lastStatuses: recorder
            ? recorder.events
                .filter((record) => record.event === 'recording.status')
                .slice(-6)
                .map((record) => record.payload)
            : []
        },
        null,
        2
      )}\n`
    )
  } catch (error) {
    console.error(`record-latency: could not write the outcome: ${error.message}`)
  }
  log(`outcome: ${line}`)
  if (failed && process.env.GITHUB_ACTIONS === 'true') {
    console.log(githubAnnotation('error', 'smoke:record-latency', line))
  }
}
