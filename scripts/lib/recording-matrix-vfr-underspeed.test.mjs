import assert from 'node:assert/strict'
import test from 'node:test'

import { DEFAULT_GATES, evaluateGates } from './recording-analyzer.mjs'
import {
  evaluateVfrUnderspeed,
  isLinuxVfrUnderspeedCandidate,
  VFR_UNDERSPEED_PRESET,
  vfrUnderspeedGates
} from './recording-matrix-vfr-underspeed.mjs'

const MATRIX_LIKE_GATES = Object.freeze({
  ...DEFAULT_GATES,
  requireMotion: false,
  requireKeyframeEvidence: true,
  keyframeMaxIntervalSeconds: 2.5,
  maxTailMismatchMs: 100
})

// The 4K60 take on Warchief's Radeon 610M VAAPI at d6c42c39f (plan 262 C7
// night 1, quiet-host rerun): 241 unique frames over 6.08 s, A/V aligned.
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

const riskyDiagnostics = {
  recordingAtRisk: true,
  recordingRiskReasons: ['capture video cadence 37.7fps below 48.0fps floor for 60fps target']
}

const base = {
  platform: 'linux',
  preset: VFR_UNDERSPEED_PRESET,
  encodeBackend: 'hardware-vaapi',
  effectiveVideoOutput: 'raw-yuv420p'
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
  assert.equal(isLinuxVfrUnderspeedCandidate({ ...base, transientFifoPressure: true }), false)
})

test('the CFR-only laws fail the honest VFR take and the relaxed gates keep the rest', () => {
  const strict = evaluateGates(vfrTake, MATRIX_LIKE_GATES)
  assert.ok(strict.failures.some((f) => f.includes('frame count')))
  assert.ok(strict.failures.some((f) => f.includes('stretch')))
  assert.ok(strict.failures.some((f) => f.includes('container cadence')))
  // analyzeRecording applies cadenceMismatchTolerancePct when it measures, so
  // an infinite tolerance leaves no mismatch to report.
  const gates = vfrUnderspeedGates(MATRIX_LIKE_GATES)
  assert.equal(gates.cadenceMismatchTolerancePct, Number.POSITIVE_INFINITY)
  const relaxed = evaluateGates({ ...vfrTake, cadenceMismatchPct: null }, gates)
  assert.deepEqual(relaxed.failures, [])
  // A/V sync, the stop tail and repeated frames stay gated.
  assert.ok(
    evaluateGates({ ...vfrTake, tailMismatchMs: 400 }, gates).failures.some((f) =>
      f.includes('tail')
    )
  )
  assert.ok(evaluateGates({ ...vfrTake, avSkewMs: 400 }, gates).failures.length > 0)
  assert.ok(
    evaluateGates({ ...vfrTake, maxRepeatedFrameRun: 19, repeatedBurstCount: 29 }, gates).failures
      .length > 0
  )
})

test('an honest, surfaced under-speed take passes with a WARN naming the held rate', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.06,
    metrics: vfrTake,
    diagnostics: riskyDiagnostics,
    encodeBackend: 'hardware-vaapi'
  })
  assert.deepEqual(result.failures, [])
  assert.equal(result.underspeed, true)
  assert.match(result.warning, /hardware-vaapi held 39\.56 of 60 fps/)
  assert.match(result.warning, /capture video cadence 37\.7fps below 48\.0fps floor/)
})

test('an under-speed take the backend did not flag fails (never hidden)', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.06,
    metrics: vfrTake,
    diagnostics: { recordingAtRisk: false, recordingRiskReasons: [] },
    encodeBackend: 'hardware-vaapi'
  })
  assert.equal(result.failures.length, 1)
  assert.match(result.failures[0], /did not flag the recording at risk/)
})

test('a CFR-padded take longer than the wall clock fails the duration truth', () => {
  // The 2026-12-08 a4e219d take: fps=60 duplicated 215 unique frames into a
  // 7.03 s file for a ~6 s take.
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.05,
    metrics: { ...vfrTake, durationSeconds: 7.033333, observedFps: 60 },
    diagnostics: riskyDiagnostics,
    encodeBackend: 'hardware-vaapi'
  })
  assert.equal(result.underspeed, false)
  assert.equal(result.failures.length, 1)
  assert.match(result.failures[0], /does not match the 6\.05s wall-clock take/)
})

test('a short (time-compressed) take fails the duration truth', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.05,
    metrics: { ...vfrTake, durationSeconds: 4.02 },
    diagnostics: riskyDiagnostics,
    encodeBackend: 'hardware-vaapi'
  })
  assert.ok(result.failures.some((f) => f.includes('does not match')))
})

test('a stall shows as a frame gap on a VFR take and fails', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.06,
    metrics: { ...vfrTake, maxFrameGapMs: 450 },
    diagnostics: riskyDiagnostics,
    encodeBackend: 'hardware-vaapi'
  })
  assert.ok(result.failures.some((f) => f.includes('frame gap 450.0ms')))
})

test('a collapse below half the requested rate fails even when flagged', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.06,
    metrics: { ...vfrTake, observedFps: 22, maxFrameGapMs: 50 },
    diagnostics: riskyDiagnostics,
    encodeBackend: 'hardware-vaapi'
  })
  assert.ok(result.failures.some((f) => f.includes('below the 30.0 fps floor')))
})

test('a full-speed take needs no risk flag and prints no WARN', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: 6.06,
    metrics: { ...vfrTake, observedFps: 59.9, maxFrameGapMs: 17 },
    diagnostics: { recordingAtRisk: false, recordingRiskReasons: [] },
    encodeBackend: 'hardware-vaapi'
  })
  assert.deepEqual(result.failures, [])
  assert.equal(result.warning, null)
})

test('missing measurements fail instead of passing silently', () => {
  const result = evaluateVfrUnderspeed({
    label: '4K60',
    requestedFps: 60,
    recordWallSeconds: Number.NaN,
    metrics: {},
    diagnostics: riskyDiagnostics,
    encodeBackend: 'hardware-vaapi'
  })
  assert.ok(result.failures.some((f) => f.includes('no wall-clock')))
  assert.ok(result.failures.some((f) => f.includes('frame pacing unavailable')))
  assert.ok(result.failures.some((f) => f.includes('observed fps unavailable')))
})
