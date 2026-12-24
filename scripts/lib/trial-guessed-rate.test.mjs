import assert from 'node:assert/strict'
import { test } from 'node:test'

import { asOnMain, packetNumbers, withFilter, withStandIn } from './trial-guessed-rate.mjs'

const INPUT = ['-probesize', '32', '-thread_queue_size', '16', '-f', 'avfoundation']
const APP = [
  ...['-n', ...INPUT, '-pixel_format', 'nv12', '-framerate', '60', '-i', '0:none'],
  ...['-f', 'f32le', '-ar', '48000', '-ac', '2', '-thread_queue_size', '512', '-i', 'SOUND'],
  ...['-filter_complex', '[0:v]crop=1:1[v];[v]split=2[a][b]', '-map', '[v_main]'],
  ...['-pix_fmt', 'yuv420p', '-g', '120', '-fps_mode', 'vfr', 'file:TAKE.mkv'],
  ...['-map', '[v_replay]', '-pix_fmt', 'yuv420p', '-fps_mode', 'vfr', 'RING/seg-%06d.ts']
]

test('only the inputs and the paths are replaced', () => {
  const args = withStandIn(APP, {
    camera: ['-re', '-f', 'nut', '-i', 'clip.nut'],
    sound: ['-f', 'lavfi', '-i', 'sine'],
    take: '/t/one',
    ring: '/t/ring'
  })
  assert.equal(
    args.join(' '),
    '-n -probesize 32 -thread_queue_size 16 -re -f nut -i clip.nut -f lavfi -i sine ' +
      '-filter_complex [0:v]crop=1:1[v];[v]split=2[a][b] -map [v_main] -pix_fmt yuv420p -g 120 ' +
      '-fps_mode vfr file:/t/one.mkv -map [v_replay] -pix_fmt yuv420p -fps_mode vfr /t/ring/seg-%06d.ts'
  )
  assert.throws(() => withStandIn(['-i', 'x'], {}), /no camera input/)
})

test('main has a clock in the graph and before each encoder', () => {
  const args = asOnMain(APP).join(' ')
  assert.match(args, /crop=1:1,fps=60\[v\];/)
  assert.equal(args.match(/-r 60 -pix_fmt yuv420p/g).length, 2)
  assert.ok(!args.includes('-fps_mode'))
  assert.match(withFilter(APP, 'fps=30').join(' '), /crop=1:1,fps=30\[v\];/)
})

test('a stream is told in numbers', () => {
  const packets = [0, 0.5, 1, 1.5, 2, 2.5, 3].map((at) => ({
    pts_time: String(at),
    dts_time: String(at),
    size: '125000',
    flags: at % 2 === 0 ? 'K__' : '___'
  }))
  assert.deepEqual(packetNumbers(packets), {
    pictures: 7,
    firstToLast: 3,
    gapMs: { least: 500, median: 500, most: 500 },
    timesNotRising: 0,
    dtsNotRising: 0,
    keyframes: 2,
    mostBetweenKeyframes: 2,
    medianBytes: 125000,
    leastBytes: 125000,
    megabitsPerSecond: 2.5
  })
})
