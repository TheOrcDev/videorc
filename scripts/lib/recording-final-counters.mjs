/**
 * What a finished take says it lost.
 *
 * The encoder reports its counters at most once every 2 s, so
 * `diagnostics.stats` read just before Stop misses the end of a short take:
 * in run 51698683658 it covered about 4 of 6 s, and a 2 s gap after the last
 * report read as "0 skipped". Reading `diagnostics.stats` after Stop is no way
 * out either: the Clips buffer starts its own session right away and resets
 * those numbers.
 *
 * Every take ends with one `recording-frame-accounting` health event, written
 * after its encoder has ended, from its last report, under its own session id.
 * That line is the source here.
 */

const FRAME_ACCOUNTING_CODE = 'recording-frame-accounting'

const optionalMs = (value) => (value === 'n/a' ? null : Number.parseInt(value, 10))

/**
 * The encoder's final counters out of one accounting line, by their
 * `diagnostics.stats` names, or null when any part of them is missing: a
 * changed line must fail the run, never read as zeros.
 *
 * With separate record and stream encoders the line counts pressure, skips and
 * gaps over both, but submitted and encoded pictures for the recording alone.
 * `separateLegs` says so, and the recording's own counts stay out: under the
 * `diagnostics.stats` names they would read as both encoders' totals.
 */
export function parseFinalBridgeCounters(message) {
  const text = typeof message === 'string' ? message : ''
  const pressure = text.match(
    /output pressure: depth \d+ \(high-water (\d+)\), oldest \S+ \(high-water (n\/a|\d+ms)\), last progress [^,]+, pressure (\d+) \/ recoveries (\d+) \/ pre-encode skips (\d+) \/ schedule gaps (\d+)ms, stages [^,]+, encoded-AU drops (\d+)/
  )
  const submitted = text.match(
    /submitted( \(recording leg\))?: \d+ \(mf \d+\), coalesced-dropped (\d+), encoder-dropped (\d+)/
  )
  const encoded = text.match(
    /encoded output(?: \(recording leg\))?: (\d+) frames \(\d+ bytes, (\d+) errors\)/
  )
  if (!pressure || !submitted || !encoded) return null
  const separateLegs = submitted[1] !== undefined
  return {
    separateLegs,
    encoderBridgeOutputQueueHighWaterFrames: Number(pressure[1]),
    encoderBridgeOutputQueueOldestFrameAgeHighWaterMs: optionalMs(pressure[2]),
    encoderBridgeOutputQueueCapacityPressureEvents: Number(pressure[3]),
    encoderBridgeOutputPressureRecoveryEvents: Number(pressure[4]),
    encoderBridgeOutputPreEncodeSkippedFrames: Number(pressure[5]),
    encoderBridgeScheduleSkippedMs: Number(pressure[6]),
    encoderBridgeEncodedAccessUnitDroppedFrames: Number(pressure[7]),
    ...(separateLegs
      ? {}
      : {
          encoderBridgeOutputQueueDroppedFrames: Number(submitted[2]),
          encoderBridgeDroppedFrames: Number(submitted[3]),
          encoderBridgeEncodedOutputFrames: Number(encoded[1]),
          encoderBridgeEncodedOutputErrors: Number(encoded[2])
        })
  }
}

/** The final counters in a session's health events, or null. */
export function finalBridgeCountersFromEvents(events, sessionId) {
  const event = (Array.isArray(events) ? events : []).find(
    (entry) => entry?.code === FRAME_ACCOUNTING_CODE && entry.sessionId === sessionId
  )
  return event ? parseFinalBridgeCounters(event.message) : null
}

/**
 * Asks for a stopped session's health events until its final counters are
 * there. Throws when they never come: a take without them can't be judged.
 */
export async function readFinalBridgeCounters({
  listHealthEvents,
  sessionId,
  timeoutMs = 5000,
  pollMs = 100,
  now = Date.now,
  sleep = (delayMs) => new Promise((resolveSleep) => setTimeout(resolveSleep, delayMs))
}) {
  if (!sessionId) throw new Error('the final encoder numbers need a session id')
  const deadline = now() + timeoutMs
  while (true) {
    const answer = await listHealthEvents(sessionId)
    const counters = finalBridgeCountersFromEvents(answer?.events, sessionId)
    if (counters) return counters
    if (now() >= deadline) {
      throw new Error(
        `session ${sessionId} reported no readable ${FRAME_ACCOUNTING_CODE} line after Stop`
      )
    }
    await sleep(pollMs)
  }
}

/**
 * Where a file's missing pictures went: skipped one by one while the encoder
 * was full, left out in gaps because the recording was half a second behind, or
 * neither (a loss no counter names). `notCounted` is negative when more was counted than
 * is missing, as when the last ticks before Stop were skipped. Null without
 * frame counts, and with separate record and stream encoders: their skips are
 * counted together, so they don't explain the recording's file.
 */
export function explainMissingPictures({ metrics, counters, fps }) {
  const expected = metrics?.expectedFrames
  const observed = metrics?.observedFrames
  if (!Number.isInteger(expected) || !Number.isInteger(observed) || !(fps > 0)) return null
  if (counters?.separateLegs) return null
  const skipped = counters?.encoderBridgeOutputPreEncodeSkippedFrames ?? 0
  const stallGapMs = counters?.encoderBridgeScheduleSkippedMs ?? 0
  const stallGapPictures = Math.round((stallGapMs * fps) / 1000)
  const missing = expected - observed
  return {
    expected,
    observed,
    missing,
    skipped,
    stallGapMs,
    stallGapPictures,
    notCounted: missing - skipped - stallGapPictures
  }
}

/** One line for the run's log, or null when nothing was lost or counted. */
export function missingPicturesLine(label, loss) {
  if (!loss) return null
  if (Math.abs(loss.missing) <= 1 && loss.skipped === 0 && loss.stallGapMs === 0) return null
  return (
    `[matrix:${label}] pictures: ${loss.observed} of ${loss.expected}, ${loss.missing} missing; ` +
    `counted after Stop: ${loss.skipped} skipped while the encoder was full, ` +
    `${loss.stallGapPictures} in stall gaps (${loss.stallGapMs} ms); not counted: ${loss.notCounted}`
  )
}
