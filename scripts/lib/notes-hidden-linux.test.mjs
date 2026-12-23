import assert from 'node:assert/strict'
import test from 'node:test'

import { NOTES_MARKER } from './notes-capture.mjs'
import {
  hiddenFailures,
  markedWithoutNotes,
  mostBlack,
  readHiddenFrames,
  wholeRows
} from './notes-hidden-linux.mjs'

const width = 20
const height = 10
let tick = 0
/** Grey, with a last pixel that moves, and `pixels` of `color` at the start. */
const frame = (color, pixels = 0) => {
  const bytes = Buffer.alloc(width * height * 3, 90)
  bytes[bytes.length - 1] = 90 + (tick++ % 2) * 20
  for (let pixel = 0; pixel < pixels; pixel += 1) bytes.set(color, pixel * 3)
  return bytes
}
const read = (frames, more) =>
  readHiddenFrames(Buffer.concat(frames), { width, height, black: 0, ...more })
const times = (count, make) => Array.from({ length: count }, make)
const clean = times(40, () => frame())
const box = () => frame([0, 0, 0], 40)
const notes = () => frame(NOTES_MARKER, 40)

test('one frame with Notes is a leak, box or no box', () => {
  assert.deepEqual(hiddenFailures(read(clean)), [])
  assert.match(hiddenFailures(read([...clean, notes()]))[0], /1 of 41 frames/)
  assert.deepEqual(hiddenFailures({ ...read([...clean, box()]), blackBox: true }), [])
  assert.match(
    hiddenFailures({ ...read([...clean, box(), notes()]), blackBox: true })[0],
    /show Notes/
  )
})

test('a control that finds nothing, and a box that never came, prove nothing', () => {
  assert.deepEqual(hiddenFailures({ ...read([...clean, notes()]), mustShow: true }), [])
  assert.match(hiddenFailures({ ...read(clean), mustShow: true })[0], /proves nothing/)
  assert.match(hiddenFailures({ ...read(clean), blackBox: true })[0], /no black box/)
  assert.match(
    hiddenFailures({ ...read([...clean, box()]), blackBox: false })[0],
    /something black/
  )
  // Black that was there all along is another window.
  assert.deepEqual(hiddenFailures({ ...read(times(40, box)), blackBox: false }), [])
  assert.match(hiddenFailures(read([frame()]))[0], /only 1 frames/)
})

test('a stopped picture, or Notes gone at an end, proves nothing', () => {
  const still = frame()
  assert.match(hiddenFailures(read(times(40, () => still)))[0], /stood still/)
  assert.deepEqual(hiddenFailures({ ...read(times(40, box)), stays: 'box' }), [])
  // Sent away and never back.
  const away = [...times(20, box), ...times(20, () => frame())]
  assert.match(hiddenFailures({ ...read(away), stays: 'box' })[0], /black box isn't there/)
  assert.deepEqual(
    hiddenFailures({ ...read(times(40, notes)), stays: 'notes', mustShow: true }),
    []
  )
  const left = [...times(39, notes), frame()]
  assert.match(
    hiddenFailures({ ...read(left), stays: 'notes', mustShow: true })[0],
    /Notes isn't there/
  )
  // As black as it is without Notes: no box.
  const usual = mostBlack(Buffer.concat(times(3, box)), { width, height })
  assert.equal(usual, 0.2)
  assert.deepEqual(read(times(40, box), { black: usual }).ends.box, [0, 0])
  // And closed again, black where only the box should have been.
  assert.match(hiddenFailures({ ...read(times(40, box)), gone: true })[0], /prove nothing/)
  assert.deepEqual(hiddenFailures({ ...read(clean), gone: true }), [])
})

test('what is red without Notes is left out, and only that', () => {
  const stop = frame(NOTES_MARKER, 3)
  const size = { width, height }
  const ignore = markedWithoutNotes(Buffer.concat([...clean, stop]), size)
  assert.equal(
    ignore.reduce((sum, value) => sum + value, 0),
    8,
    'three pixels and those around'
  )
  const leak = readHiddenFrames(Buffer.concat([...clean, stop, notes()]), { ...size, ignore })
  assert.equal(leak.withNotes, 1)
  assert.equal(leak.worst, (40 - 8) / 200)
  const rows = wholeRows(ignore, size)
  assert.equal(rows.indexOf(0), 2 * width, 'the two rows it touches')
  assert.equal(rows.lastIndexOf(1), 2 * width - 1)
})
