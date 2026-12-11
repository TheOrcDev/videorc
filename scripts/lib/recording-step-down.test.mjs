import test from 'node:test'
import assert from 'node:assert/strict'

import {
  RECORDING_OUTPUT_STEPPED_DOWN_CODE,
  judgedTakeCanvas,
  resolveTakeCanvas
} from './recording-step-down.mjs'

const scenario = { label: 'cycle 0', width: 1920, height: 1080 }
const SESSION = '98c9c0e5-e81a-4020-92e8-8b6ff433c808'
// The event run 48598862635's record-latency smoke received (W198b).
const steppedDown = {
  level: 'warn',
  code: RECORDING_OUTPUT_STEPPED_DOWN_CODE,
  sessionId: SESSION,
  message:
    "This PC has no usable GPU video encoder, and its processor can't encode 1920x1080 in real time, so this recording is being made at 1280x720 instead. Pick 1280x720 or lower in Output settings."
}

test('a take with no sizes given is judged at the size the backend announced on Windows', () => {
  const canvas = judgedTakeCanvas({
    explicitWidth: null,
    explicitHeight: null,
    scenario,
    healthEvents: [steppedDown],
    sessionId: SESSION,
    platform: 'win32'
  })
  assert.equal(canvas.failure, null)
  assert.equal(canvas.width, 1280)
  assert.equal(canvas.height, 720)
  assert.equal(canvas.steppedDown.message, steppedDown.message)
})

test('undefined sizes behave like missing ones', () => {
  const canvas = judgedTakeCanvas({
    scenario,
    healthEvents: [steppedDown],
    sessionId: SESSION,
    platform: 'win32'
  })
  assert.deepEqual([canvas.width, canvas.height], [1280, 720])
})

test('sizes given on the command line are judged as given, announcement or not', () => {
  const canvas = judgedTakeCanvas({
    explicitWidth: 1920,
    explicitHeight: 1080,
    scenario,
    healthEvents: [steppedDown],
    sessionId: SESSION,
    platform: 'win32'
  })
  assert.deepEqual([canvas.width, canvas.height, canvas.steppedDown], [1920, 1080, null])
})

test('with no announcement the requested size stands (a hardware encoder never steps down)', () => {
  const canvas = judgedTakeCanvas({
    scenario,
    healthEvents: [],
    sessionId: SESSION,
    platform: 'win32'
  })
  assert.deepEqual([canvas.width, canvas.height, canvas.steppedDown], [1920, 1080, null])
})

test('an announcement for another session does not apply', () => {
  const canvas = judgedTakeCanvas({
    scenario,
    healthEvents: [{ ...steppedDown, sessionId: 'another' }],
    sessionId: SESSION,
    platform: 'win32'
  })
  assert.deepEqual([canvas.width, canvas.height], [1920, 1080])
})

test('a step-down announced on macOS is a failure, never a smaller judged size', () => {
  const canvas = resolveTakeCanvas({
    scenario,
    healthEvents: [steppedDown],
    sessionId: SESSION,
    platform: 'darwin'
  })
  assert.match(canvas.failure, /on darwin, where it never should/)
  assert.deepEqual([canvas.width, canvas.height], [1920, 1080])
})

test('a step-down to a larger or odd size is refused', () => {
  for (const size of ['2560x1440', '1281x720', '1280x1024']) {
    const canvas = resolveTakeCanvas({
      scenario,
      healthEvents: [
        { ...steppedDown, message: `this recording is being made at ${size} instead` }
      ],
      sessionId: SESSION,
      platform: 'win32'
    })
    assert.ok(canvas.failure, size)
  }
})
