// Plan 260 Phase 3 (L6): `smoke:recording-native-preview` on the GPUI app
// (VIDEORC_APP=gpui; scripts/smoke-recording-native-preview-app.mjs hands over
// here). Electron's promise: during a take the native preview keeps presenting
// the current scene, and the recording passes startup-resolution, final-file,
// duration, A/V skew, and recording diagnostics gates.
//
// Honors the same endurance & probe env vars as Electron:
// - VIDEORC_NATIVE_PREVIEW_RECORDING_MS (fallback: VIDEORC_RECORDING_NATIVE_PREVIEW_TAKE_MS, 10000)
// - VIDEORC_NATIVE_PREVIEW_WARMUP_MS (default 1500)
// - VIDEORC_NATIVE_PREVIEW_INCLUDE_1440=1 (adds 2560x1440@30 ahead of 1080p30)
// - VIDEORC_NATIVE_PREVIEW_INCLUDE_HIDDEN=1 (adds closed-Preview 1080p30 take)
// - VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES (and _INTERVAL_MS)
// - VIDEORC_NATIVE_PREVIEW_MIN_SPEED / _MAX_AV_SKEW_MS
// - VIDEORC_NATIVE_PREVIEW_SOURCE_COMPLETE_SCENE=1
// - VIDEORC_ENCODER_BRIDGE_VIDEOTOOLBOX_PROBE / _VIDEO_OUTPUT
// - VIDEORC_NATIVE_PREVIEW_REPORT_ONLY=1 (analyzer/stats/variant gates warn instead of failing)

import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdtemp, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, relative, resolve } from 'node:path'

import {
  describePreview,
  enableTestPattern,
  launchGpuiApp,
  sleep,
  waitUntil
} from './lib/gpui-preview-probe.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { endedTakeStatus, takeEnded, takeStarted } from './lib/take-status.mjs'
import { analyzeRecording, writeReports } from './lib/recording-analyzer.mjs'
import {
  analyzeStartupResolution,
  writeStartupReports
} from './lib/startup-resolution-analyzer.mjs'
import {
  arrivalStampedNote,
  bridgeOutputStampsByArrival,
  duplicatePtsGatesForBridgeOutput
} from './lib/bridge-output-timestamps.mjs'
import { assertEncoderBridgeVideoOutputHealthy } from './lib/encoder-bridge-output-gates.mjs'
import { summarizeNativePreviewRecordingDiagnostics } from './lib/native-preview-diagnostics.mjs'
import { assertSourceCompleteCompositorHealthy } from './lib/native-preview-source-gates.mjs'
import {
  GPUI_RECORDING_NATIVE_PREVIEW_SKIPS,
  evaluateGpuiRecordingDuration,
  evaluateGpuiRecordingStats,
  resolveGpuiRecordingNativePreviewConfig
} from './lib/gpui-recording-native-preview-config.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'
import { continuity, continuityFailures } from './gpui-preview-interaction-stress.mjs'
import { geometryAligned } from './gpui-preview-window-probe.mjs'

const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const LAYOUT = {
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
}
const STRESS_CORNERS = ['top-left', 'bottom-left', 'top-right', 'bottom-right']

/**
 * Each scene revision the compositor rendered, and how long the preview took
 * to present it (null when it never did). Pure.
 */
export function sceneCatchUp(compositorSamples, previewSamples) {
  const firstSeen = new Map()
  for (const sample of compositorSamples) {
    const revision = sample.frameSceneRevision
    if (typeof revision === 'number' && !firstSeen.has(revision)) firstSeen.set(revision, sample.at)
  }
  return [...firstSeen].map(([revision, at]) => {
    const shown = previewSamples.find(
      (sample) =>
        typeof sample.scene === 'number' && sample.scene >= revision && sample.at >= at - 50
    )
    return { revision, lagMs: shown ? Math.max(0, shown.at - at) : null }
  })
}

function runProcess(command, args) {
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn(command, args)
    let stdout = ''
    let stderr = ''
    child.stdout.setEncoding('utf8')
    child.stderr.setEncoding('utf8')
    child.stdout.on('data', (chunk) => {
      stdout += chunk
    })
    child.stderr.on('data', (chunk) => {
      stderr += chunk
    })
    child.on('error', rejectRun)
    child.on('exit', (code) => resolveRun({ status: code ?? 1, stdout, stderr }))
  })
}

async function audioVideoSkewMs(outputPath) {
  const probe = await runProcess(ffprobePath, [
    '-v',
    'error',
    '-show_entries',
    'stream=codec_type,duration',
    '-show_entries',
    'format=duration',
    '-of',
    'json',
    outputPath
  ])
  if (probe.status !== 0) {
    throw new Error(`ffprobe failed for ${outputPath}: ${probe.stderr.trim()}`)
  }
  const parsed = JSON.parse(probe.stdout)
  const formatDuration = Number(parsed.format?.duration)
  const durations = new Map()
  for (const stream of parsed.streams ?? []) {
    const duration = Number(stream.duration)
    if (Number.isFinite(duration)) durations.set(stream.codec_type, duration)
  }
  const video = durations.get('video') ?? formatDuration
  const audio = durations.get('audio') ?? formatDuration
  if (!Number.isFinite(video) || !Number.isFinite(audio)) {
    throw new Error(`Could not read audio/video durations from ${outputPath}.`)
  }
  return Math.abs(video - audio) * 1000
}

async function assertSameRunningSession(rpc, sessionId, label) {
  const status = await rpc('recording.status')
  if (status?.sessionId !== sessionId || status?.state !== 'recording') {
    throw new Error(
      `[${label}] Layout update restarted or stopped recording: expected ${sessionId}/recording, got ${status?.sessionId}/${status?.state}.`
    )
  }
}

async function analyzeAndGateTake({
  scenario,
  output,
  stateDir,
  expectedDurationMs,
  stats,
  config,
  expectNativeMetalPreview,
  failures,
  notes
}) {
  const label = scenario.label
  const failOrWarn = (message) => {
    if (config.reportOnly) notes.push(`[report-only] ${message}`)
    else failures.push(message)
  }

  if (!output || !existsSync(output)) {
    failures.push(`[${label}] the take's file is missing: ${output}`)
    return null
  }
  if (relative(stateDir, output).startsWith('..')) {
    failures.push(`[${label}] the take left the smoke's folder: ${output}`)
    return null
  }

  // Duplicate PTS: exactly zero where each frame carries VideoToolbox's own
  // PTS (the default MPEG-TS output); reported, not gated, for the Annex-B
  // diagnostic output, where FFmpeg stamps frames on arrival.
  const recordingGates = {
    requireMotion: true,
    ...duplicatePtsGatesForBridgeOutput(config.bridgeVideoOutput)
  }
  const [startupReport, quality] = await Promise.all([
    analyzeStartupResolution(output, {
      ffmpegPath,
      ffprobePath,
      expectedWidth: scenario.width,
      expectedHeight: scenario.height,
      intendedFps: scenario.fps,
      gates: { requireMotion: true }
    }),
    analyzeRecording(output, {
      ffmpegPath,
      ffprobePath,
      intendedFps: scenario.fps,
      expectAudio: true,
      microphoneAvailable: false,
      gates: recordingGates
    })
  ])
  const [startupReports, qualityReports] = await Promise.all([
    writeStartupReports(startupReport, { ffmpegPath }),
    Promise.resolve(writeReports(quality))
  ])

  if (bridgeOutputStampsByArrival(config.bridgeVideoOutput)) {
    notes.push(
      `[${label}] ${arrivalStampedNote(quality.metrics.duplicatePtsCount, quality.metrics.maxDuplicatePtsRun)}`
    )
  }
  if (!startupReport.verdict.pass) {
    failOrWarn(
      `[${label}] startup analyzer failed: ${startupReport.verdict.failures.join('; ')} (${startupReports.mdPath})`
    )
  }
  if (!quality.verdict.pass) {
    failOrWarn(
      `[${label}] final-file analyzer failed: ${quality.verdict.failures.join('; ')} (${qualityReports.mdPath})`
    )
  }

  const durationResult = evaluateGpuiRecordingDuration({
    scenarioLabel: label,
    durationSeconds: quality.metrics.durationSeconds,
    expectedDurationMs
  })
  for (const msg of durationResult.hardFailures) failures.push(msg)
  for (const msg of durationResult.toleranceFailures) failOrWarn(msg)

  const statsResult = evaluateGpuiRecordingStats({
    scenario,
    stats,
    startupReport,
    recordingReport: quality,
    minSpeed: config.minSpeed,
    warmupMs: config.warmupMs,
    expectNativeMetalPreview,
    previewExpected: scenario.previewVisible !== false
  })
  for (const warning of statsResult.warnings) notes.push(warning)
  for (const msg of statsResult.failures) failOrWarn(msg)

  const skewMs = await audioVideoSkewMs(output)
  if (skewMs > config.maxSkewMs) {
    failOrWarn(
      `[${label}] Audio/video duration skew ${skewMs.toFixed(1)}ms exceeded ${config.maxSkewMs}ms.`
    )
  }

  const variantGate = (gateName, check) => {
    try {
      check()
    } catch (error) {
      failOrWarn(`[${label}] ${gateName}: ${error.message}`)
    }
  }
  if (config.sourceCompleteScene) {
    variantGate('source-complete scene', () =>
      assertSourceCompleteCompositorHealthy({
        scenarioLabel: label,
        stats,
        sourceComplete: true,
        allowSyntheticSourceOnly: true,
        requiredLiveSourceKinds: []
      })
    )
  }
  if (config.bridgeVideoToolboxProbe || config.bridgeVideoOutput) {
    variantGate('encoder bridge output', () =>
      assertEncoderBridgeVideoOutputHealthy({
        scenarioLabel: label,
        stats,
        videoOutput: config.bridgeVideoOutput ?? 'videotoolbox-h264-mpegts'
      })
    )
  }

  return {
    output,
    durationSeconds: quality.metrics.durationSeconds,
    expectedDurationMs,
    skewMs,
    startupReportPath: startupReports.mdPath,
    qualityReportPath: qualityReports.mdPath,
    stats
  }
}

async function runVisibleTake({
  scenario,
  config,
  command,
  rpc,
  state,
  presenting,
  canFloat,
  stateDir,
  takeStats,
  expectNativeMetalPreview,
  failures,
  notes
}) {
  const label = scenario.label
  const video = {
    preset: 'custom',
    width: scenario.width,
    height: scenario.height,
    fps: scenario.fps,
    bitrateKbps: scenario.bitrateKbps
  }
  await command('studio-capture-configure', { config: { video } })
  const preview = []
  const compositor = []
  let sampling = true
  const samplers = [
    (async () => {
      while (sampling) {
        const at = Date.now()
        const surface = await command('native-preview-surface-status').catch(() => null)
        const seen = await state().catch(() => null)
        preview.push({
          at,
          presented: surface?.presentedFrameId ?? null,
          phase: seen?.phase ?? null,
          scene: surface?.presentedSceneRevision ?? null
        })
        await sleep(100)
      }
    })(),
    (async () => {
      while (sampling) {
        const at = Date.now()
        const status = await rpc('compositor.status').catch(() => null)
        compositor.push({ at, frameSceneRevision: status?.frameSceneRevision ?? null })
        await sleep(250)
      }
    })()
  ]

  let started
  let stopped
  let takeStartedAt = 0
  let takeStopRequestedAt = 0
  let appliedUpdates = 0
  try {
    await command('studio-record')
    started = await waitUntil(
      `[${label}] the take never started`,
      () => rpc('recording.status'),
      takeStarted,
      { budgetMs: 15000, everyMs: 200 }
    )
    takeStartedAt = Date.now()
    const totalLayoutUpdates = Math.max(2, config.layoutStressUpdates)
    const third = Math.round(config.recordingMs / 3)
    let floated = false
    let redocked = false

    const applyLayoutUpdate = async (index) => {
      const corner = STRESS_CORNERS[index % STRESS_CORNERS.length]
      await rpc('scene.layout.apply_preview', {
        sources: { testPattern: true },
        layout: { ...LAYOUT, cameraCorner: corner },
        video
      })
      await assertSameRunningSession(rpc, started.value.sessionId, label)
      appliedUpdates += 1
    }

    if (config.layoutStressUpdates > 0) {
      for (let i = 0; i < totalLayoutUpdates; i += 1) {
        await sleep(config.layoutStressIntervalMs)
        await applyLayoutUpdate(i)
        const elapsed = Date.now() - takeStartedAt
        if (canFloat && !floated && elapsed >= third) {
          floated = true
          await command('preview-window-open')
          await waitUntil(
            `[${label}] the Preview window never presented`,
            state,
            (seen) => seen?.floatingOpen && presenting(seen),
            { budgetMs: 10000, label: describePreview }
          )
          await geometryAligned(command, `${label} floating during the take`).catch((error) =>
            failures.push(error.message)
          )
        } else if (canFloat && floated && !redocked && elapsed >= 2 * third) {
          redocked = true
          await command('preview-window-close')
          await waitUntil(
            `[${label}] the Preview never docked back`,
            state,
            (seen) => seen?.mode === 'docked' && presenting(seen),
            { budgetMs: 10000, label: describePreview }
          )
          await geometryAligned(command, `${label} docked back during the take`).catch((error) =>
            failures.push(error.message)
          )
        }
      }
      if (canFloat && !floated) {
        floated = true
        await command('preview-window-open')
        await waitUntil(
          `[${label}] the Preview window never presented`,
          state,
          (seen) => seen?.floatingOpen && presenting(seen),
          { budgetMs: 10000, label: describePreview }
        )
        await geometryAligned(command, `${label} floating during the take`).catch((error) =>
          failures.push(error.message)
        )
      }
      if (canFloat && floated && !redocked) {
        redocked = true
        await command('preview-window-close')
        await waitUntil(
          `[${label}] the Preview never docked back`,
          state,
          (seen) => seen?.mode === 'docked' && presenting(seen),
          { budgetMs: 10000, label: describePreview }
        )
        await geometryAligned(command, `${label} docked back during the take`).catch((error) =>
          failures.push(error.message)
        )
      }
      const remainingMs = config.recordingMs - (Date.now() - takeStartedAt)
      if (remainingMs > 0) await sleep(remainingMs)
    } else {
      await sleep(third)
      await applyLayoutUpdate(0)
      if (canFloat) {
        await command('preview-window-open')
        await waitUntil(
          `[${label}] the Preview window never presented`,
          state,
          (seen) => seen?.floatingOpen && presenting(seen),
          { budgetMs: 10000, label: describePreview }
        )
        await geometryAligned(command, `${label} floating during the take`).catch((error) =>
          failures.push(error.message)
        )
      }
      await sleep(third)
      await applyLayoutUpdate(1)
      if (canFloat) {
        await command('preview-window-close')
        await waitUntil(
          `[${label}] the Preview never docked back`,
          state,
          (seen) => seen?.mode === 'docked' && presenting(seen),
          { budgetMs: 10000, label: describePreview }
        )
        await geometryAligned(command, `${label} docked back during the take`).catch((error) =>
          failures.push(error.message)
        )
      }
      const remainingMs = config.recordingMs - (Date.now() - takeStartedAt)
      if (remainingMs > 0) await sleep(remainingMs)
    }

    takeStopRequestedAt = Date.now()
    await command('studio-stop')
    stopped = await waitUntil(
      `[${label}] the take never stopped`,
      () => rpc('recording.status'),
      (status) => takeEnded(started.value.sessionId, status),
      { budgetMs: 60000, everyMs: 250 }
    )
    stopped = { ...stopped, value: endedTakeStatus(started.value, stopped.value) }
  } finally {
    sampling = false
    await Promise.all(samplers)
  }

  const judged = continuity(preview)
  failures.push(...continuityFailures(`${label} during the take`, judged))
  const lags = sceneCatchUp(compositor, preview)
  for (const { revision, lagMs } of lags) {
    if (lagMs === null || lagMs > 2000) {
      failures.push(
        `[${label}] scene ${revision}: the preview ${lagMs === null ? 'never showed it' : `took ${lagMs} ms`}`
      )
    }
  }

  const output = await resolveFinalRecordingPath({
    started: started.value,
    stopped: stopped.value,
    timeoutMs: 60000
  }).catch(() => stopped.value?.outputPath ?? started.value?.outputPath)
  const expectedDurationMs = takeStopRequestedAt - takeStartedAt
  const stats = takeStats(scenario, takeStartedAt, takeStopRequestedAt)
  const analysis = await analyzeAndGateTake({
    scenario,
    output,
    stateDir,
    expectedDurationMs,
    stats,
    config,
    expectNativeMetalPreview,
    failures,
    notes
  })

  console.log(
    `gpui-recording-native-preview [${label}]: ${scenario.width}x${scenario.height}@${scenario.fps}, ` +
      `duration ${analysis?.durationSeconds?.toFixed(2) ?? 'n/a'}s (requested ${(expectedDurationMs / 1000).toFixed(2)}s), ` +
      `A/V skew ${analysis?.skewMs?.toFixed(1) ?? 'n/a'}ms, layout updates ${appliedUpdates}, ` +
      `still <= ${judged.longestStillMs} ms, +${judged.advance} frames, phases [${judged.phases.join(', ')}], ` +
      `scenes ${lags.map((lag) => `${lag.revision}:${lag.lagMs ?? 'never'}ms`).join(' ')}`
  )
  return { label, scenario, appliedUpdates, judged, lags, analysis, preview, compositor }
}

async function runHiddenTake({
  scenario,
  config,
  command,
  rpc,
  state,
  stateDir,
  takeStats,
  expectNativeMetalPreview,
  failures,
  notes
}) {
  const label = scenario.label
  const video = {
    preset: 'custom',
    width: scenario.width,
    height: scenario.height,
    fps: scenario.fps,
    bitrateKbps: scenario.bitrateKbps
  }
  await command('studio-capture-configure', { config: { video } })
  await command('preview-toggle-open')
  await waitUntil('the Preview never closed', state, (seen) => seen?.closed === true, {
    budgetMs: 10000,
    label: describePreview
  })
  const presentedBefore = (await command('native-preview-surface-status').catch(() => null))
    ?.presentedFrameId
  const presented = []
  let sampling = true
  const sampler = (async () => {
    while (sampling) {
      const surface = await command('native-preview-surface-status').catch(() => null)
      presented.push(surface?.presentedFrameId ?? null)
      await sleep(200)
    }
  })()
  let started
  let stopped
  let startedAt = 0
  let stopRequestedAt = 0
  try {
    await command('studio-record')
    started = await waitUntil(
      `[${label}] the take never started`,
      () => rpc('recording.status'),
      takeStarted,
      { budgetMs: 15000, everyMs: 200 }
    )
    startedAt = Date.now()
    await sleep(config.recordingMs)
    stopRequestedAt = Date.now()
    await command('studio-stop')
    stopped = await waitUntil(
      `[${label}] the take never stopped`,
      () => rpc('recording.status'),
      (status) => takeEnded(started.value.sessionId, status),
      { budgetMs: 60000, everyMs: 250 }
    )
    stopped = { ...stopped, value: endedTakeStatus(started.value, stopped.value) }
  } finally {
    sampling = false
    await sampler
  }

  const advanced = presented.filter(
    (id) => typeof id === 'number' && typeof presentedBefore === 'number' && id > presentedBefore
  )
  if (advanced.length > 0) {
    failures.push(
      `[${label}] the closed Preview presented frames during the take (${presentedBefore} -> ${Math.max(...advanced)})`
    )
  }
  const output = await resolveFinalRecordingPath({
    started: started.value,
    stopped: stopped.value,
    timeoutMs: 60000
  }).catch(() => stopped.value?.outputPath ?? started.value?.outputPath)
  const expectedDurationMs = stopRequestedAt - startedAt
  const stats = takeStats(scenario, startedAt, stopRequestedAt)
  const analysis = await analyzeAndGateTake({
    scenario,
    output,
    stateDir,
    expectedDurationMs,
    stats,
    config,
    expectNativeMetalPreview,
    failures,
    notes
  })
  notes.push(
    `[${label}] presented frame stayed at ${presentedBefore}; ${stats.nativePreviewSamples ?? 0} live preview sample(s)`
  )
  await command('preview-toggle-open')
  return { label, scenario, analysis, presentedBefore }
}

export async function runGpuiRecordingNativePreview() {
  const config = resolveGpuiRecordingNativePreviewConfig(process.env)
  const expectNativeMetalPreview =
    process.env.VIDEORC_EXPECT_NATIVE_METAL_PREVIEW === '1' ||
    (process.env.VIDEORC_EXPECT_NATIVE_METAL_PREVIEW !== '0' && process.platform === 'darwin')
  const stateDir = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
      (await mkdtemp(join(tmpdir(), 'videorc-gpui-recording-native-preview-')))
  )
  const failures = []
  const notes = []
  const scenarioResults = []
  for (const skip of GPUI_RECORDING_NATIVE_PREVIEW_SKIPS) {
    console.log(`gpui-recording-native-preview: SKIP ${skip.name} - ${skip.reason}`)
  }

  const { app, command } = await launchGpuiApp({
    stateDir,
    timeoutMs: config.timeoutMs,
    verbose: process.env.VIDEORC_SMOKE_VERBOSE === '1'
  })
  const ws = await connectBackend(app.connections['backend-ready'], config.timeoutMs)
  const rpc = (method, params = {}) => request(ws, 15000, method, params)
  const diagnostics = []
  const surfaceSamples = []
  ws.addEventListener('message', (event) => {
    try {
      const message = JSON.parse(event.data)
      if (message.event === 'diagnostics.stats') {
        diagnostics.push({ ...message.payload, receivedAt: Date.now() })
      } else if (message.event === 'preview.surface.status') {
        surfaceSamples.push({ ...message.payload, receivedAt: Date.now() })
      }
    } catch {
      // Not an event.
    }
  })
  const takeStats = (scenario, startedAt, stopRequestedAt) =>
    summarizeNativePreviewRecordingDiagnostics(diagnostics, {
      targetFps: scenario.fps,
      startedAt,
      stopRequestedAt,
      warmupMs: config.warmupMs,
      previewSurfaceSamples: surfaceSamples
    })
  const state = () => command('preview-window-state')
  const presenting = (seen) => seen?.phase === 'presenting' && seen?.closed !== true

  try {
    await enableTestPattern(command)
    await waitUntil('the preview never presented', state, presenting, {
      budgetMs: config.presentBudgetMs,
      label: describePreview
    })
    const canFloat = (await state())?.canFloat === true

    for (const scenario of config.scenarios) {
      diagnostics.length = 0
      surfaceSamples.length = 0
      if (scenario.previewVisible === false) {
        scenarioResults.push(
          await runHiddenTake({
            scenario,
            config,
            command,
            rpc,
            state,
            stateDir,
            takeStats,
            expectNativeMetalPreview,
            failures,
            notes
          })
        )
      } else {
        scenarioResults.push(
          await runVisibleTake({
            scenario,
            config,
            command,
            rpc,
            state,
            presenting,
            canFloat,
            stateDir,
            takeStats,
            expectNativeMetalPreview,
            failures,
            notes
          })
        )
      }
    }
  } catch (error) {
    failures.push(error?.message ?? String(error))
  } finally {
    ws.close()
    await app.stop()
    await writeFile(
      join(stateDir, 'gpui-recording-native-preview.json'),
      JSON.stringify(
        {
          platform: process.platform,
          config,
          skips: GPUI_RECORDING_NATIVE_PREVIEW_SKIPS,
          failures,
          notes,
          scenarios: scenarioResults.map(({ preview: _p, compositor: _c, ...rest }) => rest)
        },
        null,
        2
      )
    )
  }
  for (const note of notes) console.log(`gpui-recording-native-preview: note - ${note}`)
  for (const failure of failures) console.log(`gpui-recording-native-preview: FAIL - ${failure}`)
  console.log(
    `gpui-recording-native-preview: ${failures.length ? `FAIL (${failures.length})` : 'PASS'}`
  )
  return failures.length ? 1 : 0
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runGpuiRecordingNativePreview().then(
    (code) => {
      process.exitCode = code
    },
    (error) => {
      console.error(error?.stack ?? String(error))
      process.exitCode = 1
    }
  )
}
