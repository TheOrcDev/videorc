// W198: one line that says how a record-latency run ended, for the records dir
// and for a GitHub annotation. A hosted runner that is lost later in the job
// takes every step log with it; an annotation and a file uploaded by an earlier
// step survive, so the reason a run went red must be in both. Pure.

export const RECORD_LATENCY_OUTCOME_FILE = 'record-latency-outcome.txt'
export const RECORD_LATENCY_OUTCOME_JSON = 'record-latency-outcome.json'
const MAX_REASON_CHARS = 700

/** The failure's own words, without the smoke's prefix, on one line. */
export function failureReason(error) {
  const text =
    error instanceof Error ? (error.message ?? String(error)) : String(error ?? 'unknown')
  const oneLine = text
    .replace(/^record-latency smoke FAIL:\s*/, '')
    .replace(/\s*\n+\s*/g, ' | ')
    .trim()
  return oneLine.length > MAX_REASON_CHARS ? `${oneLine.slice(0, MAX_REASON_CHARS - 1)}…` : oneLine
}

/**
 * `PASS ...` or `FAIL at <phase>: <reason>`, with what the run had found by
 * then: cycles finished, the clip-buffer SKIP, the size the backend recorded
 * at, and any teardown failure.
 */
export function recordLatencyOutcomeLine({
  error = null,
  phase,
  cyclesDone = 0,
  cycles,
  ringGuarded = false,
  steppedDown = null,
  cleanupFailures = []
}) {
  const facts = [`${cyclesDone}/${cycles} cycles done`]
  if (ringGuarded) facts.push('clip buffer SKIP (software encoder guard)')
  if (steppedDown) facts.push(`takes judged at ${steppedDown}`)
  const teardown = cleanupFailures.map(
    (failure) => `${failure.owner}: ${failureReason(failure.error)}`
  )
  if (teardown.length > 0) facts.push(`teardown failed (${teardown.join('; ')})`)
  if (error) return `FAIL at ${phase}: ${failureReason(error)} [${facts.join(', ')}]`
  if (teardown.length > 0) return `FAIL at teardown [${facts.join(', ')}]`
  return `PASS [${facts.join(', ')}]`
}

/** A GitHub workflow command (`::error title=...::message`) with its text escaped. */
export function githubAnnotation(level, title, message) {
  const data = (value) =>
    String(value).replaceAll('%', '%25').replaceAll('\r', '%0D').replaceAll('\n', '%0A')
  const property = (value) => data(value).replaceAll(':', '%3A').replaceAll(',', '%2C')
  return `::${level} title=${property(title)}::${data(message)}`
}
