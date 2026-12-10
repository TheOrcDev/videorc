// Configuration, scenario matrix, duration, and diagnostics gates for the GPUI
// `smoke:recording-native-preview` harness (`scripts/gpui-recording-native-preview.mjs`).
// Keeps GPUI honest against Electron's `smoke-recording-native-preview-app.mjs`
// (honoring endurance env vars, 1440p30, layout stress updates, duration, A/V
// skew, and recording stats) with pure helpers that run under `node --test`.
import { evaluateRecordingWallDuration } from './recording-duration-gate.mjs'

/**
 * Electron-only checks in `smoke-recording-native-preview-app.mjs` that do not
 * exist in GPUI. Printed explicitly as named SKIPs in stdout and JSON output.
 */
export const GPUI_RECORDING_NATIVE_PREVIEW_SKIPS = Object.freeze([
  {
    name: 'main-present-pump-reconnect',
    reason:
      'Electron-only: exercises Electron main-process IPC present-pump watchdog/reconnect; GPUI presents directly from its Rust Preview view'
  },
  {
    name: 'electron-renderer-bootstrap-placeholder',
    reason:
      'Electron-only: checks renderer DOM placeholder and preload bridge (inspect-native-preview-bootstrap); GPUI verifies native Metal geometry via preview-window-state and native-preview-surface-status'
  }
])

function positiveNumber(raw, fallback) {
  if (raw === undefined || raw === null || raw === '') return fallback
  const value = Number(raw)
  return Number.isFinite(value) && value > 0 ? value : fallback
}

function nonNegativeInt(raw, fallback) {
  if (raw === undefined || raw === null || raw === '') return fallback
  const value = Math.floor(Number(raw))
  return Number.isFinite(value) && value >= 0 ? value : fallback
}

/**
 * Resolves the GPUI recording-native-preview run configuration from env vars,
 * honoring the same endurance variables `package.json` passes to Electron:
 * `VIDEORC_NATIVE_PREVIEW_RECORDING_MS`, `VIDEORC_NATIVE_PREVIEW_WARMUP_MS`,
 * `VIDEORC_NATIVE_PREVIEW_INCLUDE_1440`, `VIDEORC_NATIVE_PREVIEW_INCLUDE_HIDDEN`,
 * and `VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES`.
 */
export function resolveGpuiRecordingNativePreviewConfig(env = process.env) {
  const recordingMs = positiveNumber(
    env.VIDEORC_NATIVE_PREVIEW_RECORDING_MS ?? env.VIDEORC_RECORDING_NATIVE_PREVIEW_TAKE_MS,
    10000
  )
  const warmupMs = nonNegativeInt(env.VIDEORC_NATIVE_PREVIEW_WARMUP_MS, 1500)
  const include1440 = env.VIDEORC_NATIVE_PREVIEW_INCLUDE_1440 === '1'
  const includeHidden = env.VIDEORC_NATIVE_PREVIEW_INCLUDE_HIDDEN === '1'
  const layoutStressUpdates = nonNegativeInt(env.VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES, 0)
  const layoutStressIntervalMs = positiveNumber(
    env.VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_INTERVAL_MS,
    750
  )
  const minSpeed = positiveNumber(env.VIDEORC_NATIVE_PREVIEW_MIN_SPEED, 0.98)
  const maxSkewMs = positiveNumber(env.VIDEORC_NATIVE_PREVIEW_MAX_AV_SKEW_MS, 250)
  const sourceCompleteScene = env.VIDEORC_NATIVE_PREVIEW_SOURCE_COMPLETE_SCENE === '1'
  const bridgeVideoOutput = env.VIDEORC_ENCODER_BRIDGE_VIDEO_OUTPUT ?? null
  const bridgeVideoToolboxProbe = env.VIDEORC_ENCODER_BRIDGE_VIDEOTOOLBOX_PROBE === '1'
  const reportOnly = env.VIDEORC_NATIVE_PREVIEW_REPORT_ONLY === '1'
  const timeoutMs = positiveNumber(env.VIDEORC_SMOKE_TIMEOUT_MS, 180000)
  const presentBudgetMs = positiveNumber(env.VIDEORC_GPUI_PREVIEW_BUDGET_MS, 20000)
  // Electron's name and meaning (windows.yml): full relaunch-and-measure
  // attempts when the only failures are runner noise. 1 (strict) by default.
  const measurementAttempts = Math.max(
    1,
    nonNegativeInt(env.VIDEORC_NATIVE_PREVIEW_MEASUREMENT_ATTEMPTS, 1)
  )

  const scenarios = [
    ...(include1440
      ? [
          {
            label: 'gpui-native-preview-1440p30',
            width: 2560,
            height: 1440,
            fps: 30,
            bitrateKbps: 8000,
            previewVisible: true
          }
        ]
      : []),
    {
      label: 'gpui-native-preview-1080p30',
      width: 1920,
      height: 1080,
      fps: 30,
      bitrateKbps: 6000,
      previewVisible: true
    },
    ...(includeHidden
      ? [
          {
            label: 'gpui-native-preview-hidden-1080p30',
            width: 1920,
            height: 1080,
            fps: 30,
            bitrateKbps: 6000,
            previewVisible: false
          }
        ]
      : [])
  ]

  return {
    timeoutMs,
    presentBudgetMs,
    recordingMs,
    warmupMs,
    include1440,
    includeHidden,
    layoutStressUpdates,
    layoutStressIntervalMs,
    minSpeed,
    maxSkewMs,
    sourceCompleteScene,
    bridgeVideoOutput,
    bridgeVideoToolboxProbe,
    reportOnly,
    measurementAttempts,
    scenarios
  }
}

// The take's canvas after a Windows step-down: shared with record-latency.
export {
  RECORDING_OUTPUT_STEPPED_DOWN_CODE,
  resolveTakeCanvas as resolveGpuiTakeCanvas
} from './recording-step-down.mjs'

/** Above this a freeze fails on every attempt, runner or not (issue #2700's ceiling). */
export const RUNNER_NOISE_MAX_FREEZE_MS = 250

/**
 * Whether a final-file analyzer verdict failed only on a short freeze or
 * repeated-frame burst (a shared runner's CPU stall), at most
 * {@link RUNNER_NOISE_MAX_FREEZE_MS}. Such a take may be re-measured on a
 * fresh launch; a real hitch fails every attempt. Pure.
 */
export function finalFileFailedOnlyOnRunnerNoise(report, fps) {
  const failures = report?.verdict?.failures ?? []
  if (report?.verdict?.pass !== false || failures.length === 0) return false
  if (
    !failures.every((f) =>
      /^(freeze segment \d+ms exceeds|repeated-frame burst of \d+ consecutive)/.test(f)
    )
  ) {
    return false
  }
  const metrics = report.metrics ?? {}
  const freezeMs = metrics.longestCorroboratedFreezeMs ?? metrics.longestFreezeMs ?? 0
  const burstMs = ((metrics.maxRepeatedFrameRun ?? 0) * 1000) / fps
  return freezeMs <= RUNNER_NOISE_MAX_FREEZE_MS && burstMs <= RUNNER_NOISE_MAX_FREEZE_MS
}

/**
 * Evaluates wall-clock recording duration against the requested take length,
 * matching Electron's `assertRecordingDurationHealthy` (`evaluateRecordingWallDuration`
 * plus the +/-1.5 s tolerance check).
 */
export function evaluateGpuiRecordingDuration({
  scenarioLabel,
  durationSeconds,
  expectedDurationMs,
  toleranceSeconds = 1.5
}) {
  const hardFailures = []
  const toleranceFailures = []
  if (!Number.isFinite(durationSeconds)) {
    hardFailures.push(`[${scenarioLabel}] Final recording duration was unavailable.`)
    return { hardFailures, toleranceFailures }
  }
  const wallFailures = evaluateRecordingWallDuration({
    expectedDurationMs,
    actualDurationSeconds: durationSeconds
  })
  for (const msg of wallFailures) {
    hardFailures.push(`[${scenarioLabel}] ${msg}`)
  }
  const expectedSeconds = expectedDurationMs / 1000
  if (
    durationSeconds < expectedSeconds - toleranceSeconds ||
    durationSeconds > expectedSeconds + toleranceSeconds
  ) {
    toleranceFailures.push(
      `[${scenarioLabel}] Final recording duration ${durationSeconds.toFixed(2)}s was outside ${expectedSeconds.toFixed(2)}s +/- ${toleranceSeconds.toFixed(2)}s.`
    )
  }
  return { hardFailures, toleranceFailures }
}

const formatNum = (value) => (typeof value === 'number' && Number.isFinite(value) ? value.toFixed(2) : 'n/a')

/**
 * Mirrors Electron's `assertStatsHealthyStrict` for GPUI takes so recording
 * diagnostics (speed, FPS, dropped frames, Metal targets, mic drops,
 * maintenance/duplicate samples, hidden-preview silence) are enforced equally.
 */
export function evaluateGpuiRecordingStats({
  scenario,
  stats,
  startupReport = null,
  recordingReport = null,
  minSpeed = 0.98,
  warmupMs = 1500,
  expectNativeMetalPreview = true,
  previewExpected = true
}) {
  const failures = []
  const warnings = []
  const label = scenario.label
  const startupPassed = startupReport?.verdict?.pass === true
  const recordingPassed = recordingReport?.verdict?.pass === true

  if (stats.minSpeed === null || stats.minSpeed === undefined) {
    failures.push(`[${label}] No encoder speed diagnostics were captured after ${warmupMs}ms warm-up.`)
  } else if (stats.minSpeed < minSpeed) {
    const msg = `[${label}] Encoder speed ${formatNum(stats.minSpeed)}x fell below ${minSpeed}x.`
    if (startupPassed && recordingPassed) {
      warnings.push(`${msg} Decoded startup and final-file gates passed.`)
    } else {
      failures.push(msg)
    }
  }

  const minFps = scenario.fps * 0.9
  if (stats.minFps === null || stats.minFps === undefined) {
    failures.push(`[${label}] No FPS diagnostics were captured after ${warmupMs}ms warm-up.`)
  } else if (stats.minFps < minFps) {
    const msg = `[${label}] FPS ${formatNum(stats.minFps)} fell below ${formatNum(minFps)}.`
    if (startupPassed && recordingPassed) {
      warnings.push(`${msg} Decoded startup and final-file gates passed.`)
    } else {
      failures.push(msg)
    }
  }

  if ((stats.droppedFrames ?? 0) > 0) {
    failures.push(`[${label}] FFmpeg reported ${stats.droppedFrames} dropped frame(s).`)
  }
  if (expectNativeMetalPreview && previewExpected && (stats.maxEncoderBridgeMetalTargetFrames ?? 0) <= 0) {
    failures.push(
      `[${label}] Recording diagnostics never observed IOSurface-backed Metal target frames.`
    )
  }
  if ((stats.micDroppedFrames ?? 0) > 0) {
    failures.push(`[${label}] Native microphone reported ${stats.micDroppedFrames} dropped frame(s).`)
  }
  if ((stats.maintenanceSamples ?? 0) > 0) {
    failures.push(
      `[${label}] Recording overlapped ${stats.maintenanceSamples} maintenance FFmpeg sample(s).`
    )
  }
  if ((stats.duplicateCaptureSamples ?? 0) > 0) {
    failures.push(
      `[${label}] Recording reported ${stats.duplicateCaptureSamples} duplicate capture diagnostic sample(s).`
    )
  }

  if (previewExpected === false) {
    if ((stats.nativePreviewSamples ?? 0) > 0) {
      failures.push(
        `[${label}] Hidden-preview recording still reported ${stats.nativePreviewSamples} live preview sample(s).`
      )
    }
    const stale = [
      ['previewPresentFps', stats.minPreviewPresentFps],
      ['previewInputToPresentLatencyP95Ms', stats.maxPreviewInputToPresentLatencyP95Ms],
      ['previewInputToPresentLatencyP99Ms', stats.maxPreviewInputToPresentLatencyP99Ms],
      ['previewCompositorFrameLag', stats.maxPreviewCompositorFrameLag],
      ['previewRenderFrameTimeP95Ms', stats.maxPreviewRenderFrameTimeP95Ms]
    ].filter(([, value]) => value !== null && value !== undefined)
    if (stale.length > 0) {
      failures.push(
        `[${label}] Hidden-preview diagnostics retained stale preview metrics: ${stale.map(([name, value]) => `${name}=${value}`).join(', ')}.`
      )
    }
  }

  return { failures, warnings }
}
