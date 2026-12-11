// A take's own `recording.status`, told apart from the Clips ring's.
//
// With Clips on (the default), the backend runs the ring as a replay-only
// session of its own (`replayOnly: true`, its own session id) whenever no take
// runs, and re-arms it a few hundred ms after a take ends. The Studio reads
// that ring as no session (#2939), but a raw `recording.status` poll sees
// `state: 'recording'` again. A smoke that waits for "not recording" after its
// Stop then waits on the ring, and passes only when a poll lands in the gap
// before the ring re-arms (a race a fast host loses).

/** The take has started: recording, and not the Clips ring alone. */
export function takeStarted(status) {
  return status?.state === 'recording' && status?.replayOnly !== true
}

/**
 * The take `takeId` has ended: its own session left `recording` and
 * `stopping`, or what runs now is the Clips ring or another session.
 */
export function takeEnded(takeId, status) {
  if (status?.replayOnly === true) return true
  if (takeId && status?.sessionId && status.sessionId !== takeId) return true
  return status?.state !== 'recording' && status?.state !== 'stopping'
}

/**
 * What the take ended as: the status seen at the end when it is the take's
 * own, else the take's start status marked idle (its output path is the
 * take's; the ring's status names no take file).
 */
export function endedTakeStatus(started, seen) {
  if (seen?.sessionId && seen.sessionId === started?.sessionId) return seen
  return { ...started, state: 'idle', replayOnly: undefined }
}
