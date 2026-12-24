import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import {
  BLIND_SPOTS_MARKER,
  PICTURE_CLOCK,
  PICTURE_LEVEL,
  QUIET_CAMERA,
  WAYS,
  drawnAt,
  expectedShare,
  grabFailures,
  judgeBlindSpotsPass,
  judgeGrabPass,
  judgeRefusedPass,
  litSpans,
  picturesWithin,
  placeFailures,
  samePlace,
  startPatiently,
  strangeSources,
  takeFiles,
  uncoveredShare,
  waysOf,
  windowFailures
} from './blind-spots-capture.mjs'
import { readFrames } from './notes-capture.mjs'
import { MARKER_TOLERANCE } from './ring-light-capture.mjs'
import { nativeStimulusSwift } from './screen-motion-stimulus.mjs'

const width = 40
const height = 20
/** A frame that moves with `step`, with `marked` pixels in the marker colour. */
const frame = (step, marked = 0) => {
  const bytes = Buffer.alloc(width * height * 3, 40)
  bytes.fill(200, 1800 + step * 30, 1860 + step * 30)
  for (let pixel = 0; pixel < marked; pixel += 1) bytes.set(BLIND_SPOTS_MARKER, pixel * 3)
  return bytes
}
const read = (marks) =>
  readFrames(Buffer.concat(marks.map((marked, step) => frame(step, marked))), {
    width,
    height,
    tail: 15,
    marker: BLIND_SPOTS_MARKER
  })
const clean = Array.from({ length: 16 }, () => 0)
const share = 80 / (width * height)
const corners = 16 / (width * height)
const good = {
  negative: false,
  screen: read(clean),
  finished: read(clean),
  litFrames: { screen: 12, finished: 14 },
  expected: share,
  around: corners,
  windowNumber: 977,
  leftOut: [412, 977]
}
const leaked = {
  ...good,
  negative: true,
  screen: read(clean.map(() => 80)),
  finished: read(clean.map(() => 16)),
  litFrames: { screen: 0, finished: 0 },
  leftOut: [412]
}

test('clean, moving files pass', () => {
  assert.deepEqual(judgeBlindSpotsPass(good), { pass: true, failures: [] })
})

test('one frame in either file fails, and is named', () => {
  const once = read(clean.map((_, step) => (step === 3 ? 80 : 0)))
  assert.match(
    judgeBlindSpotsPass({ ...good, screen: once }).failures[0],
    /1 of 16 frames of the Screen file .* frame 3/
  )
  assert.match(judgeBlindSpotsPass({ ...good, finished: once }).failures[0], /finished video/)
})

test('clean files prove nothing when the filter never held the window', () => {
  for (const leftOut of [[412], null])
    assert.match(judgeBlindSpotsPass({ ...good, leftOut }).failures[0], /never took the outline/)
  assert.equal(judgeBlindSpotsPass({ ...good, windowNumber: null }).pass, false)
})

test('only pictures drawn while it was lit prove anything', () => {
  const few = (litFrames, more) => judgeBlindSpotsPass({ ...good, litFrames, ...more }).failures
  assert.match(few({ screen: 12, finished: 9 })[0], /9 pictures in the finished video/)
  assert.match(few({ screen: 0, finished: 14 })[0], /0 pictures in the Screen file/)
  // A slow Mac may end the Screen file early, but never leak into it.
  assert.deepEqual(few({ screen: 0, finished: 14 }, { mayEnd: true }), [])
  assert.match(few({ screen: 0, finished: 9 }, { mayEnd: true })[0], /finished video/)
  const once = read(clean.map((_, step) => (step === 3 ? 80 : 0)))
  assert.match(few(good.litFrames, { mayEnd: true, screen: once })[0], /1 of 16/)
  assert.match(judgeBlindSpotsPass({ ...good, screen: read([]) }).failures[0], /no frame/)
})

test('the control must find the leak, in size and under the camera', () => {
  assert.equal(judgeBlindSpotsPass(leaked).pass, true)
  assert.match(judgeBlindSpotsPass({ ...leaked, screen: read(clean) }).failures[0], /STOP/)
  assert.match(
    judgeBlindSpotsPass({ ...leaked, expected: share * 1.3 }).failures[0],
    /the app said/
  )
  // Beside the camera more of it shows, and wholly under it nothing.
  for (const marked of [24, 0])
    assert.match(
      judgeBlindSpotsPass({ ...leaked, finished: read(clean.map(() => marked)) }).failures[0],
      /not where the camera is/
    )
})

test('a window that hides by itself, or is dark, proves nothing', () => {
  const state = {
    lit: true,
    line: 'Showing on your screen now.',
    window: {
      windowNumber: 977,
      sharingType: 'read-only',
      ignoresMouseEvents: true,
      nonactivatingPanel: true,
      isKey: false
    }
  }
  const picture = { x: 16, y: 16, width: 1480, height: 924 }
  const cover = { id: 9, ...picture }
  const outline = { id: 977, x: 999, y: 590, width: 405, height: 229 }
  const windows = [{ id: 1, x: 0, y: 0, width: 9, height: 9 }, outline, cover]
  const failures = (now, list = windows, last) => windowFailures(now, list, picture, last)
  assert.deepEqual(failures(state), [])
  assert.match(failures({ ...state, window: null })[0], /no window/)
  assert.match(failures({ ...state, lit: false })[0], /not lit/)
  assert.match(failures(state, [cover])[0], /not on screen/)
  assert.match(failures(state, [cover, outline])[0], /behind the test picture/)
  assert.match(failures(state, [outline])[0], /test picture .* is not on screen/)
  // In another window by the end.
  const moved = { ...state, window: { ...state.window, windowNumber: 978 } }
  assert.match(failures(state, windows, moved)[0], /another window/)
  for (const [key, value] of [
    ['sharingType', 'none'],
    ['ignoresMouseEvents', false],
    ['nonactivatingPanel', false],
    ['isKey', true]
  ]) {
    const wrong = { ...state, window: { ...state.window, [key]: value } }
    assert.equal(failures(wrong).length, 1, key)
  }
})

test('the expected share adds every covered part up, and counts the bars', () => {
  const spot = (w, h) => ({ covered: { x: 0, y: 0, width: w, height: h } })
  const wide = { width: 1920, height: 1080 }
  const same = { width: 1280, height: 720 }
  const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 1e-9, actual)
  near(expectedShare([spot(192, 108), spot(384, 108)], wide, same), 0.03)
  near(expectedShare(undefined, wide, same), 0)
  // A 16:10 screen has bars left and right, a 21:9 one above and below.
  near(expectedShare([spot(144, 90)], { width: 1440, height: 900 }, wide), 0.009)
  near(expectedShare([spot(256, 108)], { width: 2560, height: 1080 }, wide), 0.0075)
})

test('what a round camera leaves uncovered', () => {
  const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 1e-4, actual)
  const display = { width: 1600, height: 900 }
  const video = { width: 1920, height: 1080 }
  const spot = (covered, kind = 'circle') => ({
    frame: { x: 1000, y: 400, width: 300, height: 300 },
    covered,
    shape: { kind }
  })
  const whole = { x: 1000, y: 400, width: 300, height: 300 }
  const corners = (90000 * (1 - Math.PI / 4)) / (1600 * 900)
  near(uncoveredShare([spot(whole)], display, video), corners)
  near(uncoveredShare([spot({ ...whole, width: 150 })], display, video), corners / 2)
  assert.equal(uncoveredShare([spot(whole, 'rectangle')], display, video), 0)
  assert.equal(uncoveredShare(undefined, display, video), 0)
})

test('a frame says when its picture was drawn, held whole or filling the video', () => {
  const at = 1_790_000_123_456
  const display = { x: 0, y: 0, width: 1024, height: 768 }
  const place = { x: 16, y: 16, width: 992, height: 736 }
  const video = { width: 320, height: 180 }
  const value = Math.floor(at / PICTURE_CLOCK.stepMs) % 2 ** PICTURE_CLOCK.dataBits
  const bits = value.toString(2).padStart(PICTURE_CLOCK.dataBits, '0')
  const cells = `10${bits}${[...bits].filter((bit) => bit === '1').length % 2}`
  const film = (scale) => {
    const bytes = Buffer.alloc(video.width * video.height * 3, 90)
    for (let y = 0; y < video.height; y += 1)
      for (let x = 0; x < video.width; x += 1) {
        const across = (x + 0.5 - video.width / 2) / scale + display.width / 2
        const down = (y + 0.5 - video.height / 2) / scale + display.height / 2
        const [h, v] = [(across - place.x) / place.width, (down - place.y) / place.height]
        const { x0, x1, y0, y1 } = PICTURE_CLOCK
        if (h < x0 || h >= x1 || v < y0 || v >= y1) continue
        const cell = Math.floor(((h - x0) / (x1 - x0)) * cells.length)
        const pixel = (y * video.width + x) * 3
        bytes.fill(cells[cell] === '1' ? 255 : 0, pixel, pixel + 3)
      }
    return bytes
  }
  for (const scale of [180 / 768, 320 / 1024]) {
    const read = drawnAt(film(scale), video, { display, place, nearMs: at + 4000 })
    assert.ok(at - read >= 0 && at - read < PICTURE_CLOCK.stepMs, `${read} at ${scale}`)
  }
  assert.equal(drawnAt(Buffer.alloc(320 * 180 * 3), video, { display, place, nearMs: at }), null)
})

test('it counts as lit only between two answers that say so', () => {
  const answer = (at, lit) => ({ asked: at, answered: at + 10, lit })
  const answers = [answer(0, false), answer(100, true), answer(200, true), answer(300, true)]
    .concat([answer(400, false), answer(500, true), answer(600, false)])
    .concat([answer(700, true), answer(800, true)])
  const spans = litSpans(answers)
  assert.deepEqual(spans, [
    { from: 110, to: 300 },
    { from: 710, to: 800 }
  ])
  assert.equal(picturesWithin([null, 105, 110, 110, 250, 350, 520, 790], spans), 3)
  assert.equal(picturesWithin([120], []), 0)
})

test("the picture lies under the outline's real level", () => {
  const rust = readFileSync(
    new URL('../../apps/videorc/src/ring_light/macos.rs', import.meta.url),
    'utf8'
  )
  const outline = Number(/pub const LEVEL: isize = (\d+);/.exec(rust)[1])
  assert.ok(PICTURE_LEVEL < outline && PICTURE_LEVEL > 24, `${PICTURE_LEVEL} under ${outline}`)
  const swift = nativeStimulusSwift(false, { level: PICTURE_LEVEL, withoutMagenta: true })
  assert.match(
    swift,
    new RegExp(`window\\.level = NSWindow\\.Level\\(rawValue: ${PICTURE_LEVEL}\\)`)
  )
  assert.match(
    nativeStimulusSwift(false, { clock: PICTURE_CLOCK }),
    /drawColorPatches\(rect\)\n    drawClock\(rect\)\n  }\n/
  )
  // Everyone else's picture is as it was.
  assert.doesNotMatch(nativeStimulusSwift(), /drawClock/)
  assert.match(nativeStimulusSwift(), /window\.level = \.screenSaver\n/)
  assert.match(nativeStimulusSwift(), /green: 0\.17, blue: 0\.84/)
  // The window whose cost is measured has to be still for macOS too.
  assert.match(nativeStimulusSwift(true), /window\.hasShadow = false\n/)
  assert.doesNotMatch(nativeStimulusSwift(), /hasShadow/)
})

/** An sRGB colour as a Display P3 screen's own values. */
const onP3 = (rgb) => {
  const linear = rgb.map((c) => {
    const v = c / 255
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
  })
  const matrix = [
    [0.8225, 0.1774, 0],
    [0.0332, 0.9669, 0],
    [0.0171, 0.0724, 0.9108]
  ]
  return matrix.map((row) => {
    const v = row.reduce((sum, weight, index) => sum + weight * linear[index], 0)
    return 255 * (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055)
  })
}
const apart = (a, b) => Math.max(...a.map((channel, index) => Math.abs(channel - b[index])))
/** Every colour of the picture over every other one, and the camera's. */
const palette = (swift) => {
  const solid = [
    ...swift.matchAll(/calibratedRed: ([\d.]+), green: ([\d.]+), blue: ([\d.]+), alpha: ([\d.]+)/g)
  ]
    .map((match) => match.slice(1).map(Number))
    .map(([r, g, b, alpha]) => ({ rgb: [r, g, b].map((c) => c * 255), alpha }))
  const base = [[5, 5, 5], [0, 0, 0], [255, 255, 255], ...solid.map((colour) => colour.rgb)]
  const over = solid.flatMap(({ rgb, alpha }) =>
    base.map((under) => rgb.map((c, index) => c * alpha + under[index] * (1 - alpha)))
  )
  const { room, person } = QUIET_CAMERA
  return [...base, ...over, room.magenta, room.cyan, person.skin, person.hair, person.shirt]
}
/** The closest any two colours, blurred into each other, come to the marker. */
const closest = (colours, convert) => {
  const marker = BLIND_SPOTS_MARKER
  let best = 255
  for (const a of colours)
    for (const b of colours)
      for (let t = 0; t <= 1; t += 0.05) {
        const mixed = a.map((c, index) => c * t + b[index] * (1 - t))
        best = Math.min(best, apart(convert(mixed), marker))
      }
  return best
}

test('nothing in the picture or the test camera comes near the marker', () => {
  const quiet = palette(nativeStimulusSwift(false, { withoutMagenta: true }))
  assert.ok(quiet.length > 60, `${quiet.length} colours`)
  for (const convert of [(rgb) => rgb, onP3]) {
    const distance = closest(quiet, convert)
    assert.ok(distance > MARKER_TOLERANCE + 20, `as close as ${distance}`)
    // The marker itself is still found, whichever way the recording has it.
    assert.ok(apart(convert(BLIND_SPOTS_MARKER), BLIND_SPOTS_MARKER) < MARKER_TOLERANCE - 8)
  }
  // The usual picture is why: its magenta is as good as the marker.
  assert.ok(closest(palette(nativeStimulusSwift()), (rgb) => rgb) <= MARKER_TOLERANCE)
})

test('a dry run judges the window without its light', () => {
  const picture = { x: 16, y: 16, width: 1480, height: 924 }
  const cover = { id: 9, ...picture }
  const waiting = { id: 977, x: 0, y: 918, width: 64, height: 64 }
  const window = {
    windowNumber: 977,
    sharingType: 'read-only',
    ignoresMouseEvents: true,
    nonactivatingPanel: true,
    isKey: false
  }
  assert.deepEqual(placeFailures(window, [waiting, cover], picture), [])
  assert.match(placeFailures(window, [cover, waiting], picture)[0], /behind the test picture/)
  assert.match(placeFailures(null, [cover], picture)[0], /no window/)
})

test('the control always runs first', () => {
  assert.equal(WAYS[0], 'control')
  assert.deepEqual(waysOf(undefined), WAYS)
  assert.deepEqual(waysOf('look3, on'), ['control', 'on', 'look3'])
  assert.throws(() => waysOf('before'), /no such pass: before/)
})

test("FFmpeg's own grab passes only with a dark outline that was asked for", () => {
  const last = { on: true, lit: false, cleared: 4, status: { spots: [], hold: 4 } }
  const finished = read(clean)
  const size = { width: 3840, height: 2160 }
  const failures = (change, frames = finished) =>
    judgeGrabPass({ finished: frames, pictures: 12, size, last: { ...last, ...change } }).failures
  assert.deepEqual(failures({}), [])
  assert.match(failures({ status: { spots: [] } })[0], /did not go through the grab/)
  assert.match(failures({ cleared: 3 })[0], /never answered hold 4/)
  assert.match(failures({ on: false })[0], /was not on/)
  assert.match(failures({ lit: true })[0], /is lit/)
  const once = read(clean.map((_, step) => (step === 0 ? 80 : 0)))
  assert.match(failures({}, once)[0], /1 of 16 frames/)
  assert.match(failures({}, read([]))[0], /no frame/)
  assert.deepEqual(judgeGrabPass({ finished, pictures: 12, last, size, setup: ['no'] }).failures, [
    'no'
  ])
  assert.match(
    judgeGrabPass({ finished, pictures: 3, last, size }).failures[0],
    /3 pictures of the/
  )
  const hd = { width: 1920, height: 1080 }
  assert.match(judgeGrabPass({ finished, pictures: 12, last, size: hd }).failures[0], /1920x1080/)
})

test('the grab counts only when FFmpeg records the one screen', () => {
  const devices = '[AVFoundation] [0] Camera\n[AVFoundation] [1] Capture screen 0\n'
  const command = (index) =>
    `/opt/ffmpeg -y -f avfoundation -pixel_format nv12 -framerate 60 -i ${index}:none -c:v h264 a.mkv`
  assert.deepEqual(grabFailures(['node a.mjs', command(1)], devices), [])
  assert.match(grabFailures([command(0)], devices)[0], /open: 0/)
  assert.match(grabFailures(['ffmpeg -f lavfi -i testsrc2'], devices)[0], /open: none/)
  const slow = command(1).replace('-framerate 60', '-framerate 30')
  assert.match(grabFailures([slow], devices)[0], /open: 1 not at 60 fps/)
  assert.match(grabFailures([command(1)], `${devices}[x] [2] Capture screen 1`)[0], /2 screens/)
})

test('a scene that shows anything but the agreed source is found', () => {
  const state = {
    library: [{ id: 'screen-camera', shows: { screenId: '' } }],
    working: { sources: { screenId: 'screen:screencapturekit:2' } },
    scenes: [{ visual: { sources: { windowId: 'window:screencapturekit:9' } } }]
  }
  assert.deepEqual(strangeSources(state, 'window:screencapturekit:9'), [
    'screen:screencapturekit:2'
  ])
  assert.equal(strangeSources(state, null).length, 2)
  assert.deepEqual(strangeSources({ working: { sources: {} } }, null), [])
})

test('a refused start says what to do, and the outline comes back', () => {
  const answer =
    'Record was refused: Blind spots is still on your screen, and viewers would see it at this quality. Turn off Blind spots, then record or go live again.'
  const after = { on: true, lit: true }
  assert.deepEqual(judgeRefusedPass({ answer, after }).failures, [])
  assert.match(judgeRefusedPass({ answer: null, after }).failures[0], /started without/)
  assert.match(judgeRefusedPass({ answer: 'No.', after }).failures[0], /not with what to do/)
  assert.match(judgeRefusedPass({ answer, after: { on: true } }).failures[0], /did not come back/)
})

test('only the clip and its own files are deleted', () => {
  const files = takeFiles('/Movies/Take 1.mkv')
  for (const own of ['Take 1.mkv', 'Take 1.mp4', 'Take 1-screen.mkv', 'Take 1-camera.mp4'])
    assert.ok(files.includes(`/Movies/${own}`), own)
  for (const other of ['Take 10.mkv', 'Take 1 (2).mkv', 'Take 1-screen-notes.mkv', 'Take 1.txt'])
    assert.ok(!files.includes(`/Movies/${other}`), other)
  assert.deepEqual(takeFiles(null), [])
})

test('the marker is the one the app paints', () => {
  const rust = readFileSync(
    new URL('../../crates/videorc-app-core/src/desktop/capture_protection.rs', import.meta.url),
    'utf8'
  )
  const hex = BLIND_SPOTS_MARKER.map((channel) => channel.toString(16).padStart(2, '0')).join('')
  assert.ok(rust.includes(`WindowRole::BlindSpots => "#${hex}"`), hex)
})

test('only a start without a picture in time is tried again', async () => {
  const late = 'Cannot start: the screen preview source(s) produced no frames, so …'
  const starts = async (answers, tries) => {
    let asked = 0
    const start = async () => {
      const answer = answers[asked++]
      if (answer) throw new Error(answer)
      return 'started'
    }
    const end = await startPatiently(start, { tries, pause: async () => {} }).catch(
      (error) => error.message
    )
    return [end, asked]
  }
  assert.deepEqual(await starts([late, late, null], 5), ['started', 3])
  assert.deepEqual(await starts([late, late, null], 2), [late, 2])
  assert.deepEqual(await starts([late, null], 1), [late, 1])
  assert.deepEqual(await starts(['Turn off Blind spots', null], 5), ['Turn off Blind spots', 1])
})

test('the same corner is the same place, whatever canvas it was rounded on', () => {
  const idle = { x: 776.5, y: 518, width: 247.5, height: 217 }
  assert.ok(samePlace(idle, idle))
  assert.ok(samePlace({ x: 778, y: 517, width: 246, height: 219 }, idle))
  assert.ok(!samePlace({ ...idle, x: 0 }, idle))
  assert.ok(!samePlace({ ...idle, width: 200 }, idle))
  assert.ok(!samePlace(undefined, idle))
  assert.ok(!samePlace(idle, undefined))
})
