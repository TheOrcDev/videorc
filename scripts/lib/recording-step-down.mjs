// What size a take is really recorded at. Windows record-only sessions with
// no hardware encoder are made smaller on purpose and the backend says so with
// a health event (recording.rs: select_windows_recordable_video and
// windows_recordable_video_health_message). Smokes that check a take's size
// judge it at the announced size, never silently at another.

/** The backend's health code for a Windows record-only canvas step-down. */
export const RECORDING_OUTPUT_STEPPED_DOWN_CODE = 'recording-output-stepped-down'

/**
 * The canvas a take is judged at. Windows record-only sessions with no
 * hardware encoder are recorded at a smaller size on purpose
 * (`select_windows_recordable_video` in recording.rs: OpenH264 is capped to
 * 720p on a 4-core CPU, 1080p above) and the backend says so with a
 * `recording-output-stepped-down` health event naming the size. The smoke then
 * expects that size, not the one it asked for. Anywhere else, or a step-down
 * that is not a same-aspect, smaller, even size, is a failure. Pure.
 */
export function resolveTakeCanvas({ scenario, healthEvents = [], sessionId, platform }) {
  const requested = { width: scenario.width, height: scenario.height }
  const events = healthEvents.filter(
    (event) =>
      event?.code === RECORDING_OUTPUT_STEPPED_DOWN_CODE &&
      (sessionId == null || event.sessionId == null || event.sessionId === sessionId)
  )
  if (events.length === 0) return { ...requested, steppedDown: null, failure: null }
  const message = String(events.at(-1).message ?? '')
  const refuse = (why) => ({
    ...requested,
    steppedDown: null,
    failure: `[${scenario.label}] ${why}: ${JSON.stringify(message)}`
  })
  if (platform !== 'win32') {
    return refuse(`the backend stepped the recording down on ${platform}, where it never should`)
  }
  const match = message.match(/being made at (\d+)x(\d+) instead/)
  if (!match) return refuse('the step-down notice names no recording size')
  const width = Number(match[1])
  const height = Number(match[2])
  const shortEdge = Math.min(width, height)
  const requestedShortEdge = Math.min(requested.width, requested.height)
  const sameAspect =
    Math.abs(width / height - requested.width / requested.height) <=
    0.01 * (requested.width / requested.height)
  if (
    !(width > 0 && height > 0) ||
    width % 2 !== 0 ||
    height % 2 !== 0 ||
    shortEdge >= requestedShortEdge ||
    !sameAspect
  ) {
    return refuse(
      `the step-down to ${width}x${height} is not a smaller, even, same-aspect size of ${requested.width}x${requested.height}`
    )
  }
  return { width, height, steppedDown: { width, height, message }, failure: null }
}

/**
 * The size a smoke judges one take at. Sizes passed on the command line
 * (`explicitWidth`/`explicitHeight`, null or undefined when not passed) are
 * judged as given; otherwise the requested profile, giving way only to a
 * step-down the backend announced for this session (`resolveTakeCanvas`).
 * W198b: record-latency took a missing size (null) for a given one, so it
 * never read the announcement and judged a 1280x720 take at 1920x1080. Pure.
 */
export function judgedTakeCanvas({
  explicitWidth = null,
  explicitHeight = null,
  scenario,
  healthEvents = [],
  sessionId,
  platform
}) {
  if (explicitWidth != null || explicitHeight != null) {
    return {
      width: explicitWidth ?? scenario.width,
      height: explicitHeight ?? scenario.height,
      steppedDown: null,
      failure: null
    }
  }
  return resolveTakeCanvas({ scenario, healthEvents, sessionId, platform })
}
