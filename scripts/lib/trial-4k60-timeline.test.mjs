import assert from 'node:assert/strict'
import { test } from 'node:test'

import { PICTURE_CLOCK, drawnAt } from './blind-spots-capture.mjs'
import {
  encodesOf,
  eventOf,
  graphOf,
  latencyOf,
  lineStamper,
  timeline,
  writtenEachSecond
} from './trial-4k60-timeline.mjs'

const READ =
  '[vist#0:0/rawvideo @ 0x1] demuxer -> ist_index:0:0 type:video pkt_pts:1234567890 pkt_pts_time:1234.57 pkt_dts:1'
const WRITTEN =
  '[vost#0:0/h264_videotoolbox @ 0x1] muxer <- pts:17 pts_time:0.017 dts:17 dts_time:0.017 duration:17 duration_time:0.017 size:15 latency(total:40.804ms, decode-filter: 3.95ms/9%, filter 19.361ms/47%, encode 17.279ms/42%)'

test('reads only the screen and the recording', () => {
  assert.deepEqual(eventOf(READ, 5), { kind: 'read', pts: 1234567890, wall: 5 })
  assert.equal(eventOf(WRITTEN, 6).pts, 17)
  assert.equal(eventOf(READ.replace('demuxer ->', 'demuxer+ffmpeg ->'), 5), null)
  assert.equal(eventOf(WRITTEN.replace('#0:0', '#1:0'), 5), null)
})

test('a line cut in two is one line, seen when it is whole', () => {
  const seen = []
  const feed = lineStamper((line, wall) => seen.push([line, wall]))
  feed('ab', 1)
  feed('c\nd\ne', 2)
  assert.deepEqual(seen, [
    ['abc', 2],
    ['d', 2]
  ])
})

test('each picture has its four times', () => {
  const zero = 1_000_000
  const events = [
    { kind: 'read', pts: 5_000_000, wall: zero + 40 },
    { kind: 'read', pts: 5_500_000, wall: zero + 900 },
    { kind: 'written', pts: 0, wall: zero + 100, latency: '' },
    { kind: 'written', pts: 500, wall: zero + 2000, latency: '' }
  ]
  const drawn = [...Array(30).fill(zero + 10), ...Array(12).fill(zero + 510)]
  const { pictures, video, input } = timeline({
    drawn,
    events,
    fps: 60,
    hostToWall: (pts) => zero + 20 + (pts - 5_000_000) / 1000,
    zero
  })
  assert.deepEqual(pictures, [
    { videoAt: 0, drawn: 0.01, captured: 0.02, read: 0.04, written: 0.1, shownFor: 0.5 },
    { videoAt: 0.5, drawn: 0.51, captured: 0.52, read: 0.9, written: 2, shownFor: 0.2 }
  ])
  assert.deepEqual(video, { frames: 42, seconds: 0.7 })
  assert.equal(input.longestGap, 0.5)
})

test('says where the time went and how often it encodes', () => {
  const latency = latencyOf(
    'total:1.5s, decode-filter: 3.95ms/9%, filter 19.361ms/47%, encode 17.279ms/42%'
  )
  assert.deepEqual(latency, { total: 1500, filter: 19.361, encode: 17.279 })
  assert.equal(encodesOf('-c:v h264_videotoolbox -b:v 50M a.mkv -c:v h264_videotoolbox b'), 2)
})

test('the graph names its kind and its pace', () => {
  const args = (graph) => `-i 1:none -filter_complex ${graph} -map [v_main] x.mkv`
  const plain = graphOf(args('[0:v]setpts=PTS-STARTPTS,scale=w=3840:h=2160[v]'))
  assert.equal(plain.kind, 'plain')
  assert.equal(plain.pace, 'captured screen')
  assert.match(graphOf(args('[0:v]scale=w=3840,fps=60[v]')).pace, /own clock/)
  const scene = graphOf(args('color=c=black:s=3840x2160:r=60[scene_canvas0];x[scene_background]'))
  assert.equal(scene.kind, 'scene')
  assert.equal(scene.background, true)
  assert.match(scene.pace, /own clock/)
})

test('written pictures are counted for each second', () => {
  const at = (wall) => ({ kind: 'written', wall })
  assert.deepEqual(writtenEachSecond([at(1000), at(1500), at(3200)], 1000), [2, 0, 1])
})

test('the time is read from a screen shown smaller on a background', () => {
  const video = { width: 320, height: 180 }
  const display = { x: 0, y: 0, width: 1024, height: 768 }
  const now = 1_790_000_000_000
  const value = Math.floor(now / PICTURE_CLOCK.stepMs) % 2 ** PICTURE_CLOCK.dataBits
  const bits = [...value.toString(2).padStart(PICTURE_CLOCK.dataBits, '0')].map(Number)
  const cells = [1, 0, ...bits, bits.reduce((sum, bit) => sum + bit, 0) % 2]
  const paint = (layer) => {
    const [wide, high] = [240 * layer, 180 * layer]
    const [left, top] = [(320 - wide) / 2, (180 - high) / 2]
    const frame = Buffer.alloc(320 * 180 * 3, 90)
    for (let y = 0; y < 180; y += 1)
      for (let x = 0; x < 320; x += 1) {
        const across = (x + 0.5 - left) / wide
        const down = (y + 0.5 - top) / high
        if (down < PICTURE_CLOCK.y0 || down > PICTURE_CLOCK.y1) continue
        const share = (across - PICTURE_CLOCK.x0) / (PICTURE_CLOCK.x1 - PICTURE_CLOCK.x0)
        if (share < 0 || share >= 1) continue
        frame.fill(
          cells[Math.floor(share * cells.length)] ? 255 : 0,
          (y * 320 + x) * 3,
          (y * 320 + x) * 3 + 3
        )
      }
    return frame
  }
  const shown = { display, place: display, nearMs: now }
  assert.equal(drawnAt(paint(1), video, shown), now)
  assert.equal(drawnAt(paint(0.8), video, { ...shown, layer: 0.8 }), now)
  assert.equal(drawnAt(paint(0.8), video, shown), null)
})
