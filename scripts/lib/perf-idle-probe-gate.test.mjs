import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  GPUI_PERF_IDLE_PROBE_SKIPS,
  GPUI_PRESENT_RATE_CLOCK_TOLERANCE,
  evaluateCadenceFailures,
  gpuiPresentRateParityGap,
  resolveCadencePolicy
} from './perf-idle-probe-gate.mjs'

test('Electron enforces strict minPresentFps with zero clock tolerance', () => {
  const policy = resolveCadencePolicy({
    gpuiApp: false,
    minPresentFps: 30,
    maxIntervalP95Ms: 120,
    maxStatusFetchesPerSecond: 5
  })
  assert.equal(policy.presentRateClockTolerance, 0)
  assert.equal(policy.effectiveRateFloorFps, 30)

  const justBelow = evaluateCadenceFailures(
    { presentFps: 29.95, framesPerSecond: 29.95, intervalP95Ms: 18, statusFetchesPerSecond: 1 },
    policy
  )
  assert.equal(justBelow.length, 2)
  assert.match(justBelow[0], /below 30$/)

  const exact = evaluateCadenceFailures(
    { presentFps: 60.0, framesPerSecond: 59.98, intervalP95Ms: 17, statusFetchesPerSecond: 1 },
    policy
  )
  assert.deepEqual(exact, [])
})

test('GPUI applies explicit 0.5% clock tolerance and names it in policy and failure messages', () => {
  const policy = resolveCadencePolicy({
    gpuiApp: true,
    minPresentFps: 30,
    maxIntervalP95Ms: 120,
    maxStatusFetchesPerSecond: 5
  })
  assert.equal(policy.presentRateClockTolerance, GPUI_PRESENT_RATE_CLOCK_TOLERANCE)
  assert.equal(policy.effectiveRateFloorFps, 29.85)

  assert.deepEqual(
    evaluateCadenceFailures(
      { presentFps: 29.99, framesPerSecond: 29.99, intervalP95Ms: 34, statusFetchesPerSecond: 0 },
      policy
    ),
    []
  )

  const failed = evaluateCadenceFailures(
    { presentFps: 29.5, framesPerSecond: 29.5, intervalP95Ms: 34, statusFetchesPerSecond: 0 },
    policy
  )
  assert.equal(failed.length, 2)
  assert.match(failed[0], /29\.850 \(30 with 0\.50% clock tolerance\)/)
})

test('GPUI skips and known-gap parity note are explicit', () => {
  assert.deepEqual(
    GPUI_PERF_IDLE_PROBE_SKIPS.map((s) => s.name),
    [
      'proof-window-state',
      'exercise-native-preview-proof-fallback',
      'main-present-pump-diagnostics'
    ]
  )
  const gap = gpuiPresentRateParityGap({
    presentFps: 29.99,
    framesPerSecond: 29.98,
    compositorTargetFps: 30,
    configuredOutputFps: 60,
    minPresentFps: 30,
    effectiveRateFloorFps: 29.85,
    clockTolerance: 0.005
  })
  assert.equal(gap.name, 'gpui-preview-present-rate-parity')
  assert.match(gap.reason, /KNOWN GAP \(pending owner call\)/)
  assert.match(gap.reason, /configured output 60 fps/)
  assert.match(gap.reason, /29\.850 fps/)
})
