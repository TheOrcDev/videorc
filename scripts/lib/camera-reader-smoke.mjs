// What `pnpm smoke:camera-vision -- --reader` (plan 278 F1) expects of an
// answer of `test.cameraFrames.probe`.

/** How long one read lasts: 15 frames at the lowest rate the smoke asks for. */
export const READER_READ_MS = 3_000
const GREY_MAX_HZ = 10
const RATE_TOLERANCE = 0.1
const NUMBERS = [
  'elapsedMs',
  'frames',
  'fps',
  'skipped',
  'raw',
  'processed',
  'cover',
  'width',
  'height',
  'unreadable',
  'greyFrames',
  'greyWidth',
  'greyHeight'
]
const FLAGS = ['open', 'ended', 'zeroCopy']

/** An answer holds counts, sizes and flags, nothing a picture could hide in. */
export function readerFailuresOfAnswer(answer) {
  const failures = []
  for (const [key, value] of Object.entries(answer)) {
    const fine =
      (NUMBERS.includes(key) && Number.isFinite(value)) ||
      (FLAGS.includes(key) && typeof value === 'boolean')
    if (!fine) failures.push(`the answer carries ${key}: ${JSON.stringify(value)}`)
  }
  return failures
}

function offRate(frames, elapsedMs, hz) {
  // One frame either way: a read can begin just before or after a due time.
  const expected = (hz * elapsedMs) / 1000
  return Math.abs(frames - expected) > Math.max(1, expected * RATE_TOLERANCE)
}

function assessRead(answer, { hz }) {
  const failures = []
  if (!answer.open || answer.ended) {
    failures.push(`the camera was ${answer.open ? 'closed while read' : 'not open'}`)
  }
  if (answer.unreadable > 0) failures.push(`${answer.unreadable} frames had no readable pixels`)
  const greyHz = Math.min(hz, GREY_MAX_HZ)
  if (offRate(answer.greyFrames, answer.elapsedMs, greyHz)) {
    failures.push(
      `${answer.greyFrames} grey copies in ${answer.elapsedMs} ms, asked for ${greyHz} a second`
    )
  }
  if (
    Math.max(answer.greyWidth, answer.greyHeight) * 2 > Math.max(answer.width, answer.height) ||
    answer.greyWidth === 0
  ) {
    failures.push(
      `a grey copy is ${answer.greyWidth}×${answer.greyHeight} of ${answer.width}×${answer.height}`
    )
  }
  return failures
}

/** A camera with no effect: its own frames at the asked rate, none of them twice. */
export function assessRawRead(answer, { hz, video }) {
  const failures = assessRead(answer, { hz })
  const rate = Math.min(hz, video.fps)
  if (offRate(answer.frames, answer.elapsedMs, rate)) {
    failures.push(`${answer.frames} frames in ${answer.elapsedMs} ms, asked for ${rate} a second`)
  }
  if (answer.raw !== answer.frames) {
    failures.push(`${answer.frames - answer.raw} of ${answer.frames} frames are not the camera's`)
  }
  if (answer.width !== video.width || answer.height !== video.height) {
    failures.push(`the frames are ${answer.width}×${answer.height}`)
  }
  return failures
}

/** With an effect on: every frame at `stage`, never a raw one. */
export function assessEffectRead(answer, { stage, hz }) {
  const failures = assessRead(answer, { hz })
  if (answer.frames === 0 || answer[stage] !== answer.frames) {
    failures.push(`${answer[stage]} of ${answer.frames} frames are ${stage}, ${answer.raw} are raw`)
  }
  return failures
}
