import assert from 'node:assert/strict'
import test from 'node:test'

import {
  ROOM_STILL_BORDER,
  fastestChange,
  filmArguments,
  inStillBorder,
  pictureDifference,
  roomManifest,
  roomProblems
} from './room-pack.mjs'

const room = () => ({
  name: 'test-room',
  size: [1920, 1080],
  fps: 30,
  loops: [
    { name: 'arm', x: 1328, y: 216, w: 592, h: 624, frames: 600 },
    { name: 'carrier', x: 240, y: 792, w: 608, h: 288, frames: 510 }
  ],
  lights: [{ name: 'evening', seconds: 8, values: [0, 0.5, 1, 0.5] }]
})

test('a room that follows the rules has no problems', () => {
  assert.deepEqual(roomProblems(room()), [])
})

test('each broken rule is named', () => {
  const broken = (change) => {
    const value = room()
    change(value)
    return roomProblems(value).join(' ')
  }
  assert.match(
    broken((value) => (value.name = 'Test Room')),
    /name must be/
  )
  assert.match(
    broken((value) => (value.fps = 25)),
    /fps must be 30/
  )
  assert.match(
    broken((value) => (value.loops = [])),
    /1 to 6 films/
  )
  assert.match(
    broken((value) => (value.loops[0].x = 1329)),
    /must be even/
  )
  assert.match(
    broken((value) => (value.loops[0].x = 1400)),
    /outside the picture/
  )
  assert.match(
    broken((value) => (value.loops[1].x = 1000)),
    /arm and carrier overlap/
  )
  assert.match(
    broken((value) => (value.loops[1].name = 'arm')),
    /the same name/
  )
  assert.match(
    broken((value) => (value.loops[0].frames = 1500)),
    /million pixels together/
  )
  assert.match(
    broken((value) => (value.lights[0].values = [0, 2])),
    /between 0 and 1/
  )
  assert.match(
    broken((value) => (value.lights[0].seconds = 1)),
    /changes too fast/
  )
})

test('a light’s end leads back into its start', () => {
  assert.equal(fastestChange([0, 0, 0, 1], 4), 1)
})

test('a film needs no still border on the picture’s own edge', () => {
  const [arm] = room().loops
  const at = (x, y) => inStillBorder(arm, [1920, 1080], x, y)
  assert.equal(at(ROOM_STILL_BORDER - 1, 300), true)
  assert.equal(at(ROOM_STILL_BORDER, 300), false)
  assert.equal(at(591, 300), false)
  assert.equal(at(300, 623), true)
})

test('two pictures are compared by their largest colour step', () => {
  const a = Buffer.from([10, 10, 10, 50, 50, 50])
  const b = Buffer.from([10, 14, 11, 50, 50, 50])
  assert.deepEqual(pictureDifference(a, b, 2), { mean: 2, most: 4 })
  assert.deepEqual(
    pictureDifference(a, b, 2, (x) => x === 1),
    { mean: 0, most: 0 }
  )
})

test('a film is written in the colours the app turns back', () => {
  const line = filmArguments({ pictures: 'in/%04d.png', output: 'out.mp4', crf: 22 }).join(' ')
  assert.match(line, /out_color_matrix=bt709:out_range=tv,format=yuv420p/)
  assert.match(line, /-color_range tv/)
  assert.match(line, / out\.mp4$/)
})

test('the app’s list names every file', () => {
  const list = roomManifest(room(), 'evening')
  assert.equal(list.still, 'live-test-room-evening.webp')
  assert.deepEqual(
    [...list.loops, ...list.lights].map(({ file }) => file),
    ['room-test-room-arm.mp4', 'room-test-room-carrier.mp4', 'room-test-room-evening.webp']
  )
})
