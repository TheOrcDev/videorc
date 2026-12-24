import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import {
  FIXTURE_COLOURS,
  SCENE_SAMPLE,
  assessCameraFile,
  assessCutOutput,
  assessLayoutRuns,
  assessPoolRecording,
  assessReadyCameras,
  assessSameFrameCuts,
  cameraInColour,
  cameraRuns,
  counterDistance,
  layoutRuns,
  numberedFixtureCameraId,
  pictureOffset,
  readFrames
} from './multi-camera-smoke.mjs'
import { isFixtureDeviceId } from './smoke-fixture-devices.mjs'

const frame = (camera, counter) => ({ camera, counter })
const sample = (camera, counter) => {
  const colour = camera ? FIXTURE_COLOURS[camera - 1] : [0, 0, 0]
  const cells = Array.from({ length: 20 }, (_, cell) =>
    (cell < 4 ? cell + 1 === camera : (counter >> (19 - cell)) & 1) ? 235 : 16
  )
  return Buffer.from([
    ...Array.from({ length: 20 }, () => colour).flat(),
    ...cells.flatMap((cell) => [cell, cell, cell])
  ])
}

test('the colours are the ones the backend draws', () => {
  const source = readFileSync(
    new URL('../../crates/videorc-backend/src/camera_fixture.rs', import.meta.url),
    'utf8'
  )
  const block = /NUMBERED_FIXTURE_COLOURS[^=]*=\s*(\[\[[\s\S]*?\]\]);/.exec(source)?.[1]
  assert.deepEqual(JSON.parse(block.replace(/,\s*\]/g, ']')), FIXTURE_COLOURS)
})

test('numbered fixtures are fixtures to every smoke', () => {
  for (const number of [1, 2, 3, 4]) assert.ok(isFixtureDeviceId(numberedFixtureCameraId(number)))
  assert.ok(!isFixtureDeviceId(numberedFixtureCameraId(5)))
})

test('a frame says which camera it is and which of its frames', () => {
  const frames = readFrames(Buffer.concat([sample(1, 5), sample(3, 40_001), sample(null, 0)]))
  assert.deepEqual(frames, [frame(1, 5), frame(3, 40_001), frame(null, null)])
  assert.equal(cameraInColour([215, 50, 20]), 1)
  assert.equal(cameraInColour([128, 128, 128]), null)
  assert.equal(counterDistance(65_530, 4), 10)
  assert.deepEqual(cameraRuns(frames.slice(0, 1).concat(frames.slice(0, 1))), [
    { camera: 1, start: 0, frames: 2 }
  ])
})

test('the pool recording: one camera only, and it kept running while off air', () => {
  const count = (camera, from, length) =>
    Array.from({ length }, (_, index) => frame(camera, camera ? from + index : null))
  const options = { onAir: 1, fps: 30, awaySeconds: 3 }
  const good = [...count(1, 0, 60), ...count(null, 0, 90), ...count(1, 150, 60)]
  assert.deepEqual(assessPoolRecording(good, options), { failures: [], gapFrames: 91 })
  const restarted = [...count(1, 100, 60), ...count(null, 0, 90), ...count(1, 0, 60)]
  assert.match(assessPoolRecording(restarted, options).failures[0], /restarted or stalled/)
  const leaked = [...count(1, 0, 60), ...count(2, 0, 1), ...count(1, 61, 60)]
  assert.match(assessPoolRecording(leaked, options).failures[0], /camera 2 is on the recording/)
})

test('a cut is clean, on time, and on the same frame in every output', () => {
  const count = (camera, from, length) =>
    Array.from({ length }, (_, index) => frame(camera, camera ? from + index : null))
  const options = { order: [1, 2, 1], cutSeconds: [10, 12], fps: 30 }
  const good = [...count(null, 0, 2), ...count(1, 0, 90), ...count(2, 90, 60), ...count(1, 150, 30)]
  const { failures, cuts } = assessCutOutput(good, options)
  assert.deepEqual(failures, [])
  assert.deepEqual(cuts, [
    { frame: 92, camera: 2, counter: 90 },
    { frame: 152, camera: 1, counter: 150 }
  ])
  assert.deepEqual(assessSameFrameCuts(cuts, structuredClone(cuts)), [])
  assert.match(
    assessSameFrameCuts(cuts, [{ ...cuts[0], counter: 91 }, cuts[1]])[0],
    /cut 1 starts on frame 90/
  )
  const black = [...count(1, 0, 90), ...count(null, 0, 1), ...count(2, 91, 60), ...count(1, 151, 9)]
  assert.match(assessCutOutput(black, options).failures[0], /it shows \[1,null,2,1\]/)
  const late = [...count(1, 0, 90), ...count(2, 90, 70), ...count(1, 160, 30)]
  assert.match(assessCutOutput(late, options).failures[0], /70 frames apart, expected 60\.0/)
})

test('a scene with two cameras is read by the camera in each box', () => {
  const layouts = [
    {
      name: 'split',
      points: [
        [0.25, 0.2, 1],
        [0.75, 0.2, 2]
      ]
    },
    {
      name: 'one',
      points: [
        [0.25, 0.2, 1],
        [0.75, 0.2, 1]
      ]
    }
  ]
  const frameOf = (left, right) =>
    Buffer.from(
      Array.from({ length: SCENE_SAMPLE.width * SCENE_SAMPLE.height }, (_, pixel) =>
        pixel % SCENE_SAMPLE.width < SCENE_SAMPLE.width / 2 ? left : right
      ).flat()
    )
  const [red, green] = FIXTURE_COLOURS
  const black = [0, 0, 0]
  const split = frameOf(red, green)
  const runs = (frames) => layoutRuns(Buffer.concat(frames), layouts)
  const good = runs([frameOf(black, black), split, split, frameOf(red, red)])
  assert.deepEqual(good.at(1), { name: 'split', start: 1, frames: 2 })
  assert.deepEqual(assessLayoutRuns(good, ['split', 'one']), [])
  // The first camera in both boxes, or a hole, is never the split.
  assert.equal(assessLayoutRuns(runs([frameOf(red, red)]), ['split']).length, 1)
  assert.equal(assessLayoutRuns(runs([split, frameOf(red, black)]), ['split']).length, 1)
})

test('a ready camera runs, stays running and keeps its rate', () => {
  const status = (state, fps) => ({ cameras: [{ cameraId: 'a', state, mode: { fps } }] })
  const options = { cameraIds: ['a'], fps: 30 }
  assert.deepEqual(
    assessReadyCameras([status('starting'), status('running', 30), status('running', 29)], options),
    []
  )
  assert.match(
    assessReadyCameras(
      [status('running', 30), status('starting'), status('running', 30)],
      options
    )[0],
    /left running/
  )
  assert.match(assessReadyCameras([status('running', 20)], options)[0], /runs at 20 fps/)
  assert.match(assessReadyCameras([status('failed')], options)[0], /never ran/)
})

test("a camera's own file shows that camera only, and never stands still", () => {
  const run = (camera, count, from = 0) =>
    Array.from({ length: count }, (_, index) => frame(camera, from + index))
  const judge = (frames) => assessCameraFile(frames, { camera: 2, fps: 30 })
  assert.deepEqual(judge([frame(null, null), ...run(2, 90)]), [])
  assert.match(judge([...run(2, 40), ...run(1, 1), ...run(2, 40, 41)])[0], /shows \[2,1,2\]/)
  assert.match(judge([...run(2, 40), frame(null, null)])[0], /shows \[2,null\]/)
  const stuck = Array.from({ length: 31 }, () => frame(2, 40))
  assert.match(judge([...run(2, 40), ...stuck])[0], /stands still for 30 frames/)
})

test('a camera file is measured against Combined at the same moments', () => {
  const run = (camera, from, length) =>
    Array.from({ length }, (_, index) => frame(camera, (from + index) % 65_536))
  const combined = [...run(1, 100, 30), ...run(2, 65_530, 30)]
  const offset = (file, camera) => pictureOffset(combined, file, { camera })
  assert.equal(offset(run(1, 100, 60), 1), 0)
  assert.equal(offset(run(1, 97, 60), 1), -3)
  assert.equal(offset(run(2, 65_502, 60), 2), 2)
  assert.equal(offset(run(3, 0, 60), 3), null)
})
