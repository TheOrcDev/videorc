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
//     not as repeated frames), and no held final frame
//   - it holds at least half the requested rate and never more than it
//   - below the backend's own risk floor, the backend flagged the recording
//     at risk (never hidden); above it, the matrix prints a WARN only
//
// A/V skew, the stop tail, keyframes, duplicate PTS, colour and level stay
// hard matrix failures. The matrix runs with requireMotion false (its test
// pattern can be near-static), so freezes and repeated-frame bursts are
// WARNINGS there on every contract, this one included; on this VFR path a
// stall shows up in the frame-gap and held-tail checks above instead. Every
// other profile, and every other platform, keeps the full contract: macOS and
// Windows CFR-fill with `fps=`, except a Mac at 4K60, which writes one picture
// per captured picture. A Mac too slow for that fails the CFR laws here.

export const LINUX_VFR_ENCODE_BACKENDS = Object.freeze(['hardware-vaapi', 'software-open-h264'])
export const VFR_UNDERSPEED_PRESET = 'record-4k60-experimental'
export const VFR_UNDERSPEED_MIN_FPS_RATIO = 0.5
export const VFR_MAX_FRAME_GAP_MS = 100
export const VFR_MAX_FINAL_FRAME_HOLD_MS = 100
export const VFR_DURATION_MAX_RATIO = 1.05
export const VFR_DURATION_MIN_RATIO = 0.95
export const VFR_DURATION_SLACK_SECONDS = 0.25
// Within 2% of the requested rate the take is full speed: the matrix's own
// observed-fps tolerance, in both directions.
export const FULL_RATE_TOLERANCE = 0.02
// Mirrors RISK_VIDEO_FPS_MIN_RATIO in crates/videorc-backend/src/diagnostics.rs
// (the test reads the Rust constant, so the two cannot drift). The backend
// flags a recording at risk when its cadence falls below this share of the
// target. On arrival-stamped VFR the encoder-speed signal reads about 1.00x,
// so cadence is the only under-speed flag; the gate requires it only where
// the backend promises it.
export const BACKEND_RISK_VIDEO_FPS_MIN_RATIO = 0.8
const UNDERSPEED_RISK_PATTERN = /video cadence .* below|encoder behind real-time/

/**
 * Whether a combo is the Linux VFR 4K60 take whose CFR laws give way to
 * timing truth. Needs every fact: Linux, the experimental 4K60 preset, a
 * Linux raw-YUV encoder, and not a stress, hard-content or transient-FIFO
 * pass.
 */
export function isLinuxVfrUnderspeedCandidate({
  platform,
  preset,
  encodeBackend,
  effectiveVideoOutput,
  stress = false,
  hardContent = false,
  transientFifoPressure = false
}) {
  return (
    platform === 'linux' &&
    preset === VFR_UNDERSPEED_PRESET &&
    LINUX_VFR_ENCODE_BACKENDS.includes(encodeBackend) &&
    effectiveVideoOutput === 'raw-yuv420p' &&
    !stress &&
    !hardContent &&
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

const finite = (value) => (Number.isFinite(value) ? value : null)

/**
 * Timing-truth checks for a Linux VFR 4K60 take.
 *
 * @param {object} input
 * @param {string} input.label combo label
 * @param {number} input.requestedFps
 * @param {number} input.recordWallSeconds wall clock from session.start's
 *   reply to the session.stop request
 * @param {object} input.metrics analyzer metrics (durationSeconds,
 *   observedFps, avgFps, maxFrameGapMs, firstFramePtsSeconds,
 *   lastFramePtsSeconds)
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
  const duration = finite(metrics?.durationSeconds)
  const maxGapMs = finite(metrics?.maxFrameGapMs)
  const firstPts = finite(metrics?.firstFramePtsSeconds)
  const lastPts = finite(metrics?.lastFramePtsSeconds)
  // Inter-frame pacing alone cannot see a held tail; the container average
  // (frames / duration) can. Gate on the lower for under-speed and the higher
  // for over-speed.
  const rates = [finite(metrics?.observedFps), finite(metrics?.avgFps)].filter((v) => v != null)

  if (!Number.isFinite(recordWallSeconds) || recordWallSeconds <= 0) {
    failures.push(`${label}: no wall-clock record window measured`)
  } else if (duration == null) {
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

  if (maxGapMs == null) {
    failures.push(`${label}: frame pacing unavailable`)
  } else if (maxGapMs > VFR_MAX_FRAME_GAP_MS) {
    failures.push(
      `${label}: frame gap ${maxGapMs.toFixed(1)}ms over ${VFR_MAX_FRAME_GAP_MS}ms (a stall on a VFR take)`
    )
  }

  if (duration != null && firstPts != null && lastPts != null) {
    const heldMs = (duration - (lastPts - firstPts)) * 1000
    if (heldMs > VFR_MAX_FINAL_FRAME_HOLD_MS) {
      failures.push(
        `${label}: final frame held ${heldMs.toFixed(1)}ms past the last stamp ` +
          `(max ${VFR_MAX_FINAL_FRAME_HOLD_MS}ms; a stalled tail on a VFR take)`
      )
    }
  } else {
    failures.push(`${label}: final-frame timing unavailable`)
  }

  if (rates.length === 0) {
    failures.push(`${label}: observed fps unavailable`)
    return { failures, warning: null, underspeed: false }
  }
  const lowFps = Math.min(...rates)
  const highFps = Math.max(...rates)

  const ceiling = requestedFps * (1 + FULL_RATE_TOLERANCE)
  if (highFps > ceiling) {
    failures.push(
      `${label}: ${highFps.toFixed(2)} fps is over the requested ${requestedFps} ` +
        `(max ${ceiling.toFixed(1)})`
    )
  }
  const floor = requestedFps * VFR_UNDERSPEED_MIN_FPS_RATIO
  if (lowFps < floor) {
    failures.push(
      `${label}: held ${lowFps.toFixed(2)} fps, below the ${floor.toFixed(1)} fps floor ` +
        `(half of ${requestedFps})`
    )
  }

  const underspeed = lowFps < requestedFps * (1 - FULL_RATE_TOLERANCE)
  if (!underspeed) return { failures, warning: null, underspeed }

  const riskFloor = requestedFps * BACKEND_RISK_VIDEO_FPS_MIN_RATIO
  const reasons = Array.isArray(diagnostics?.recordingRiskReasons)
    ? diagnostics.recordingRiskReasons
    : []
  const surfaced = reasons.filter((reason) => UNDERSPEED_RISK_PATTERN.test(String(reason)))
  const flagged = diagnostics?.recordingAtRisk === true && surfaced.length > 0
  if (lowFps < riskFloor && !flagged) {
    failures.push(
      `${label}: encoder held ${lowFps.toFixed(2)} of ${requestedFps} fps, below the backend's ` +
        `${riskFloor.toFixed(1)} fps risk floor, but the backend did not flag the recording at ` +
        `risk (recordingAtRisk ${diagnostics?.recordingAtRisk}, reasons ${JSON.stringify(reasons)})`
    )
  }
  const take =
    `VFR file with honest timestamps (${duration != null ? duration.toFixed(2) : '?'}s video ` +
    `for a ${Number.isFinite(recordWallSeconds) ? recordWallSeconds.toFixed(2) : '?'}s take)`
  const risk = flagged
    ? `; backend risk: ${surfaced.join('; ')}`
    : lowFps >= riskFloor
      ? `; above the backend's ${riskFloor.toFixed(1)} fps risk floor, so not flagged by design`
      : ''
  const warning =
    `${label}: ${encodeBackend ?? 'encoder'} held ${lowFps.toFixed(2)} of ${requestedFps} fps; ` +
    take +
    risk
  return { failures, warning, underspeed }
}
