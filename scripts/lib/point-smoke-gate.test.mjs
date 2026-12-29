import assert from 'node:assert/strict'
import test from 'node:test'

import {
  POINT_PANEL,
  RING_ACCENT,
  createSpeechOnset,
  deployZoom,
  dimAround,
  findRing,
  highlightSize,
  isAccent,
  isHighlight,
  judgeMarks,
  machineAllowance,
  marksFromFrames,
  pointSmokeRefusal,
  readMark,
  recordingGates,
  ringSize
} from './point-smoke-gate.mjs'
import { DEFAULT_GATES, evaluateGates } from './recording-analyzer.mjs'

const WIDTH = 960
const HEIGHT = 540
const BASE = [92, 110, 128]
/** The test pattern's moving block: yellow, and never the ring's yellow. */
const PATTERN_BLOCK = [255, 245, 80]

function picture(paint = () => null) {
  const rgb = new Uint8Array(WIDTH * HEIGHT * 3)
  for (let y = 0; y < HEIGHT; y += 1) {
    for (let x = 0; x < WIDTH; x += 1) {
      rgb.set(paint(x, y) ?? BASE, (y * WIDTH + x) * 3)
    }
  }
  return { width: WIDTH, height: HEIGHT, rgb }
}

const { radius, stroke } = ringSize(WIDTH, HEIGHT)
const ringAt =
  (cx, cy, share = 1) =>
  (x, y) => {
    const [dx, dy] = [x - cx * WIDTH, y - cy * HEIGHT]
    const on = Math.abs(Math.hypot(dx, dy) - radius) <= stroke / 2
    return on && (Math.atan2(dy, dx) + Math.PI) / (2 * Math.PI) <= share ? RING_ACCENT : null
  }
const boxAt = (x0, y0, x1, y1) => (x, y) => {
  const inside = x >= x0 && x <= x1 && y >= y0 && y <= y1
  const edge = Math.min(x - x0, x1 - x, y - y0, y1 - y)
  return inside && edge < stroke ? RING_ACCENT : null
}
const highlightAt =
  (cx, cy, keeps = 0.6) =>
  (x, y) => {
    const { width, height } = highlightSize(WIDTH, HEIGHT)
    const inside = Math.abs(x - cx * WIDTH) <= width / 2 && Math.abs(y - cy * HEIGHT) <= height / 2
    return inside ? null : BASE.map((channel) => channel * keeps)
  }

test('the accent is the ring and not the test pattern', () => {
  assert.ok(isAccent(...RING_ACCENT))
  for (const colour of [PATTERN_BLOCK, [235, 235, 235], [220, 92, 180], BASE])
    assert.equal(isAccent(...colour), false, colour.join())
})

test('a ring is found where it is, beside a yellow block and stray pixels', () => {
  const ring = ringAt(0.25, 0.75)
  const found = findRing(
    picture((x, y) => {
      if (x > 600 && x < 720 && y > 60 && y < 160) return PATTERN_BLOCK
      if (y === 3 && x < 40) return RING_ACCENT
      return ring(x, y)
    })
  )
  assert.equal(found.kind, 'circle')
  assert.ok(Math.abs(found.x - 0.25) < 0.005 && Math.abs(found.y - 0.75) < 0.005)
})

test('no ring, most of a ring and an accent slab are no ring', () => {
  assert.equal(findRing(picture()), null)
  // Clock digits of the test pattern came to 0.71 of a circle on a hosted Mac.
  assert.equal(findRing(picture(ringAt(0.5, 0.5, 0.78)), undefined, { boxes: false }), null)
  assert.equal(findRing(picture(ringAt(0.5, 0.5, 0.5))), null)
  assert.equal(
    findRing(picture((x, y) => (Math.hypot(x - 300, y - 300) < 60 ? RING_ACCENT : null)))?.kind,
    undefined
  )
})

test('the ring around a named thing is a box with its size', () => {
  const found = findRing(picture(boxAt(480, 270, 672, 324)))
  assert.equal(found.kind, 'box')
  assert.ok(Math.abs(found.x - 0.6) < 0.005 && Math.abs(found.y - 0.55) < 0.005)
  assert.ok(Math.abs(found.box.w - 0.2) < 0.01 && Math.abs(found.box.h - 0.1) < 0.01)
})

test('yellow of the test pattern is no box where nothing can be named', () => {
  const yellow = picture(boxAt(480, 270, 672, 324))
  assert.equal(findRing(yellow, undefined, { boxes: false }), null)
  assert.equal(readMark(yellow, { boxes: false }), null)
  assert.equal(readMark(yellow).kind, 'box')
  // The pointer's own ring is still one.
  assert.equal(readMark(picture(ringAt(0.25, 0.75)), { boxes: false }).kind, 'circle')
})

test('a highlight dims all four sides, only where it is', () => {
  const frame = picture(highlightAt(0.7, 0.6))
  assert.ok(isHighlight(dimAround(frame, { x: 0.7, y: 0.6 })))
  assert.equal(isHighlight(dimAround(frame, { x: 0.62, y: 0.6 })), false)
  assert.equal(isHighlight(dimAround(picture(), { x: 0.7, y: 0.6 })), false)
  // Half faded in is not a whole highlight.
  assert.equal(
    isHighlight(dimAround(picture(highlightAt(0.7, 0.6, 0.8)), { x: 0.7, y: 0.6 })),
    false
  )
  assert.deepEqual(readMark(frame, { highlights: [{ x: 0.7, y: 0.6 }] }), {
    look: 'highlight',
    x: 0.7,
    y: 0.6
  })
})

test('a highlight around words is found though their letters fill it', () => {
  const spot = POINT_PANEL.error
  const [halfWidth, halfHeight] = [(spot.size.w * WIDTH) / 2, (spot.size.h * HEIGHT) / 2]
  // Point leaves 12 pixels around the words at 1080p: 6 here. The letters are
  // darker than the dimmed page around the box.
  const words = (keeps) => (x, y) => {
    const [dx, dy] = [Math.abs(x - spot.x * WIDTH), Math.abs(y - spot.y * HEIGHT)]
    if (dx <= halfWidth - 6 && dy <= halfHeight - 6 && x % 6 < 4) return [200, 48, 40]
    const page = [240, 241, 243]
    return dx <= halfWidth && dy <= halfHeight ? page : page.map((channel) => channel * keeps)
  }
  assert.ok(isHighlight(dimAround(picture(words(0.6)), spot)))
  assert.equal(isHighlight(dimAround(picture(words(1)), spot)), false)
  assert.equal(isHighlight(dimAround(picture(words(0.8)), spot)), false)
})

test('the test pattern moving through a mark changes nothing', () => {
  // Its bars and its block lie across the box and behind the ring; the
  // timecode cells along the top come close to the ring's yellow.
  const cells = (x, y) => (y < 14 && x < WIDTH * 0.7 && x % 60 < 45 ? [252, 230, 114] : null)
  const under = (x, y) =>
    cells(x, y) ??
    (y >= 330 && y < 400 ? [220, 92, 180] : null) ??
    (x >= 640 && x < 740 ? [235, 235, 235] : null) ??
    (x >= 180 && x < 380 && y >= 300 ? PATTERN_BLOCK : BASE)
  const drawn = ringAt(0.25, 0.75)
  const found = findRing(picture((x, y) => drawn(x, y) ?? under(x, y)))
  assert.equal(found?.kind, 'circle')
  assert.ok(Math.abs(found.x - 0.25) < 0.01 && Math.abs(found.y - 0.75) < 0.01)
  assert.equal(findRing(picture(under)), null)

  const spot = { x: 0.7, y: 0.6 }
  const hole = highlightAt(spot.x, spot.y)
  const lit = picture((x, y) => (hole(x, y) ? under(x, y).map((c) => c * 0.6) : under(x, y)))
  assert.deepEqual(readMark(lit, { highlights: [spot] }), { look: 'highlight', ...spot })
  assert.equal(readMark(picture(under), { highlights: [spot] }), null)
})

test('yellow areas in the ring colour hide no ring and make none', () => {
  // A small colour shift in a file turns the timecode cells into the ring's
  // yellow. They come and go with the time, and cut one mark into pieces.
  const yellow = (x, y) =>
    (y < 15 && x < WIDTH * 0.9 && x % 60 < 45) || (x >= 500 && x < 695 && y >= 250 && y < 445)
      ? RING_ACCENT
      : null
  assert.equal(readMark(picture(yellow), { boxes: false }), null)
  for (const [cx, cy] of [
    [0.25, 0.75],
    [0.3, 0.3],
    [0.75, 0.2]
  ]) {
    const drawn = ringAt(cx, cy)
    const found = findRing(picture((x, y) => drawn(x, y) ?? yellow(x, y)))
    assert.equal(found?.kind, 'circle')
    assert.ok(Math.abs(found.x - cx) < 0.01 && Math.abs(found.y - cy) < 0.01)
  }
})

const ring = (x, y) => ({ look: 'circle', kind: 'circle', x, y })
const frames = (...parts) => parts.flatMap(([count, reading]) => Array(count).fill(reading))

test('marks come out in order, over a missed frame but not over a gap', () => {
  const marks = marksFromFrames(
    frames(
      [10, null],
      [30, ring(0.25, 0.75)],
      [2, null],
      [30, ring(0.25, 0.75)],
      [30, null],
      [1, ring(0.25, 0.75)],
      [30, null]
    ),
    { fps: 30 }
  )
  assert.deepEqual(
    marks.map(({ frames: count, seconds, cut }) => [count, Math.round(seconds * 30), cut]),
    [
      [60, 62, false],
      [1, 1, false]
    ]
  )
})

test('a mark that moves on at once is a second mark', () => {
  const marks = marksFromFrames(frames([5, ring(0.2, 0.2)], [5, ring(0.8, 0.2)], [1, null]), {
    fps: 30
  })
  assert.equal(marks.length, 2)
})

const want = (name, x, y, more) => ({
  name,
  look: 'circle',
  kind: 'circle',
  x,
  y,
  minSeconds: 1.9,
  maxSeconds: 2.7,
  ...more
})
const twoMarks = marksFromFrames(
  frames([10, null], [66, ring(0.25, 0.75)], [30, null], [66, ring(0.75, 0.25)], [10, null]),
  { fps: 30 }
)

test('the marks asked for pass; moved, long, extra and missing ones fail', () => {
  const expected = [want('one', 0.25, 0.75), want('two', 0.75, 0.25)]
  assert.deepEqual(judgeMarks(twoMarks, expected).failures, [])
  const failsWith = (list, pattern) =>
    assert.match(judgeMarks(twoMarks, list).failures.join('\n'), pattern)
  failsWith([want('one', 0.3, 0.75), expected[1]], /one: x is 0\.250, 5\.0 % of the canvas/)
  failsWith(
    [want('one', 0.25, 0.75, { maxSeconds: 2 }), expected[1]],
    /one: shown for 2\.20 s, over 2 s/
  )
  failsWith(
    [want('one', 0.25, 0.75, { minSeconds: 3 }), expected[1]],
    /one: shown for 2\.20 s, under 3 s/
  )
  failsWith([expected[0]], /2 marks where 1 were expected/)
  failsWith([...expected, want('three', 0.5, 0.5)], /three: no mark/)
  failsWith(
    [want('one', 0.25, 0.75, { look: 'highlight' }), expected[1]],
    /a circle, not a highlight/
  )
})

test('a Clip is judged on the end of the list, its first mark cut short', () => {
  const expected = [want('one', 0.25, 0.75), want('two', 0.75, 0.25), want('three', 0.5, 0.5)]
  const clip = marksFromFrames(
    frames([20, ring(0.75, 0.25)], [30, null], [66, ring(0.5, 0.5)], [10, null]),
    { fps: 30 }
  )
  assert.deepEqual(judgeMarks(clip, expected, { tail: true, minMarks: 2 }).failures, [])
  assert.equal(judgeMarks(clip.slice(1), expected, { tail: true, minMarks: 2 }).ok, false)
  assert.equal(judgeMarks([], expected, { tail: true, minMarks: 2 }).ok, false)
})

test('the speech onset is the stream time of the first loud 20 ms after arming', () => {
  const rate = 16_000
  const onset = createSpeechOnset({ rate })
  const sound = (seconds, level) => {
    const samples = new Int16Array(Math.round(rate * seconds))
    for (let i = 0; i < samples.length; i += 1) samples[i] = Math.sin(i / 5) * level * 32767
    return new Uint8Array(samples.buffer)
  }
  onset.push(sound(1, 0.3))
  assert.equal(onset.startedAt, null)
  onset.arm()
  onset.push(sound(0.5, 0.001))
  assert.equal(onset.startedAt, null)
  onset.push(sound(0.3, 0.3))
  assert.equal(onset.startedAt, 1.5)
  onset.push(sound(0.3, 0.3))
  assert.equal(onset.startedAt, 1.5)
  assert.ok(Math.abs(onset.secondsReceived - 2.1) < 1e-9)
})

/** The panel's Deploy button, `times` its size around its own middle. */
const deployAt =
  (times, keeps = 1) =>
  (x, y) => {
    const { x: cx, y: cy, width } = POINT_PANEL.deploy
    const [w, h] = [width * times * WIDTH, 0.12 * times * HEIGHT]
    const inside = Math.abs(x - cx * WIDTH) <= w / 2 && Math.abs(y - cy * HEIGHT) <= h / 2
    return (inside ? [31, 157, 85] : [236, 238, 242]).map((channel) => channel * keeps)
  }

test('the zoom is read from the size of the Deploy button', () => {
  const options = { deployWidth: POINT_PANEL.deploy.width }
  assert.equal(readMark(picture(deployAt(1)), options), null)
  const seen = readMark(picture(deployAt(2)), options)
  assert.equal(seen.look, 'zoom')
  assert.ok(Math.abs(seen.zoom - 2) < 0.03, String(seen.zoom))
  // Dimmed by a Highlight the button can't be measured, and no zoom is read.
  assert.equal(deployZoom(picture(deployAt(1, 0.6)), POINT_PANEL.deploy.width), null)
  const marks = marksFromFrames(frames([10, null], [60, seen], [10, null]), { fps: 30 })
  const zoomed = { ...want('zoom', null, null), look: 'zoom', kind: undefined, minSeconds: 1.5 }
  assert.deepEqual(judgeMarks(marks, [{ ...zoomed, zoom: 2 }]).failures, [])
  assert.match(
    judgeMarks(marks, [{ ...zoomed, zoom: 1.5 }]).failures.join(),
    /1\.99 times the size, not 1\.5/
  )
})

test('only a hosted machine is excused, and only for being slow', () => {
  const hosted = { GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted' }
  assert.deepEqual(machineAllowance({}), {
    hosted: false,
    frameLoss: 0.02,
    shortMarkSeconds: 0.1,
    nameTries: 1
  })
  assert.equal(machineAllowance({ GITHUB_ACTIONS: 'true' }).hosted, false)
  assert.equal(machineAllowance({ ...hosted, RUNNER_ENVIRONMENT: 'self-hosted' }).hosted, false)
  const allowed = machineAllowance(hosted)
  assert.equal(allowed.hosted, true)
  // Run 5 lost 8.7 % of its pictures. A half-empty recording still fails.
  assert.ok(allowed.frameLoss > 0.087 && allowed.frameLoss < 0.25)
  // A 2 s mark gone after half its time still fails.
  assert.ok(allowed.shortMarkSeconds < 0.5)
  // A name is said again, but not for ever.
  assert.equal(allowed.nameTries, 3)
})

test('the pictures a machine may lose pass every gate they show in, and no more', () => {
  const failuresAt = (loss, frameLoss) => {
    const observedFrames = Math.round(900 * (1 - loss))
    const metrics = {
      expectedFrames: 900,
      observedFrames,
      intendedFps: 30,
      durationSeconds: 30,
      frameDerivedDurationSeconds: observedFrames / 30,
      durationStretchRatio: 900 / observedFrames
    }
    const { failures } = evaluateGates(metrics, {
      ...DEFAULT_GATES,
      ...recordingGates({ frameLoss })
    })
    return failures.filter((line) => /^(frame count|timestamp\/duration stretch)/.test(line)).length
  }
  assert.equal(failuresAt(0.02, 0.02), 0)
  assert.equal(failuresAt(0.03, 0.02), 1)
  assert.equal(failuresAt(0.15, 0.02), 2)
  assert.equal(failuresAt(0.15, 0.2), 0)
  assert.equal(failuresAt(0.2, 0.2), 0)
  assert.equal(failuresAt(0.25, 0.2), 2)
  assert.equal(recordingGates({ frameLoss: 0.2 }).cadenceMismatchTolerancePct, 20)
  // Off a hosted Mac the length keeps the analyzer's own limit.
  assert.equal(
    recordingGates(machineAllowance({})).maxDurationStretchRatio,
    DEFAULT_GATES.maxDurationStretchRatio
  )
})

test('the smoke refuses every Mac but a hosted one', () => {
  const hosted = { GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted' }
  assert.match(pointSmokeRefusal({}, 'darwin'), /hosted Macs only/)
  assert.match(
    pointSmokeRefusal({ ...hosted, RUNNER_ENVIRONMENT: 'self-hosted' }, 'darwin'),
    /hosted Macs only/
  )
  assert.equal(pointSmokeRefusal(hosted, 'darwin'), null)
  assert.equal(pointSmokeRefusal({}, 'linux'), null)
  assert.equal(pointSmokeRefusal({}, 'win32'), null)
})
