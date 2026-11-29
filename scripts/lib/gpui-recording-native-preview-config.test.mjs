import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  GPUI_RECORDING_NATIVE_PREVIEW_SKIPS,
  evaluateGpuiRecordingDuration,
  evaluateGpuiRecordingStats,
  resolveGpuiRecordingNativePreviewConfig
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
