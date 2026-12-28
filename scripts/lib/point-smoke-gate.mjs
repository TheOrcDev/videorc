// Plan 274 S9: reads Point's marks back from finished video, and finds the
// spoken word in the sound the fake transcription service received.
//
// The ring and the Highlight's dim are measured in the picture alone: nothing
// here asks the app what it drew. A file is judged as an ordered list of
// marks (`marksFromFrames`), each with where it was and how long it stayed,
// never by lining the file up with a wall clock (a recording's timeline is
// not wall-true under load).
//
// The measures mirror `overlay_raster/point_ring.rs` and
// `overlay_raster/point_highlight.rs`; a change there must change them here.

import { DEFAULT_GATES } from './recording-analyzer.mjs'

/** `RING_ACCENT` in point_ring.rs. */
export const RING_ACCENT = Object.freeze([0xff, 0xc8, 0x3d])
/** `DIM_ALPHA` in point_highlight.rs: 40 % black, so 60 % of the light stays. */
export const DIM_KEEPS = 1 - 102 / 255

export const POINT_GATE = Object.freeze({
  /** How far a mark may be from its spot, as a share of the canvas (plan 274 S1). */
  maxOffset: 0.03,
  /** Share of a box's outline that must be in the accent colour. */
  minRingCoverage: 0.7,
  /**
   * The same for the circle, which reads as whole in every file so far. The
   * test pattern's yellow clock digits reach 0.71 in the vertical picture.
   */
  minCircleCoverage: 0.85,
  /** Fewer accent pixels than this share of a whole ring is no ring. */
  minRingPixels: 0.35,
  /** The dim outside a Highlight, as light kept, and how far off it may be. */
  dimTolerance: 0.1,
  /** Share of the box's edge that must show it: a bar may lie along one side. */
  minDimSteps: 0.65,
  /** How far the measured zoom may be from the one asked for. */
  zoomTolerance: 0.15,
  /** A gap this short inside one mark is a decode or scan miss, not its end. */
  maxGapSeconds: 0.1,
  /** Shorter than this is still a mark: nothing is ignored for being brief. */
  easeSeconds: 0.45
})

/**
 * What the machine is allowed, besides the marks themselves. A GitHub-hosted
 * Mac is a small virtual one: with a recording, two streams and Clips at once
 * it leaves out about one picture in eleven (24 December 2026: 819 of 897, up
 * to 0.2 s in one go), and may need more than Point's 300 ms to read a screen.
 * A mark too many, too few or in the wrong place fails there as anywhere.
 */
export function machineAllowance(env = process.env) {
  const hosted = env.GITHUB_ACTIONS === 'true' && env.RUNNER_ENVIRONMENT === 'github-hosted'
  return Object.freeze(
    hosted
      ? { hosted, frameLoss: 0.2, shortMarkSeconds: 0.3, nameTries: 3 }
      : { hosted, frameLoss: 0.02, shortMarkSeconds: 0.1, nameTries: 1 }
  )
}

/**
 * The analyzer's gates for a file that may miss `frameLoss` of its pictures.
 * One loss shows in three of them: the count, the rate and the length, which
 * is then 1 / (1 - loss) of what the pictures alone would fill.
 */
export function recordingGates({ frameLoss }) {
  return {
    requireMotion: false,
    frameCountTolerance: frameLoss,
    cadenceMismatchTolerancePct: frameLoss * 100,
    maxDurationStretchRatio: Math.max(
      DEFAULT_GATES.maxDurationStretchRatio,
      // The counted pictures are whole ones.
      1 / (1 - frameLoss) + 0.01
    )
  }
}

/** Why the smoke doesn't run here, or null: a Mac only when it is a hosted one. */
export function pointSmokeRefusal(env = process.env, platform = process.platform) {
  return platform === 'darwin' && !machineAllowance(env).hosted
    ? "smoke:point runs on GitHub-hosted Macs only, never on a person's Mac."
    : null
}

/**
 * The panel `fixtures/fixture-window.swift --panel point` draws, as middles
 * and sizes in shares of the window. The error's size is its text with the
 * space Point leaves around a named thing.
 */
export const POINT_PANEL = Object.freeze({
  save: Object.freeze({ x: 0.26, y: 0.34 }),
  deploy: Object.freeze({ x: 0.7, y: 0.34, width: 0.16 }),
  error: Object.freeze({ x: 0.5, y: 0.7, size: Object.freeze({ w: 0.38, h: 0.066 }) })
})

const scaleFor = (width, height) => Math.min(4, Math.max(0.25, Math.min(width, height) / 1080))

/** The circle ring on a `width` x `height` picture. */
export function ringSize(width, height) {
  const scale = scaleFor(width, height)
  return { radius: 52 * scale, stroke: Math.max(2, 4 * scale) }
}

/** The Highlight's clear box around the pointer. */
export function highlightSize(width, height) {
  const scale = scaleFor(width, height)
  return { width: 360 * scale, height: 200 * scale, feather: Math.max(2, 18 * scale) }
}

/**
 * The ring's yellow after H.264 and 4:2:0; not the test pattern's paler block,
 * nor the timecode cells along its top, whatever a Highlight dims them to.
 */
export function isAccent(r, g, b) {
  return r >= 185 && g >= 135 && g <= 218 && b <= 150 && r - b >= 80 && r - g >= 28 && g - b >= 45
}

const median = (values) => {
  if (values.length === 0) return null
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[sorted.length >> 1]
}

function accentPixels({ width, height, rgb }) {
  const xs = []
  const ys = []
  for (let y = 0, at = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1, at += 3) {
      if (isAccent(rgb[at], rgb[at + 1], rgb[at + 2])) {
        xs.push(x)
        ys.push(y)
      }
    }
  }
  return { xs, ys }
}

function accentNear(frame, x, y, reach) {
  const { width, height, rgb } = frame
  const x0 = Math.max(0, Math.round(x - reach))
  const x1 = Math.min(width - 1, Math.round(x + reach))
  const y0 = Math.max(0, Math.round(y - reach))
  const y1 = Math.min(height - 1, Math.round(y + reach))
  for (let py = y0; py <= y1; py += 1) {
    for (let px = x0; px <= x1; px += 1) {
      const at = (py * width + px) * 3
      if (isAccent(rgb[at], rgb[at + 1], rgb[at + 2])) return true
    }
  }
  return false
}

/**
 * The accent pixels that lie on a line, as the ring's do: across it, both
 * sides are another colour. The test pattern's timecode cells and its block
 * are yellow areas, and an encoder may shift them into the ring's yellow.
 */
function linePixels({ width, height, rgb }, { xs, ys }, stroke) {
  const reach = Math.ceil(stroke * 1.5)
  const accent = (x, y) => {
    if (x < 0 || y < 0 || x >= width || y >= height) return false
    const at = (y * width + x) * 3
    return isAccent(rgb[at], rgb[at + 1], rgb[at + 2])
  }
  const across = [
    [reach, 0],
    [0, reach],
    [reach, reach],
    [reach, -reach]
  ]
  const line = { xs: [], ys: [] }
  for (let index = 0; index < xs.length; index += 1) {
    const [x, y] = [xs[index], ys[index]]
    if (!across.some(([dx, dy]) => !accent(x + dx, y + dy) && !accent(x - dx, y - dy))) continue
    line.xs.push(x)
    line.ys.push(y)
  }
  return line
}

/** Pixels that vote for a middle; more add time, not certainty. */
const MAX_VOTERS = 2000
const VOTE_CELL = 6

/**
 * Where a circle of `radius` most likely has its middle: every pixel votes
 * for all the places it could be drawn from. Yellow anywhere else in the
 * picture votes for its own surroundings and moves nothing.
 */
function likelyMiddle({ width, height }, { xs, ys }, radius) {
  const columns = Math.ceil(width / VOTE_CELL) + 1
  const rows = Math.ceil(height / VOTE_CELL) + 1
  const votes = new Uint32Array(columns * rows)
  const every = Math.max(1, Math.ceil(xs.length / MAX_VOTERS))
  let top = 0
  for (let index = 0; index < xs.length; index += every) {
    for (let step = 0; step < RING_SAMPLES; step += 1) {
      const angle = (step / RING_SAMPLES) * 2 * Math.PI
      const column = Math.round((xs[index] + radius * Math.cos(angle)) / VOTE_CELL)
      const row = Math.round((ys[index] + radius * Math.sin(angle)) / VOTE_CELL)
      if (column < 0 || row < 0 || column >= columns || row >= rows) continue
      const cell = row * columns + column
      votes[cell] += 1
      if (votes[cell] > votes[top]) top = cell
    }
  }
  return { x: (top % columns) * VOTE_CELL, y: Math.floor(top / columns) * VOTE_CELL }
}

const RING_SAMPLES = 72

/** Share of a circle around (cx, cy) that is drawn in the accent colour. */
export function ringCoverage(frame, cx, cy, radius) {
  let hits = 0
  for (let step = 0; step < RING_SAMPLES; step += 1) {
    const angle = (step / RING_SAMPLES) * 2 * Math.PI
    if (accentNear(frame, cx + radius * Math.cos(angle), cy + radius * Math.sin(angle), 1))
      hits += 1
  }
  return hits / RING_SAMPLES
}

/** Share of a box's outline that is drawn in the accent colour. */
export function boxCoverage(frame, { x0, y0, x1, y1 }) {
  let hits = 0
  let samples = 0
  // The corners are round: sample the straight middle 80 % of each side.
  for (let step = 0; step <= 16; step += 1) {
    const share = 0.1 + (0.8 * step) / 16
    const x = x0 + (x1 - x0) * share
    const y = y0 + (y1 - y0) * share
    for (const [px, py] of [
      [x, y0],
      [x, y1],
      [x0, y],
      [x1, y]
    ]) {
      samples += 1
      if (accentNear(frame, px, py, 2)) hits += 1
    }
  }
  return hits / samples
}

/**
 * The Point ring anywhere in a picture, or null. `kind` is `circle` (at the
 * pointer) or `box` (around a named thing); `x` and `y` are its middle as
 * shares of the canvas, `box` its size likewise. `boxes: false` where nothing
 * can be named: the test pattern has yellow of its own that reads as one.
 * @param {{width:number,height:number,rgb:Uint8Array}} frame
 */
export function findRing(frame, gate = POINT_GATE, { boxes = true } = {}) {
  const { width, height } = frame
  const { radius, stroke } = ringSize(width, height)
  const accent = accentPixels(frame)
  const { xs, ys } = accent
  const enough = 2 * Math.PI * radius * stroke * gate.minRingPixels
  if (xs.length < enough) return null
  const line = linePixels(frame, accent, stroke)
  if (line.xs.length >= enough) {
    let best = { coverage: 0, ...likelyMiddle(frame, line, radius) }
    for (const [span, step] of [
      [VOTE_CELL * 2, 2],
      [2, 1]
    ]) {
      const { x: cx, y: cy } = best
      for (let dy = -span; dy <= span; dy += step) {
        for (let dx = -span; dx <= span; dx += step) {
          const coverage = ringCoverage(frame, cx + dx, cy + dy, radius)
          if (coverage > best.coverage) best = { coverage, x: cx + dx, y: cy + dy }
        }
      }
    }
    // A filled spot is no ring: inside the stroke the picture shows.
    const hollow = ringCoverage(frame, best.x, best.y, radius * 0.7) < 0.3
    if (hollow && best.coverage >= gate.minCircleCoverage) {
      return {
        kind: 'circle',
        x: best.x / width,
        y: best.y / height,
        coverage: best.coverage
      }
    }
  }
  if (!boxes) return null
  const at = (values, share) => {
    const sorted = [...values].sort((a, b) => a - b)
    return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * share))]
  }
  // The outline's own extent, a stray pixel or two aside, to the middle of
  // the stroke.
  const box = {
    x0: at(xs, 0.004) + stroke / 2,
    y0: at(ys, 0.004) + stroke / 2,
    x1: at(xs, 0.996) - stroke / 2,
    y1: at(ys, 0.996) - stroke / 2
  }
  const coverage = boxCoverage(frame, box)
  if (coverage < gate.minRingCoverage) return null
  return {
    kind: 'box',
    x: (box.x0 + box.x1) / 2 / width,
    y: (box.y0 + box.y1) / 2 / height,
    box: { w: (box.x1 - box.x0) / width, h: (box.y1 - box.y0) / height },
    coverage
  }
}

const lightAt = ({ width, height, rgb }, x, y) => {
  const [px, py] = [Math.round(x), Math.round(y)]
  if (px < 0 || py < 0 || px >= width || py >= height) return null
  const at = (py * width + px) * 3
  return 0.2126 * rgb[at] + 0.7152 * rgb[at + 1] + 0.0722 * rgb[at + 2]
}

/** Points along each side of a Highlight box, away from its round corners. */
const EDGE_SAMPLES = 32

/**
 * How much of its light the picture keeps just outside a Highlight box whose
 * middle should be at (`x`, `y`), against just inside: pairs of pixels across
 * the box's edge, so what the picture itself shows is the same on both, also
 * while the test pattern's bars and blocks cross the box. About 1 with no
 * Highlight there and 0.6 with one. `size` (shares of the canvas) is a named
 * thing's box; the pointer's by default. Answers the kept light per side
 * (its middle pair) and `steps`, the share of all pairs that read as the dim.
 */
export function dimAround(frame, { x, y, size }, gate = POINT_GATE) {
  const { width, height } = frame
  const pointer = highlightSize(width, height)
  const [halfWidth, halfHeight] = size
    ? [(size.w * width) / 2, (size.h * height) / 2]
    : [pointer.width / 2, pointer.height / 2]
  // Named boxes are only known to within the text's own size.
  const reach = pointer.feather * (size ? 1.4 : 0.8) + 1
  const inner = Math.min(reach, halfWidth * 0.5, halfHeight * 0.5)
  const [cx, cy] = [x * width, y * height]
  const across = {
    left: (along) => [cx - halfWidth, cy + along * halfHeight, -1, 0],
    right: (along) => [cx + halfWidth, cy + along * halfHeight, 1, 0],
    top: (along) => [cx + along * halfWidth, cy - halfHeight, 0, -1],
    bottom: (along) => [cx + along * halfWidth, cy + halfHeight, 0, 1]
  }
  // A named thing's own letters start right behind its edge, so there the
  // brightest pixel on the way in is what the picture shows around them.
  const insideLight = (ex, ey, dx, dy) => {
    if (!size) return lightAt(frame, ex - dx * inner, ey - dy * inner)
    let light = null
    for (let depth = 0; depth <= inner; depth += 1)
      light = Math.max(light ?? 0, lightAt(frame, ex - dx * depth, ey - dy * depth) ?? 0)
    return light
  }
  const sides = {}
  let pairs = 0
  let dimmed = 0
  for (const [side, edge] of Object.entries(across)) {
    const kept = []
    for (let step = 0; step < EDGE_SAMPLES; step += 1) {
      const [ex, ey, dx, dy] = edge(-0.7 + (1.4 * step) / (EDGE_SAMPLES - 1))
      const inside = insideLight(ex, ey, dx, dy)
      const outside = lightAt(frame, ex + dx * reach, ey + dy * reach)
      // Past the canvas edge there is nothing to dim.
      if (!inside || outside === null) continue
      kept.push(outside / inside)
    }
    if (kept.length < EDGE_SAMPLES / 2) continue
    sides[side] = median(kept)
    pairs += kept.length
    dimmed += kept.filter((light) => Math.abs(light - DIM_KEEPS) <= gate.dimTolerance).length
  }
  return pairs === 0 ? null : { sides, steps: dimmed / pairs }
}

/** Whether what `dimAround` measured is a full Highlight around the box. */
export function isHighlight(measured, gate = POINT_GATE) {
  if (!measured || Object.keys(measured.sides).length < 2) return false
  return measured.steps >= gate.minDimSteps
}

/** The Deploy button's green, the panel's only one; dimmed, it is not. */
export function isDeployGreen(r, g, b) {
  return g >= 110 && g - r >= 60 && g - b >= 30
}

/**
 * How many times bigger the Deploy button is than `width` (a share of the
 * canvas), or null when it can't be seen.
 */
export function deployZoom({ width, height, rgb }, share) {
  const xs = []
  for (let y = 0, at = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1, at += 3) {
      if (isDeployGreen(rgb[at], rgb[at + 1], rgb[at + 2])) xs.push(x)
    }
  }
  if (xs.length < width * height * 0.0005) return null
  xs.sort((a, b) => a - b)
  const at = (place) => xs[Math.min(xs.length - 1, Math.floor(xs.length * place))]
  return (at(0.996) - at(0.004) + 1) / width / share
}

/**
 * What one picture shows: `ring`, a `highlight` at one of the spots a
 * Highlight is expected at, a `zoom` (with `deployWidth`, the button's share
 * of the canvas unzoomed), or nothing.
 */
export function readMark(
  frame,
  { highlights = [], deployWidth, boxes = true, gate = POINT_GATE } = {}
) {
  const ring = findRing(frame, gate, { boxes })
  if (ring) return { look: 'circle', ...ring }
  for (const spot of highlights) {
    if (isHighlight(dimAround(frame, spot, gate), gate))
      return { look: 'highlight', x: spot.x, y: spot.y }
  }
  const zoom = deployWidth ? deployZoom(frame, deployWidth) : null
  if (zoom !== null && zoom >= 1.25) return { look: 'zoom', x: 0.5, y: 0.5, zoom }
  return null
}

const sameSpot = (a, b) =>
  a.look === b.look &&
  (a.kind ?? null) === (b.kind ?? null) &&
  Math.abs(a.x - b.x) <= 0.02 &&
  Math.abs(a.y - b.y) <= 0.02

/**
 * The marks of a file in the order they show, from one reading per frame
 * (`readMark`, null for none). Every frame counts: a mark seen in a single
 * frame is a mark.
 */
export function marksFromFrames(readings, { fps, gate = POINT_GATE }) {
  const maxGap = Math.max(1, Math.round(gate.maxGapSeconds * fps))
  const marks = []
  readings.forEach((reading, index) => {
    if (!reading) return
    const last = marks.at(-1)
    if (last && index - last.lastFrame <= maxGap + 1 && sameSpot(last.readings.at(-1), reading)) {
      last.lastFrame = index
      last.readings.push(reading)
      return
    }
    marks.push({ firstFrame: index, lastFrame: index, readings: [reading] })
  })
  return marks.map(({ firstFrame, lastFrame, readings: seen }) => ({
    look: seen[0].look,
    ...(seen[0].kind ? { kind: seen[0].kind } : {}),
    x: median(seen.map((one) => one.x)),
    y: median(seen.map((one) => one.y)),
    ...(seen[0].box
      ? { box: { w: median(seen.map((o) => o.box.w)), h: median(seen.map((o) => o.box.h)) } }
      : {}),
    ...(seen[0].zoom ? { zoom: median(seen.map((one) => one.zoom)) } : {}),
    frames: seen.length,
    startsAt: firstFrame / fps,
    seconds: (lastFrame - firstFrame + 1) / fps,
    /** The file starts or ends inside this mark. */
    cut: firstFrame === 0 || lastFrame === readings.length - 1
  }))
}

const describe = (mark) =>
  `${mark.look}${mark.kind === 'box' ? ' box' : ''} at (${mark.x.toFixed(3)}, ${mark.y.toFixed(3)}) for ${mark.seconds.toFixed(2)} s`

/**
 * The marks in a file against the ones asked for, in order. Each expected
 * mark has `name`, `look`, `x`, `y` (null: not checked), `minSeconds` and
 * `maxSeconds`, and a zoom its `zoom`. A Clips save keeps the end of a session, so `tail: true`
 * takes the last marks of the list and lets the first of them be cut short.
 * Anything on the picture nobody asked for fails.
 */
export function judgeMarks(
  marks,
  expected,
  { tail = false, minMarks = 1, gate = POINT_GATE } = {}
) {
  const failures = []
  let wanted = expected
  if (tail && marks.length <= expected.length)
    wanted = expected.slice(expected.length - marks.length)
  if (marks.length !== wanted.length || marks.length < Math.min(minMarks, expected.length)) {
    failures.push(
      `${marks.length} marks where ${tail ? `the last ${minMarks} to ${expected.length}` : expected.length} were expected: ${marks.map(describe).join('; ') || 'none'}`
    )
  }
  const rows = wanted.map((want, index) => {
    const mark = marks[index]
    if (!mark) {
      failures.push(`${want.name}: no mark`)
      return { name: want.name, ok: false }
    }
    const before = failures.length
    if (mark.look !== want.look) failures.push(`${want.name}: a ${mark.look}, not a ${want.look}`)
    if (want.kind && mark.kind !== want.kind)
      failures.push(`${want.name}: a ${mark.kind}, not a ${want.kind}`)
    for (const axis of ['x', 'y']) {
      if (want[axis] === null || want[axis] === undefined) continue
      const off = Math.abs(mark[axis] - want[axis])
      if (off > (want.maxOffset ?? gate.maxOffset))
        failures.push(
          `${want.name}: ${axis} is ${mark[axis].toFixed(3)}, ${(off * 100).toFixed(1)} % of the canvas from ${want[axis].toFixed(3)}`
        )
    }
    if (want.zoom && Math.abs((mark.zoom ?? 1) - want.zoom) > gate.zoomTolerance)
      failures.push(`${want.name}: ${(mark.zoom ?? 1).toFixed(2)} times the size, not ${want.zoom}`)
    const mayBeShort = mark.cut || (tail && index === 0)
    if (!mayBeShort && mark.seconds < want.minSeconds)
      failures.push(
        `${want.name}: shown for ${mark.seconds.toFixed(2)} s, under ${want.minSeconds} s`
      )
    if (mark.seconds > want.maxSeconds)
      failures.push(
        `${want.name}: shown for ${mark.seconds.toFixed(2)} s, over ${want.maxSeconds} s`
      )
    return { name: want.name, ok: failures.length === before, ...mark }
  })
  return { ok: failures.length === 0, failures, rows, marks }
}

/**
 * Finds the first speech in a stream of 16-bit mono PCM, as the fake
 * transcription service receives it: the stream time of the first 20 ms
 * louder than `threshold` (RMS, 0 to 1). `arm()` starts looking again.
 */
export function createSpeechOnset({ rate, threshold = 0.02 }) {
  const window = Math.round(rate * 0.02)
  let received = 0
  let energy = 0
  let filled = 0
  let armed = false
  let startedAt = null
  let peak = 0
  return {
    get secondsReceived() {
      return received / rate
    },
    get startedAt() {
      return startedAt
    },
    /** The loudest 20 ms since `arm()`: what a failure prints. */
    get peak() {
      return peak
    },
    arm() {
      armed = true
      startedAt = null
      energy = 0
      filled = 0
      peak = 0
    },
    push(bytes) {
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
      for (let at = 0; at + 1 < bytes.byteLength; at += 2) {
        const sample = view.getInt16(at, true) / 32768
        received += 1
        energy += sample * sample
        filled += 1
        if (filled < window) continue
        const level = Math.sqrt(energy / filled)
        energy = 0
        filled = 0
        if (!armed) continue
        peak = Math.max(peak, level)
        if (startedAt === null && level >= threshold) startedAt = (received - window) / rate
      }
    }
  }
}
