// The pure parts of `smoke:notes-capture`: how a recording is searched for
// the Notes window's marker colour, frame by frame, and each pass's verdict.

import { markerRatio } from './ring-light-capture.mjs'

/** `WindowRole::Notes.smoke_marker()`. */
export const NOTES_MARKER = [0xc4, 0x1e, 0x3a]
/** Under this share of marker pixels a frame is clean. */
export const MAX_CLEAN_RATIO = 0.002
/** Over this share a frame shows Notes. */
export const MIN_SEEN_RATIO = 0.01
/** The moving test picture must change at least this often at the end. */
export const MIN_MOVING_FRAMES = 10

/** Every frame's marker share, and how many of the last `tail` frames moved. */
export function readFrames(bytes, { width, height, tail = 30, marker = NOTES_MARKER }) {
  const size = width * height * 3
  const ratios = []
  let moving = 0
  const count = Math.floor(bytes.length / size)
  for (let index = 0; index < count; index += 1) {
    const frame = bytes.subarray(index * size, (index + 1) * size)
    ratios.push(markerRatio(frame, marker))
    if (index > 0 && index >= count - tail) {
      const before = bytes.subarray((index - 1) * size, index * size)
      if (!sameFrame(before, frame)) moving += 1
    }
  }
  return { frames: count, ratios, worst: Math.max(0, ...ratios), moving }
}

function sameFrame(a, b) {
  let different = 0
  for (let index = 0; index < a.length; index += 1) {
    if (Math.abs(a[index] - b[index]) > 24) different += 1
    if (different > 20) return false
  }
  return true
}

const near = (a, b) => Math.abs(a - b) <= 2
const size = (window) => `${window.width}x${window.height} at ${window.x},${window.y}`

/** Where the test picture is in the windows on screen, or -1. */
export function pictureAt(windows, picture) {
  return windows.findIndex((window) =>
    ['x', 'y', 'width', 'height'].every((side) => near(window[side], picture[side]))
  )
}

/**
 * Why the agreed screen is not covered: no window has the test picture's exact
 * place and size. `picture` is that place, worked out from the screen itself.
 */
export function coverFailures(windows, picture) {
  return pictureAt(windows, picture) < 0
    ? [`the test picture (${size(picture)}) is not on screen, or not where it was put`]
    : []
}

/**
 * What stops Notes from being seen even with nothing hiding it, from the
 * windows on screen, front to back (`CGWindowListCopyWindowInfo`, which reads
 * no picture). The list holds every screen's windows: Notes must lie wholly on
 * the test picture, and in front of it.
 */
export function notesInSightFailures(windows, notesWindowId, picture) {
  const missing = coverFailures(windows, picture)
  const at = windows.findIndex((window) => window.id === notesWindowId)
  if (at < 0) return [...missing, `Notes (window ${notesWindowId}) is not on screen`]
  if (missing.length > 0) return missing
  const coverAt = pictureAt(windows, picture)
  const [notes, cover] = [windows[at], windows[coverAt]]
  const failures = []
  if (coverAt < at)
    failures.push(
      `Notes (layer ${notes.layer}) is behind the test picture (window ${cover.id}, layer ${cover.layer})`
    )
  const inside =
    notes.width > 0 &&
    notes.height > 0 &&
    notes.x >= cover.x &&
    notes.y >= cover.y &&
    notes.x + notes.width <= cover.x + cover.width &&
    notes.y + notes.height <= cover.y + cover.height
  if (!inside) failures.push(`Notes (${size(notes)}) is not on the test picture (${size(cover)})`)
  return failures
}

/** Only Videorc's filter may hide Notes here, or the check proves macOS. */
export function sharingTypeFailures(sharingType) {
  return sharingType === 'read-only'
    ? []
    : [`Notes' sharing type is ${sharingType}, not read-only: macOS could hide it by itself`]
}

/** A pass's verdict. One frame that shows Notes fails the real passes. */
export function judgeNotesPass({
  negative,
  frames,
  ratios,
  worst,
  moving,
  notesWindowId,
  matched,
  setup = []
}) {
  const failures = setup.map((failure) => `proves nothing: ${failure}`)
  if (!(frames > 0)) failures.push('no frame could be read from the recording')
  if (negative) {
    if (!(worst > MIN_SEEN_RATIO))
      failures.push(
        `negative control: no frame shows Notes (worst ${worst}, needs over ${MIN_SEEN_RATIO}), so the check can't see it and proves nothing (STOP)`
      )
  } else {
    const leaked = ratios
      .map((ratio, index) => ({ ratio, index }))
      .filter(({ ratio }) => ratio >= MAX_CLEAN_RATIO)
    if (leaked.length > 0)
      failures.push(
        `${leaked.length} of ${frames} frames show Notes, first at frame ${leaked[0].index} (${leaked[0].ratio}, limit ${MAX_CLEAN_RATIO})`
      )
    if (typeof notesWindowId !== 'number' || !matched?.includes(notesWindowId))
      failures.push(
        `the capture's filter never took Notes (window ${notesWindowId}, filter holds ${JSON.stringify(matched ?? null)})`
      )
    if (moving < MIN_MOVING_FRAMES)
      failures.push(
        `the picture did not come back: ${moving} moving frames at the end, needs ${MIN_MOVING_FRAMES}`
      )
  }
  return { pass: failures.length === 0, failures }
}
