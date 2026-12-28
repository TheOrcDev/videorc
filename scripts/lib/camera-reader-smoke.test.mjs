import assert from 'node:assert/strict'
import { test } from 'node:test'

import { assessEffectRead, assessRawRead, readerFailuresOfAnswer } from './camera-reader-smoke.mjs'

const video = { width: 1280, height: 720, fps: 30 }
const answer = (changes = {}) => ({
  open: true,
  ended: false,
  elapsedMs: 3000,
  frames: 30,
  fps: 10,
  skipped: 58,
  raw: 30,
  processed: 0,
  cover: 0,
  width: 1280,
  height: 720,
  zeroCopy: false,
  unreadable: 0,
  greyFrames: 30,
  greyWidth: 160,
  greyHeight: 90,
  ...changes
})

test('a read at the asked rate passes', () => {
  assert.deepEqual(readerFailuresOfAnswer(answer()), [])
  assert.deepEqual(assessRawRead(answer(), { hz: 10, video }), [])
  // Grey stops at ten a second whatever the reader asks for.
  const fast = answer({ frames: 89, raw: 89 })
  assert.deepEqual(assessRawRead(fast, { hz: 30, video }), [])
  const cover = answer({ raw: 0, cover: 30 })
  assert.deepEqual(assessEffectRead(cover, { stage: 'cover', hz: 10 }), [])
})

test('each way a read is wrong fails', () => {
  const wrong = {
    'too slow': { frames: 20, raw: 20 },
    'too fast': { frames: 90, raw: 90 },
    closed: { open: false },
    ended: { ended: true },
    'no pixels': { unreadable: 1 },
    'grey too often': { greyFrames: 90 },
    'no grey': { greyFrames: 0, greyWidth: 0, greyHeight: 0 },
    'grey over half the size': { greyWidth: 1280, greyHeight: 720 },
    'a processed frame with no effect on': { raw: 29, processed: 1 },
    'another size': { width: 640, height: 360 }
  }
  for (const [name, changes] of Object.entries(wrong)) {
    assert.notDeepEqual(assessRawRead(answer(changes), { hz: 10, video }), [], name)
  }
})

test('one raw frame with an effect on fails', () => {
  const leak = answer({ raw: 1, processed: 29 })
  assert.notDeepEqual(assessEffectRead(leak, { stage: 'processed', hz: 10 }), [])
  const nothing = answer({ frames: 0, raw: 0 })
  assert.notDeepEqual(assessEffectRead(nothing, { stage: 'processed', hz: 10 }), [])
})

test('an answer with anything but counts, sizes and flags fails', () => {
  assert.notDeepEqual(readerFailuresOfAnswer(answer({ luma: [1, 2, 3] })), [])
  assert.notDeepEqual(readerFailuresOfAnswer(answer({ frames: 'iVBOR' })), [])
})
