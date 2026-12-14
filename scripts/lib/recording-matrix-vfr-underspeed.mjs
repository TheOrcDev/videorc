// Linux raw-YUV recordings keep arrival (VFR) timestamps: the bridge filter
// has no `fps=` CFR fill on the Linux arms (recording.rs
// bridge_recording_video_filter_for_encoder, issue #984, PR #3000). When the
// encoder cannot hold the requested rate, the file honestly carries fewer
// frames over the same wall-clock length instead of duplicated ones.
//
// That breaks only the matrix laws that assume CFR: frame count against
// duration x fps, container cadence, and "duration stretch" (duration against
// frames / fps). On 4K60 (the record-4k60-experimental preset, the one profile
// with no full-rate promise) on an under-speed Linux encoder, the matrix
// relaxes exactly those three laws and checks timing truth instead:
//
//   - the video lasts as long as the take did on the wall clock
//   - no frame gap long enough to be a stall (VFR shows a stall as a gap,
//     not as repeated frames, so the freeze gates cannot see it)
//   - it holds at least half the requested rate
//   - the backend's recording-risk signal named the under-speed (never hidden)
//
// A/V sync, the stop tail, keyframes, freezes, repeats, duplicate PTS,
// colour and level stay on the full matrix gates. Every other profile, and
// every other platform (macOS and Windows CFR-fill with `fps=`), keeps the
// full contract.

export const LINUX_VFR_ENCODE_BACKENDS = Object.freeze(['hardware-vaapi', 'software-open-h264'])
export const VFR_UNDERSPEED_PRESET = 'record-4k60-experimental'
export const VFR_UNDERSPEED_MIN_FPS_RATIO = 0.5
export const VFR_MAX_FRAME_GAP_MS = 100
export const VFR_DURATION_MAX_RATIO = 1.05
export const VFR_DURATION_MIN_RATIO = 0.95
export const VFR_DURATION_SLACK_SECONDS = 0.25
// Within 2% of the requested rate the take is full speed (the matrix's own
// observed-fps tolerance), so the backend need not flag anything.
const FULL_RATE_TOLERANCE = 0.02
const UNDERSPEED_RISK_PATTERN = /video cadence .* below|encoder behind real-time/

/**
 * Whether a combo is the Linux VFR 4K60 take whose CFR laws give way to
 * timing truth. Needs every fact: Linux, the experimental 4K60 preset, a
 * Linux raw-YUV encoder, and not a stress or transient-FIFO pass.
 */
export function isLinuxVfrUnderspeedCandidate({
  platform,
  preset,
  encodeBackend,
  effectiveVideoOutput,
  stress = false,
  transientFifoPressure = false
}) {
  return (
    platform === 'linux' &&
    preset === VFR_UNDERSPEED_PRESET &&
    LINUX_VFR_ENCODE_BACKENDS.includes(encodeBackend) &&
    effectiveVideoOutput === 'raw-yuv420p' &&
    !stress &&
    !transientFifoPressure
  )
}

/** The matrix gates with only the CFR-only laws relaxed. */
export function vfrUnderspeedGates(matrixGates) {
  return Object.freeze({
    ...matrixGates,
    frameCountTolerance: Number.POSITIVE_INFINITY,
    cadenceMismatchTolerancePct: Number.POSITIVE_INFINITY,
    maxDurationStretchRatio: Number.POSITIVE_INFINITY
  })
}

/**
 * Timing-truth checks for a Linux VFR 4K60 take.
 *
 * @param {object} input
 * @param {string} input.label combo label
 * @param {number} input.requestedFps
 * @param {number} input.recordWallSeconds wall clock from session.start's
 *   reply to the session.stop request
 * @param {object} input.metrics analyzer metrics (durationSeconds,
 *   observedFps, maxFrameGapMs)
 * @param {object} input.diagnostics diagnostics.stats sampled during the take
 * @param {string} input.encodeBackend
 * @returns {{ failures: string[], warning: string | null, underspeed: boolean }}
 */
export function evaluateVfrUnderspeed({
  label,
  requestedFps,
  recordWallSeconds,
  metrics,
  diagnostics,
  encodeBackend
}) {
  const failures = []
  const observedFps = metrics?.observedFps
  const duration = metrics?.durationSeconds
  const maxGapMs = metrics?.maxFrameGapMs

  if (!Number.isFinite(recordWallSeconds) || recordWallSeconds <= 0) {
    failures.push(`${label}: no wall-clock record window measured`)
  } else if (!Number.isFinite(duration)) {
    failures.push(`${label}: video duration unavailable`)
  } else {
    const max = recordWallSeconds * VFR_DURATION_MAX_RATIO + VFR_DURATION_SLACK_SECONDS
    const min = recordWallSeconds * VFR_DURATION_MIN_RATIO - VFR_DURATION_SLACK_SECONDS
    if (duration > max || duration < min) {
      failures.push(
        `${label}: video duration ${duration.toFixed(2)}s does not match the ` +
          `${recordWallSeconds.toFixed(2)}s wall-clock take (allowed ${min.toFixed(2)}-${max.toFixed(2)}s)`
      )
    }
  }

  if (!Number.isFinite(maxGapMs)) {
    failures.push(`${label}: frame pacing unavailable`)
  } else if (maxGapMs > VFR_MAX_FRAME_GAP_MS) {
    failures.push(
      `${label}: frame gap ${maxGapMs.toFixed(1)}ms over ${VFR_MAX_FRAME_GAP_MS}ms (a stall on a VFR take)`
    )
  }

  if (!Number.isFinite(observedFps)) {
    failures.push(`${label}: observed fps unavailable`)
    return { failures, warning: null, underspeed: false }
  }
  const floor = requestedFps * VFR_UNDERSPEED_MIN_FPS_RATIO
  if (observedFps < floor) {
    failures.push(
      `${label}: held ${observedFps.toFixed(2)} fps, below the ${floor.toFixed(1)} fps floor ` +
        `(half of ${requestedFps})`
    )
  }

  const underspeed = observedFps < requestedFps * (1 - FULL_RATE_TOLERANCE)
  if (!underspeed) return { failures, warning: null, underspeed }

  const reasons = Array.isArray(diagnostics?.recordingRiskReasons)
    ? diagnostics.recordingRiskReasons
    : []
  const surfaced = reasons.filter((reason) => UNDERSPEED_RISK_PATTERN.test(String(reason)))
  if (diagnostics?.recordingAtRisk !== true || surfaced.length === 0) {
    failures.push(
      `${label}: encoder held ${observedFps.toFixed(2)} of ${requestedFps} fps but the backend ` +
        `did not flag the recording at risk (recordingAtRisk ${diagnostics?.recordingAtRisk}, ` +
        `reasons ${JSON.stringify(reasons)})`
    )
  }
  const warning =
    `${label}: ${encodeBackend ?? 'encoder'} held ${observedFps.toFixed(2)} of ${requestedFps} fps; ` +
    `VFR file with honest timestamps (${Number.isFinite(duration) ? duration.toFixed(2) : '?'}s video ` +
    `for a ${Number.isFinite(recordWallSeconds) ? recordWallSeconds.toFixed(2) : '?'}s take)` +
    (surfaced.length ? `; backend risk: ${surfaced.join('; ')}` : '')
  return { failures, warning, underspeed }
}
