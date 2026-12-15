// Plan 263 R3: the pure parts of `smoke:ring-light-capture`: how a frame is
// searched for the ring light's marker colour, and each pass's verdict.

/** `WindowRole::RingLight.smoke_marker()`. */
export const RING_LIGHT_MARKER = [0xe0, 0xb0, 0x20]
/** A pixel within this of the marker on every channel counts. */
export const MARKER_TOLERANCE = 36
/** Under this share of marker pixels a capture is clean. */
export const MAX_CLEAN_RATIO = 0.002
/** Over this share the negative control saw the light. */
export const MIN_SEEN_RATIO = 0.01

/** The share of `rgb24` pixels near the marker. */
export function markerRatio(bytes, marker = RING_LIGHT_MARKER, tolerance = MARKER_TOLERANCE) {
  let hits = 0
  const pixels = Math.floor(bytes.length / 3)
  for (let i = 0; i < pixels * 3; i += 3) {
    if (
      Math.abs(bytes[i] - marker[0]) <= tolerance &&
      Math.abs(bytes[i + 1] - marker[1]) <= tolerance &&
      Math.abs(bytes[i + 2] - marker[2]) <= tolerance
    )
      hits += 1
  }
  return pixels ? hits / pixels : 0
}

/** A pass's verdict from its exclusion state and marker ratio. */
export function judgePass({ negative, exclusion, showsInCapture, ratio }) {
  const failures = []
  if (negative) {
    if (!showsInCapture)
      failures.push(`negative control: the state should say the light shows (${exclusion})`)
    if (!(ratio > MIN_SEEN_RATIO))
      failures.push(
        `negative control found ${ratio} marker pixels, not over ${MIN_SEEN_RATIO}: the check can't see the light, so it proves nothing (STOP)`
      )
  } else {
    if (exclusion !== 'confirmed')
      failures.push(`the exclusion is ${exclusion}, not confirmed by the matched ids`)
    if (!(ratio < MAX_CLEAN_RATIO))
      failures.push(`the recording holds ${ratio} marker pixels (limit ${MAX_CLEAN_RATIO})`)
  }
  return { pass: failures.length === 0, failures }
}
