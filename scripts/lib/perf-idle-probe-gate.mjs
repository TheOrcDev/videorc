// Pure cadence gate and GPUI-vs-Electron skip/gap reporting for
// `scripts/perf-idle-probe.mjs` (`smoke:preview-performance:native`).
//
// Keeps the present-rate floor honest per app:
// - Electron presents ~60 fps in this probe and enforces the exact
//   `minPresentFps` floor with zero silent clock tolerance (`0`).
// - GPUI currently presents ~30 fps in the same probe (right on the 30 fps
//   default floor where a 29.9994 fps compositor tick would fail strict 30.0).
//   GPUI applies an explicit `0.5%` clock tolerance (`29.85` fps at 30), writes
//   both the tolerance and effective floor into `report.metrics.thresholds`,
//   and records a named `KNOWN GAP` entry until the owner decides 30 vs 60.

export const GPUI_PRESENT_RATE_CLOCK_TOLERANCE = 0.005

export const GPUI_PERF_IDLE_PROBE_SKIPS = Object.freeze([
  {
    name: 'proof-window-state',
    reason:
      'Electron-only: GPUI has no Electron dev proof window; proofAnimationSuspended check does not apply'
  },
  {
    name: 'exercise-native-preview-proof-fallback',
    reason:
      'Electron-only: GPUI has no Electron proof-surface fallback window; explicitFallback check does not apply'
  },
  {
    name: 'main-present-pump-diagnostics',
    reason:
      'Electron-only: GPUI has no Electron main-process IPC present pump; its Rust Preview element presents directly into CAMetalLayer'
  }
])

export function gpuiPresentRateParityGap({
  presentFps,
  framesPerSecond,
  compositorTargetFps,
  configuredOutputFps,
  minPresentFps,
  effectiveRateFloorFps,
  clockTolerance
}) {
  const fmt = (value) => (typeof value === 'number' && Number.isFinite(value) ? value.toFixed(2) : 'n/a')
  return {
    name: 'gpui-preview-present-rate-parity',
    reason:
      `KNOWN GAP (pending owner call): GPUI idle preview presented ${fmt(presentFps)} fps ` +
      `(delta ${fmt(framesPerSecond)} fps, compositor target ${compositorTargetFps ?? 'unknown'} fps` +
      `${configuredOutputFps != null ? `, configured output ${configuredOutputFps} fps` : ''}) ` +
      `against floor ${minPresentFps} fps (explicit ${(clockTolerance * 100).toFixed(2)}% GPUI clock tolerance -> ` +
      `${effectiveRateFloorFps.toFixed(3)} fps), where Electron presents ~60 fps in the same probe`
  }
}

export function resolveCadencePolicy({
  gpuiApp,
  minPresentFps,
  maxIntervalP95Ms,
  maxStatusFetchesPerSecond
}) {
  const presentRateClockTolerance = gpuiApp ? GPUI_PRESENT_RATE_CLOCK_TOLERANCE : 0
  const effectiveRateFloorFps = minPresentFps * (1 - presentRateClockTolerance)
  return {
    app: gpuiApp ? 'gpui' : 'electron',
    minPresentFps,
    presentRateClockTolerance,
    effectiveRateFloorFps,
    maxIntervalP95Ms,
    maxStatusFetchesPerSecond
  }
}

export function evaluateCadenceFailures(
  { presentFps, framesPerSecond, intervalP95Ms, statusFetchesPerSecond },
  policy
) {
  const failures = []
  const floorLabel =
    policy.presentRateClockTolerance > 0
      ? `${policy.effectiveRateFloorFps.toFixed(3)} (${policy.minPresentFps} with ${(policy.presentRateClockTolerance * 100).toFixed(2)}% clock tolerance)`
      : `${policy.minPresentFps}`
  if (!Number.isFinite(presentFps) || presentFps < policy.effectiveRateFloorFps) {
    failures.push(`present FPS ${presentFps ?? 'missing'} was below ${floorLabel}`)
  }
  if (!Number.isFinite(framesPerSecond) || framesPerSecond < policy.effectiveRateFloorFps) {
    failures.push(
      `measured frame delta rate ${framesPerSecond ?? 'missing'}fps was below ${floorLabel}`
    )
  }
  if (!Number.isFinite(intervalP95Ms) || intervalP95Ms > policy.maxIntervalP95Ms) {
    failures.push(
      `present interval p95 ${intervalP95Ms ?? 'missing'}ms exceeded ${policy.maxIntervalP95Ms}ms`
    )
  }
  if (statusFetchesPerSecond > policy.maxStatusFetchesPerSecond) {
    failures.push(
      `status fetch rate ${statusFetchesPerSecond.toFixed(2)}/s exceeded ${policy.maxStatusFetchesPerSecond}/s`
    )
  }
  return failures
}
