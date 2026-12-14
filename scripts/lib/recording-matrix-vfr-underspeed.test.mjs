import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

import { DEFAULT_GATES, evaluateGates } from './recording-analyzer.mjs'
import {
  BACKEND_RISK_VIDEO_FPS_MIN_RATIO,
  evaluateVfrUnderspeed,
  isLinuxVfrUnderspeedCandidate,
  VFR_UNDERSPEED_PRESET,
  vfrUnderspeedGates
} from './recording-matrix-vfr-underspeed.mjs'

// The matrix's own gates (smoke-recording-matrix-app.mjs MATRIX_GATES):
// requireMotion is false there, so freezes and repeats only warn.
const MATRIX_LIKE_GATES = Object.freeze({
  ...DEFAULT_GATES,
  requireMotion: false,
  requireKeyframeEvidence: true,
  keyframeMaxIntervalSeconds: 2.5,
  maxTailMismatchMs: 100
})

// The 4K60 take on Warchief's Radeon 610M VAAPI at d6c42c39f (plan 262 C7
// night 1, quiet-host rerun): 241 unique frames over 6.08 s, A/V aligned,
// last frame held one 60 fps tick (16.7 ms).
const vfrTake = {
  hasVideo: true,
  hasAudio: true,
  expectAudio: true,
  intendedFps: 60,
  durationSeconds: 6.083333,
  frameCountDurationSeconds: 6.083333,
  avgFps: 39.616,
  nominalFps: 60,
  observedFps: 39.56,
  observedFrames: 241,
  expectedFrames: 365,
  observedFrameHashes: 241,
  uniqueFrameCount: 241,
  uniqueFrameRatio: 1,
  frameDerivedDurationSeconds: 4.0167,
  durationStretchRatio: 1.5145,
  cadenceFps: 39.616,
  cadenceIntendedFps: 60,
  cadenceMismatchPct: 33.97,
  duplicatePtsCount: 0,
  maxDuplicatePtsRun: 1,
  maxFrameGapMs: 33.334,
  firstFramePtsSeconds: 0,
  lastFramePtsSeconds: 6.066666,
  freezeCount: 0,
  longestFreezeMs: 0,
  corroboratedFreezeCount: 0,
  longestCorroboratedFreezeMs: 0,
  similarityOnlyFreezeCount: 0,
  longestSimilarityOnlyFreezeMs: 0,
  maxRepeatedFrameRun: 1,
  repeatedBurstCount: 0,
  maxAudioGapMs: 0,
  audioGapCount: 0,
  silenceCount: 0,
  longestSilenceMs: 0,
  digitalZeroRunCount: 0,
  longestDigitalZeroMs: 0,
  silentTrackMs: 0,
  silentTrackCoverage: 0,
  avSkewMs: 0,
  startSkewMs: 0,
  tailMismatchMs: 18.667,
  keyframeCount: 4,
  maxKeyframeIntervalSeconds: 2.016667
}
// analyzeRecording applies cadenceMismatchTolerancePct when it measures, so
// under the relaxed gates (infinite tolerance) the same take carries no
// cadence mismatch. Every relaxed-gate case starts from this.
const relaxedTake = { ...vfrTake, cadenceMismatchPct: null }

const riskyDiagnostics = {
  recordingAtRisk: true,
  recordingRiskReasons: ['capture video cadence 37.7fps below 48.0fps floor for 60fps target']
}
const quietDiagnostics = { recordingAtRisk: false, recordingRiskReasons: [] }

const base = {
  platform: 'linux',
  preset: VFR_UNDERSPEED_PRESET,
  encodeBackend: 'hardware-vaapi',
  effectiveVideoOutput: 'raw-yuv420p'
}

function evaluate(metrics, { diagnostics = riskyDiagnostics, recordWallSeconds = 6.06 } = {}) {
  return evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds,
    metrics,
    diagnostics,
    encodeBackend: 'hardware-vaapi'
  })
}

test('only Linux raw-YUV 4K60 experimental takes are VFR under-speed candidates', () => {
  assert.equal(isLinuxVfrUnderspeedCandidate(base), true)
  assert.equal(
    isLinuxVfrUnderspeedCandidate({ ...base, encodeBackend: 'software-open-h264' }),
    true
  )
  for (const platform of ['darwin', 'win32']) {
    assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, platform }), false, platform)
  }
  // 1080p60, 1440p60 and every 30 fps profile keep the full CFR contract.
  assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, preset: undefined }), false)
  assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, encodeBackend: undefined }), false)
  assert.equal(
    isLinuxVfrUnderspeedCandidate({ ...base, effectiveVideoOutput: 'videotoolbox-h264' }),
    false
  )
  assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, stress: true }), false)
  assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, hardContent: true }), false)
  assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, transientFifoPressure: true }), false)
})

test('the CFR-only laws fail the honest VFR take and the relaxed gates pass it', () => {
  const strict = evaluateGates(vfrTake, MATRIX_LIKE_GATES)
  assert.ok(strict.failures.some((f) => f.includes('frame count')))
  assert.ok(strict.failures.some((f) => f.includes('stretch')))
  assert.ok(strict.failures.some((f) => f.includes('container cadence')))
  const gates = vfrUnderspeedGates(MATRIX_LIKE_GATES)
  assert.equal(gates.cadenceMismatchTolerancePct, Number.POSITIVE_INFINITY)
  const relaxed = evaluateGates(relaxedTake, gates)
  assert.deepEqual(relaxed.failures, [])
  assert.ok(!relaxed.warnings.some((w) => /freeze|repeated-frame/.test(w)))
})

test('the relaxed gates keep the stop tail and A/V skew as hard failures', () => {
  const gates = vfrUnderspeedGates(MATRIX_LIKE_GATES)
  const tail = evaluateGates({ ...relaxedTake, tailMismatchMs: 400 }, gates)
  assert.equal(tail.failures.length, 1)
  assert.match(tail.failures[0], /^A\/V tail mismatch 400ms exceeds 100ms/)
  const skew = evaluateGates({ ...relaxedTake, avSkewMs: 400 }, gates)
  assert.equal(skew.failures.length, 1)
  assert.match(skew.failures[0], /^A\/V skew 400ms exceeds hard-fail 150ms/)
})

test('freezes and repeats warn under requireMotion false and fail when motion is required', () => {
  // The a4e219d CFR-padded take: 19-frame repeat bursts, 333 ms freezes.
  const padded = {
    ...relaxedTake,
    maxRepeatedFrameRun: 19,
    repeatedBurstCount: 29,
    freezeCount: 23,
    longestFreezeMs: 333.3,
    corroboratedFreezeCount: 23,
    longestCorroboratedFreezeMs: 333.3
  }
  const matrix = evaluateGates(padded, vfrUnderspeedGates(MATRIX_LIKE_GATES))
  assert.deepEqual(matrix.failures, [])
  assert.ok(matrix.warnings.some((w) => w.startsWith('repeated-frame burst of 19')))
  assert.ok(matrix.warnings.some((w) => w.startsWith('freeze segment 333ms')))

  const motion = evaluateGates(
    padded,
    vfrUnderspeedGates({ ...MATRIX_LIKE_GATES, requireMotion: true })
  )
  assert.ok(motion.failures.some((f) => f.startsWith('repeated-frame burst of 19')))
  assert.ok(motion.failures.some((f) => f.startsWith('freeze segment 333ms')))
})

test('an honest, flagged under-speed take passes with a WARN naming the held rate', () => {
  const result = evaluate(relaxedTake)
  assert.deepEqual(result.failures, [])
  assert.equal(result.underspeed, true)
  assert.match(result.warning, /hardware-vaapi held 39\.56 of 60 fps/)
  assert.match(result.warning, /capture video cadence 37\.7fps below 48\.0fps floor/)
})

test('below the backend risk floor, an unflagged under-speed take fails (never hidden)', () => {
  const result = evaluate(relaxedTake, { diagnostics: quietDiagnostics })
  assert.equal(result.failures.length, 1)
  assert.match(result.failures[0], /below the backend's 48\.0 fps risk floor/)
  assert.match(result.failures[0], /did not flag the recording at risk/)
})

test('between the risk floor and full speed, the take warns without needing the flag', () => {
  // 52 fps: 13% under 60, above the backend's 80% cadence floor, so the
  // backend does not (and should not) flag it.
  const take = { ...relaxedTake, observedFps: 52.1, avgFps: 52.0, maxFrameGapMs: 33.3 }
  const result = evaluate(take, { diagnostics: quietDiagnostics })
  assert.deepEqual(result.failures, [])
  assert.equal(result.underspeed, true)
  assert.match(result.warning, /held 52\.00 of 60 fps/)
  assert.match(result.warning, /above the backend's 48\.0 fps risk floor, so not flagged by design/)
  // Just under the floor it needs the flag again.
  const under = evaluate(
    { ...take, observedFps: 47.5, avgFps: 47.6 },
    { diagnostics: quietDiagnostics }
  )
  assert.ok(under.failures.some((f) => f.includes('did not flag the recording at risk')))
})

test('the gate risk floor mirrors the backend RISK_VIDEO_FPS_MIN_RATIO', () => {
  const source = readFileSync(
    new URL('../../crates/videorc-backend/src/diagnostics.rs', import.meta.url),
    'utf8'
  )
  const match = source.match(/const RISK_VIDEO_FPS_MIN_RATIO: f64 = ([0-9.]+);/)
  assert.ok(match, 'RISK_VIDEO_FPS_MIN_RATIO not found in diagnostics.rs')
  assert.equal(Number(match[1]), BACKEND_RISK_VIDEO_FPS_MIN_RATIO)
})

test('a CFR-padded take longer than the wall clock fails the duration truth', () => {
  // The 2026-12-08 a4e219d take: fps=60 duplicated 215 unique frames into a
  // 7.03 s file for a ~6 s take.
  const result = evaluate(
    {
      ...relaxedTake,
      durationSeconds: 7.033333,
      lastFramePtsSeconds: 7.016667,
      observedFps: 60,
      avgFps: 60
    },
    { recordWallSeconds: 6.05 }
  )
  assert.equal(result.underspeed, false)
  assert.deepEqual(result.failures, [
    '4K60: video duration 7.03s does not match the 6.05s wall-clock take (allowed 5.50-6.60s)'
  ])
})

test('a short (time-compressed) take fails the duration truth', () => {
  const result = evaluate({ ...relaxedTake, durationSeconds: 4.02, lastFramePtsSeconds: 4.0 })
  assert.ok(result.failures.some((f) => f.includes('does not match')))
})

test('a stall shows as a frame gap on a VFR take and fails', () => {
  const result = evaluate({ ...relaxedTake, maxFrameGapMs: 450 })
  assert.ok(result.failures.some((f) => f.includes('frame gap 450.0ms')))
})

test('a held final frame fails even when inter-frame pacing looks full speed', () => {
  // 60 fps pacing up to 4.0 s, then the last frame held to 6.08 s: pacing
  // alone says 60 fps; the container average says 39.6.
  const result = evaluate(
    {
      ...relaxedTake,
      observedFps: 60,
      avgFps: 39.6,
      maxFrameGapMs: 16.7,
      lastFramePtsSeconds: 4.0
    },
    { diagnostics: quietDiagnostics }
  )
  assert.ok(result.failures.some((f) => f.includes('final frame held 2083.3ms')))
  // The low container average still counts as under speed, so the missing
  // backend flag fails too.
  assert.equal(result.underspeed, true)
  assert.ok(result.failures.some((f) => f.includes('did not flag')))
})

test('an over-speed take fails instead of passing as full speed', () => {
  const result = evaluate(
    { ...relaxedTake, observedFps: 75, avgFps: 74.8, maxFrameGapMs: 14 },
    { diagnostics: quietDiagnostics }
  )
  assert.equal(result.underspeed, false)
  assert.deepEqual(result.failures, ['4K60: 75.00 fps is over the requested 60 (max 61.2)'])
})

test('a collapse below half the requested rate fails even when flagged', () => {
  const result = evaluate({ ...relaxedTake, observedFps: 22, avgFps: 22, maxFrameGapMs: 50 })
  assert.ok(result.failures.some((f) => f.includes('below the 30.0 fps floor')))
})

test('a full-speed take needs no risk flag and prints no WARN', () => {
  const result = evaluate(
    { ...relaxedTake, observedFps: 59.9, avgFps: 59.95, maxFrameGapMs: 17 },
    { diagnostics: quietDiagnostics }
  )
  assert.deepEqual(result.failures, [])
  assert.equal(result.warning, null)
})

test('missing measurements fail instead of passing silently', () => {
  const result = evaluate({}, { recordWallSeconds: Number.NaN })
  assert.ok(result.failures.some((f) => f.includes('no wall-clock')))
  assert.ok(result.failures.some((f) => f.includes('frame pacing unavailable')))
  assert.ok(result.failures.some((f) => f.includes('final-frame timing unavailable')))
  assert.ok(result.failures.some((f) => f.includes('observed fps unavailable')))
})
