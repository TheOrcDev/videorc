import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import {
  NOTES_MARKER,
  judgeNotesPass,
  notesInSightFailures,
  readFrames,
  sharingTypeFailures
} from './notes-capture.mjs'

const width = 20
const height = 10
const frame = (paint) => {
  const bytes = Buffer.alloc(width * height * 3, 40)
  paint?.(bytes)
  return bytes
}
const moved = (step) => frame((bytes) => bytes.fill(200, step * 30, step * 30 + 60))
const notes = frame((bytes) => {
  for (let pixel = 0; pixel < 30; pixel += 1) bytes.set(NOTES_MARKER, pixel * 3)
})
const read = (frames) => ({
  ...readFrames(Buffer.concat(frames), { width, height, tail: 15 }),
  notesWindowId: 412,
  matched: [7, 412]
})
const clean = Array.from({ length: 15 }, (_, step) => moved(step))

test('a clean, moving recording passes', () => {
  assert.deepEqual(judgeNotesPass({ negative: false, ...read(clean) }), {
    pass: true,
    failures: []
  })
})

test('one single frame of Notes fails, and is named', () => {
  const result = read([...clean.slice(0, 2), notes, ...clean])
  assert.equal(result.frames, 18)
  const verdict = judgeNotesPass({ negative: false, ...result })
  assert.equal(verdict.pass, false)
  assert.match(verdict.failures[0], /1 of 18 frames show Notes, first at frame 2/)
})

test('a filter that never took Notes fails, however clean the frames', () => {
  for (const matched of [[7], null])
    assert.match(
      judgeNotesPass({ negative: false, ...read(clean), matched }).failures[0],
      /never took Notes/
    )
})

test('a picture that froze for good fails', () => {
  const verdict = judgeNotesPass({
    negative: false,
    ...read([...clean, ...Array.from({ length: 15 }, () => frame())])
  })
  assert.match(verdict.failures[0], /did not come back/)
})

test('a negative control that never sees Notes stops the check', () => {
  assert.equal(judgeNotesPass({ negative: true, ...read([...clean, notes]) }).pass, true)
  assert.match(judgeNotesPass({ negative: true, ...read(clean) }).failures[0], /STOP/)
  assert.match(judgeNotesPass({ negative: false, ...read([]) }).failures[0], /no frame/)
})

test('a setup that hides Notes by itself fails every pass', () => {
  const picture = { width: 1480, height: 924 }
  const notesWindow = { id: 412, layer: 1000, width: 640, height: 420 }
  const behind = { id: 9, layer: 1000, ...picture }
  const cursor = { id: 1, layer: 2147483630, width: 30, height: 30 }
  assert.deepEqual(notesInSightFailures([cursor, notesWindow, behind], 412, picture), [])
  assert.match(notesInSightFailures([behind, notesWindow], 412, picture)[0], /behind the test/)
  assert.match(notesInSightFailures([behind], 412, picture)[0], /not on screen/)
  assert.deepEqual(sharingTypeFailures('read-only'), [])
  for (const type of ['none', null]) assert.equal(sharingTypeFailures(type).length, 1)
  const setup = sharingTypeFailures('none')
  assert.equal(judgeNotesPass({ negative: false, ...read(clean), setup }).pass, false)
  assert.equal(judgeNotesPass({ negative: true, ...read([...clean, notes]), setup }).pass, false)
})

test('the marker is the one the app paints', () => {
  const rust = readFileSync(
    new URL('../../crates/videorc-app-core/src/desktop/capture_protection.rs', import.meta.url),
    'utf8'
  )
  const hex = NOTES_MARKER.map((channel) => channel.toString(16).padStart(2, '0')).join('')
  assert.ok(rust.includes(`WindowRole::Notes => "#${hex}"`), hex)
})
