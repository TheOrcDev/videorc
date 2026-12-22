// The pure parts of `smoke:notes-hidden-linux`: what each frame of a screen
// recording shows where Notes is, and whether that is right.

import { MIN_SEEN_RATIO, MAX_CLEAN_RATIO, NOTES_MARKER } from './notes-capture.mjs'
import { MARKER_TOLERANCE } from './ring-light-capture.mjs'

/** Hyprland's box is pure black. So can other windows be, but they stay. */
const BLACK = 12
/** The box came and went when black grew by this share between two frames. */
export const MIN_BOX_RATIO = 0.03

/** More than this in the marker colour without Notes, and the check is blind. */
export const MAX_IGNORED_RATIO = 0.05

const near = (bytes, at) =>
  NOTES_MARKER.every((value, i) => Math.abs(bytes[at + i] - value) <= MARKER_TOLERANCE)

/**
 * What is in the marker colour while Notes is closed (Stop recording is red
 * too), with a pixel around it: one byte per pixel, for `ignore`.
 */
export function markedWithoutNotes(bytes, { width, height }) {
  const ignore = new Uint8Array(width * height)
  for (let at = 0; at + 2 < bytes.length; at += 3) {
    if (!near(bytes, at)) continue
    const pixel = (at / 3) % (width * height)
    const [x, y] = [pixel % width, Math.floor(pixel / width)]
    for (let row = Math.max(0, y - 1); row <= Math.min(height - 1, y + 1); row += 1)
      for (let column = Math.max(0, x - 1); column <= Math.min(width - 1, x + 1); column += 1)
        ignore[row * width + column] = 1
  }
  return ignore
}

/**
 * The same for windows that slide sideways with their workspace: every row
 * with a red control in it (a few pixels of the Preview's own picture of one
 * don't count). Notes, in the middle, keeps its rows.
 */
export function wholeRows(ignore, { width, height }) {
  const rows = new Uint8Array(ignore.length)
  for (let row = 0; row < height; row += 1) {
    const line = ignore.subarray(row * width, (row + 1) * width)
    if (line.reduce((sum, value) => sum + value, 0) >= width / 10)
      rows.fill(1, row * width, (row + 1) * width)
  }
  return rows
}

/** Frames with Notes in them, the most of it in one, and how much black came and went. */
export function readHiddenFrames(bytes, { width, height, ignore }) {
  const size = width * height * 3
  const count = Math.floor(bytes.length / size)
  const seen = { frames: count, withNotes: 0, worst: 0, blackGrew: 0 }
  let least = 1
  let most = 0
  for (let index = 0; index < count; index += 1) {
    const frame = bytes.subarray(index * size, (index + 1) * size)
    let marked = 0
    for (let at = 0; at < size; at += 3) if (!ignore?.[at / 3] && near(frame, at)) marked += 1
    const notes = marked / (width * height)
    seen.worst = Math.max(seen.worst, notes)
    if (notes > MAX_CLEAN_RATIO) seen.withNotes += 1
    let black = 0
    for (let at = 0; at < size; at += 3)
      if (frame[at] < BLACK && frame[at + 1] < BLACK && frame[at + 2] < BLACK) black += 1
    least = Math.min(least, black / (width * height))
    most = Math.max(most, black / (width * height))
  }
  seen.blackGrew = Math.max(0, most - least)
  return seen
}

/**
 * `mustShow` is a control, or a desktop that can't hide Notes: it has to be
 * found, or the check sees nothing. Otherwise one frame with it is a leak.
 * `blackBox`, for a recording Notes opens in: true when a box has to come with
 * it, false when none may.
 */
export function hiddenFailures({ frames, withNotes, worst, blackGrew, mustShow, blackBox }) {
  if (frames < 30) return [`only ${frames} frames were recorded`]
  if (mustShow)
    return worst >= MIN_SEEN_RATIO ? [] : ['Notes was not found: this check proves nothing']
  const failures = []
  if (withNotes > 0) failures.push(`${withNotes} of ${frames} frames show Notes`)
  if (blackBox === true && blackGrew < MIN_BOX_RATIO)
    failures.push('no black box: Notes may not have been on screen')
  if (blackBox === false && blackGrew >= MIN_BOX_RATIO)
    failures.push('something black came in its place')
  return failures
}
