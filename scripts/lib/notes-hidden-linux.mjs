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
/** Rows left out for a sliding workspace may be this much of the picture. */
export const MAX_IGNORED_ROWS = 0.3
/** A red button's height: not all of its rows are in the marker colour each time. */
const BUTTON_ROWS = 0.045
/** So many frames at each end of a recording have to show what is there. */
export const END_FRAMES = 8
/** Something on the screen moves all the time; a stopped picture proves nothing. */
export const MIN_MOVING_FRAMES = 5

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
 * with a red control in it, and a button's height around it (a few pixels of
 * the Preview's own picture of one don't count). Notes, in the middle, keeps
 * its rows.
 */
export function wholeRows(ignore, { width, height }) {
  const rows = new Uint8Array(ignore.length)
  const around = Math.round(height * BUTTON_ROWS)
  for (let row = 0; row < height; row += 1) {
    const line = ignore.subarray(row * width, (row + 1) * width)
    if (line.reduce((sum, value) => sum + value, 0) >= width / 10)
      rows.fill(1, Math.max(0, row - around) * width, (row + 1 + around) * width)
  }
  return rows
}

/** Black pixels, as a share of the frame. */
const blackShare = (frame) => {
  let black = 0
  for (let at = 0; at < frame.length; at += 3)
    if (frame[at] < BLACK && frame[at + 1] < BLACK && frame[at + 2] < BLACK) black += 1
  return black / (frame.length / 3)
}

/** The most black in a frame of a recording without Notes. */
export function mostBlack(bytes, { width, height }) {
  const size = width * height * 3
  let most = 0
  for (let at = 0; at + size <= bytes.length; at += size)
    most = Math.max(most, blackShare(bytes.subarray(at, at + size)))
  return most
}

/**
 * Frames with Notes in them, the most of it in one, how much black came and
 * went, how many of the last 30 frames moved, and how many at each end show
 * Notes, or a black box over `black` (`mostBlack` without Notes).
 */
export function readHiddenFrames(bytes, { width, height, ignore, black: usual = 1 }) {
  const size = width * height * 3
  const count = Math.floor(bytes.length / size)
  const seen = { frames: count, withNotes: 0, worst: 0, blackGrew: 0, moving: 0 }
  const ends = { notes: [0, 0], box: [0, 0] }
  let least = 1
  let most = 0
  for (let index = 0; index < count; index += 1) {
    const frame = bytes.subarray(index * size, (index + 1) * size)
    let marked = 0
    for (let at = 0; at < size; at += 3) if (!ignore?.[at / 3] && near(frame, at)) marked += 1
    const notes = marked / (width * height)
    seen.worst = Math.max(seen.worst, notes)
    if (notes > MAX_CLEAN_RATIO) seen.withNotes += 1
    const black = blackShare(frame)
    least = Math.min(least, black)
    most = Math.max(most, black)
    if (index > 0 && index >= count - 30)
      seen.moving += Buffer.compare(frame, bytes.subarray((index - 1) * size, index * size)) ? 1 : 0
    for (const [end, near] of [index < END_FRAMES, index >= count - END_FRAMES].entries()) {
      if (near && notes >= MIN_SEEN_RATIO) ends.notes[end] += 1
      if (near && black >= usual + MIN_BOX_RATIO) ends.box[end] += 1
    }
  }
  seen.blackGrew = Math.max(0, most - least)
  return { ...seen, ends }
}

/**
 * `mustShow` is a control, or a desktop that can't hide Notes: it has to be
 * found, or the check sees nothing. Otherwise one frame with it is a leak.
 * `blackBox`, for a recording Notes opens in: true when a box has to come with
 * it, false when none may. `stays` names what has to be there at both ends of
 * a recording Notes is open in all along: 'notes' (a control) or 'box'. `gone`
 * is for Notes closed again: a "box" without it means the box proved nothing.
 */
export function hiddenFailures(seen) {
  const { frames, withNotes, worst, blackGrew, moving, ends, mustShow, blackBox, stays, gone } =
    seen
  if (frames < 30) return [`only ${frames} frames were recorded`]
  const failures = []
  if (moving < MIN_MOVING_FRAMES)
    failures.push(`the picture stood still (${moving} of the last 30 frames moved)`)
  if (stays && ends[stays].some((count) => count < END_FRAMES))
    failures.push(`${stays === 'box' ? 'the black box' : 'Notes'} isn't there at both ends`)
  if (gone && ends.box.some((count) => count > 0))
    failures.push('as much is black without Notes: the box checks prove nothing')
  if (mustShow) {
    if (worst < MIN_SEEN_RATIO) failures.push('Notes was not found: this check proves nothing')
    return failures
  }
  if (withNotes > 0) failures.push(`${withNotes} of ${frames} frames show Notes`)
  if (blackBox === true && blackGrew < MIN_BOX_RATIO)
    failures.push('no black box: Notes may not have been on screen')
  if (blackBox === false && blackGrew >= MIN_BOX_RATIO)
    failures.push('something black came in its place')
  return failures
}
