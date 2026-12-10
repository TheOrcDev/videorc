import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  GPUI_RECORDING_NATIVE_PREVIEW_SKIPS,
  RECORDING_OUTPUT_STEPPED_DOWN_CODE,
  evaluateGpuiRecordingDuration,
  evaluateGpuiRecordingStats,
  finalFileFailedOnlyOnRunnerNoise,
  resolveGpuiRecordingNativePreviewConfig,
  resolveGpuiTakeCanvas
} from './gpui-recording-native-preview-config.mjs'

test('endurance env vars configure 60 s, 1440p30 + 1080p30, and 12 layout stress updates', () => {
  const cfg = resolveGpuiRecordingNativePreviewConfig({
    VIDEORC_SMOKE_TIMEOUT_MS: '240000',
    VIDEORC_NATIVE_PREVIEW_RECORDING_MS: '60000',
    VIDEORC_NATIVE_PREVIEW_WARMUP_MS: '12000',
    VIDEORC_NATIVE_PREVIEW_INCLUDE_1440: '1',
    VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES: '12'
  })
  assert.equal(cfg.timeoutMs, 240000)
  assert.equal(cfg.recordingMs, 60000)
  assert.equal(cfg.warmupMs, 12000)
  assert.equal(cfg.include1440, true)
  assert.equal(cfg.layoutStressUpdates, 12)
  assert.deepEqual(
    cfg.scenarios.map((s) => `${s.label}:${s.width}x${s.height}@${s.fps}`),
    [
      'gpui-native-preview-1440p30:2560x1440@30',
      'gpui-native-preview-1080p30:1920x1080@30'
    ]
  )
})

test('plain defaults and VIDEORC_RECORDING_NATIVE_PREVIEW_TAKE_MS fallback still work', () => {
  const def = resolveGpuiRecordingNativePreviewConfig({})
  assert.equal(def.recordingMs, 10000)
  assert.equal(def.include1440, false)
  assert.equal(def.layoutStressUpdates, 0)
  assert.deepEqual(
    def.scenarios.map((s) => s.label),
    ['gpui-native-preview-1080p30']
  )

  const legacy = resolveGpuiRecordingNativePreviewConfig({
    VIDEORC_RECORDING_NATIVE_PREVIEW_TAKE_MS: '15000',
    VIDEORC_NATIVE_PREVIEW_INCLUDE_HIDDEN: '1'
  })
  assert.equal(legacy.recordingMs, 15000)
  assert.deepEqual(
    legacy.scenarios.map((s) => s.label),
    ['gpui-native-preview-1080p30', 'gpui-native-preview-hidden-1080p30']
  )
})

test('recording duration gate catches short or drifted takes', () => {
  const ok = evaluateGpuiRecordingDuration({
    scenarioLabel: 'gpui-native-preview-1080p30',
    durationSeconds: 10.2,
    expectedDurationMs: 10000
  })
  assert.deepEqual(ok.hardFailures, [])
  assert.deepEqual(ok.toleranceFailures, [])

  const tooShort = evaluateGpuiRecordingDuration({
    scenarioLabel: 'gpui-native-preview-1080p30',
    durationSeconds: 4.0,
    expectedDurationMs: 10000
  })
  assert.equal(tooShort.hardFailures.length, 1)
  assert.equal(tooShort.toleranceFailures.length, 1)

  const drifted = evaluateGpuiRecordingDuration({
    scenarioLabel: 'gpui-native-preview-1080p30',
    durationSeconds: 8.2,
    expectedDurationMs: 10000
  })
  assert.deepEqual(drifted.hardFailures, [])
  assert.equal(drifted.toleranceFailures.length, 1)
})

test('recording stats gate enforces speed, fps, drops, Metal targets, and hidden-preview silence', () => {
  const scenario = { label: 'gpui-native-preview-1080p30', fps: 30 }
  const clean = {
    minSpeed: 1.0,
    minFps: 30,
    droppedFrames: 0,
    maxEncoderBridgeMetalTargetFrames: 250,
    micDroppedFrames: 0,
    maintenanceSamples: 0,
    duplicateCaptureSamples: 0,
    nativePreviewSamples: 0
  }
  assert.deepEqual(
    evaluateGpuiRecordingStats({ scenario, stats: clean, expectNativeMetalPreview: true }).failures,
    []
  )

  const broken = evaluateGpuiRecordingStats({
    scenario,
    stats: {
      minSpeed: 0.72,
      minFps: 21,
      droppedFrames: 3,
      maxEncoderBridgeMetalTargetFrames: 0,
      micDroppedFrames: 2,
      maintenanceSamples: 1,
      duplicateCaptureSamples: 1
    },
    expectNativeMetalPreview: true
  })
  assert.equal(broken.failures.length, 7)

  const hiddenLeak = evaluateGpuiRecordingStats({
    scenario: { label: 'gpui-native-preview-hidden-1080p30', fps: 30 },
    stats: {
      ...clean,
      nativePreviewSamples: 2,
      minPreviewPresentFps: 30
    },
    previewExpected: false
  })
  assert.equal(hiddenLeak.failures.length, 2)
})

test('Electron-only skips are named explicitly', () => {
  assert.deepEqual(
    GPUI_RECORDING_NATIVE_PREVIEW_SKIPS.map((s) => s.name),
    ['main-present-pump-reconnect', 'electron-renderer-bootstrap-placeholder']
  )
})

const scenario1080 = { label: 'gpui-native-preview-1080p30', width: 1920, height: 1080, fps: 30 }
// The backend's own words (windows_recordable_video_health_message, SoftwareCap).
const softwareCapMessage =
  "This PC has no usable GPU video encoder, and its processor can't encode 1920x1080 in real time, so this recording is being made at 1280x720 instead. Pick 1280x720 or lower in Output settings."
const steppedDown = (message, sessionId = 's1') => ({
  code: RECORDING_OUTPUT_STEPPED_DOWN_CODE,
  sessionId,
  level: 'warn',
  message
})

test('a take is judged at the requested size unless the backend stepped it down', () => {
  assert.deepEqual(
    resolveGpuiTakeCanvas({
      scenario: scenario1080,
      healthEvents: [],
      sessionId: 's1',
      platform: 'win32'
    }),
    { width: 1920, height: 1080, steppedDown: null, failure: null }
  )
  // Another session's notice, or another code, changes nothing.
  const other = resolveGpuiTakeCanvas({
    scenario: scenario1080,
    healthEvents: [
      steppedDown(softwareCapMessage, 's0'),
      { code: 'ffmpeg-warning', sessionId: 's1' }
    ],
    sessionId: 's1',
    platform: 'win32'
  })
  assert.equal(other.width, 1920)
  assert.equal(other.failure, null)
})

test('a Windows software-cap step-down (the hosted 4-core runner) is judged at the announced 1280x720', () => {
  const canvas = resolveGpuiTakeCanvas({
    scenario: scenario1080,
    healthEvents: [steppedDown(softwareCapMessage)],
    sessionId: 's1',
    platform: 'win32'
  })
  assert.equal(canvas.failure, null)
  assert.deepEqual([canvas.width, canvas.height], [1280, 720])
  assert.equal(canvas.steppedDown.message, softwareCapMessage)
})

test('a step-down off Windows, without a size, or to a wrong size fails', () => {
  for (const platform of ['darwin', 'linux']) {
    const canvas = resolveGpuiTakeCanvas({
      scenario: scenario1080,
      healthEvents: [steppedDown(softwareCapMessage)],
      sessionId: 's1',
      platform
    })
    assert.match(canvas.failure, /never should/)
    assert.deepEqual([canvas.width, canvas.height], [1920, 1080])
  }
  const bad = (message) =>
    resolveGpuiTakeCanvas({
      scenario: scenario1080,
      healthEvents: [steppedDown(message)],
      sessionId: 's1',
      platform: 'win32'
    }).failure
  assert.match(bad('Recording is smaller now.'), /names no recording size/)
  assert.match(bad('this recording is being made at 1920x1080 instead.'), /not a smaller/)
  assert.match(bad('this recording is being made at 1280x1024 instead.'), /not a smaller/)
  assert.match(bad('this recording is being made at 1279x719 instead.'), /not a smaller/)
})

const analyzerReport = (failures, metrics = {}) => ({
  verdict: { pass: failures.length === 0, failures },
  metrics
})

test('a short corroborated freeze or burst is runner noise; a long one or any other failure is not', () => {
  // The first gpui-windows.yml run on main: 133 ms, 4 identical frames at 30 fps.
  const runner = analyzerReport(
    [
      'freeze segment 133ms exceeds 100ms (1 segment(s), exact-repeat corroborated)',
      'repeated-frame burst of 4 consecutive identical frames exceeds 2 (1 burst(s))'
    ],
    { longestCorroboratedFreezeMs: 133, maxRepeatedFrameRun: 4 }
  )
  assert.equal(finalFileFailedOnlyOnRunnerNoise(runner, 30), true)
  assert.equal(finalFileFailedOnlyOnRunnerNoise(analyzerReport([]), 30), false)
  assert.equal(
    finalFileFailedOnlyOnRunnerNoise(
      analyzerReport(['freeze segment 400ms exceeds 100ms (1 segment(s))'], {
        longestCorroboratedFreezeMs: 400,
        maxRepeatedFrameRun: 2
      }),
      30
    ),
    false
  )
  assert.equal(
    finalFileFailedOnlyOnRunnerNoise(
      analyzerReport(['repeated-frame burst of 9 consecutive identical frames exceeds 2'], {
        maxRepeatedFrameRun: 9
      }),
      30
    ),
    false
  )
  assert.equal(
    finalFileFailedOnlyOnRunnerNoise(
      analyzerReport(
        [
          'freeze segment 133ms exceeds 100ms (1 segment(s))',
          'average fps 24.00 below intended 30'
        ],
        { longestCorroboratedFreezeMs: 133, maxRepeatedFrameRun: 4 }
      ),
      30
    ),
    false
  )
})

test("measurement attempts default to one and follow Electron's env name", () => {
  assert.equal(resolveGpuiRecordingNativePreviewConfig({}).measurementAttempts, 1)
  assert.equal(
    resolveGpuiRecordingNativePreviewConfig({ VIDEORC_NATIVE_PREVIEW_MEASUREMENT_ATTEMPTS: '3' })
      .measurementAttempts,
    3
  )
  assert.equal(
    resolveGpuiRecordingNativePreviewConfig({ VIDEORC_NATIVE_PREVIEW_MEASUREMENT_ATTEMPTS: '0' })
      .measurementAttempts,
    1
  )
})
