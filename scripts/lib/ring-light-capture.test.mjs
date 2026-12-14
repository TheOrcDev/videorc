import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  MAX_CLEAN_RATIO,
  MIN_SEEN_RATIO,
  RING_LIGHT_MARKER,
  judgePass,
  markerRatio
} from './ring-light-capture.mjs'

const pixel = (rgb, count) => Array.from({ length: count }, () => rgb).flat()

test('the marker ratio counts pixels near the ring light marker only', () => {
  const frame = Uint8Array.from([
    ...pixel(RING_LIGHT_MARKER, 3),
    ...pixel([0xe8, 0xa8, 0x30], 1),
    ...pixel([255, 255, 255], 4),
    ...pixel([0, 0, 0], 2)
  ])
  assert.equal(markerRatio(frame), 0.4)
  assert.equal(markerRatio(new Uint8Array()), 0)
})

test('the filtered pass needs a confirmed exclusion and a clean capture', () => {
  assert.equal(
    judgePass({ negative: false, exclusion: 'confirmed', showsInCapture: false, ratio: 0 }).pass,
    true
  )
  const leaked = judgePass({
    negative: false,
    exclusion: 'confirmed',
    showsInCapture: false,
    ratio: MAX_CLEAN_RATIO
  })
  assert.equal(leaked.pass, false)
  const echoed = judgePass({
    negative: false,
    exclusion: 'unconfirmed',
    showsInCapture: true,
    ratio: 0
  })
  assert.equal(echoed.pass, false)
})

test('a negative control that cannot see the light fails the run', () => {
  assert.equal(
    judgePass({ negative: true, exclusion: 'unconfirmed', showsInCapture: true, ratio: 0.05 }).pass,
    true
  )
  const blind = judgePass({
    negative: true,
    exclusion: 'unconfirmed',
    showsInCapture: true,
    ratio: MIN_SEEN_RATIO
  })
  assert.equal(blind.pass, false)
  assert.match(blind.failures[0], /proves nothing/)
})
