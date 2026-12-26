// Pure gates for smoke:smart-scenes (plan 210 S11): what the recording, the
// stream sink, the Screen file and a Clips save must show, and the budgets
// each step is held to. Everything here is data in, verdict out, so
// `smart-scenes-gate.test.mjs` can hold it to its word without a Mac.
//
// Frame input is the same rgb24 downscale the window-switch probe decodes
// (`scene-window-switch-frames.mjs`), with one feature added per frame: how
// sharp it is. Hide screen (D8) publishes a frosted still: the picture is
// scaled down to 48 rows, blurred and scaled back up, so every edge becomes a
// ramp several pixels wide. The fixtures draw hard edges (a white block and a
// white counter on a flat colour), so the share of neighbouring pixel pairs
// that jump by more than `SHARP_EDGE_THRESHOLD` collapses while hidden and
// comes back after Show. A frosted still is also still: its motion strip
// repeats frame after frame.

import { featuresFromRawFrames } from './scene-window-switch-frames.mjs'

/** D5, D10, D8 and D11 budgets the smoke holds each step to. */
export const SMART_SCENES_BUDGET = Object.freeze({
  /** Historical D5 target; switch timing is report-only after the plan 231 A/B. */
  switchP95Ms: 150,
  /** D10: an app must stay in front this long before the stream follows it. */
  followSettleMs: 400,
  /**
   * What the smoke cannot see exactly: `lsappinfo` is polled every 20 ms and
   * the follower's own timer fires one tick after the settle. Added once to
   * the follow budget, and said so in the summary.
   */
  followObservationSlackMs: 100,
  /**
   * D11: a password manager in front hides within this, with no settle: the
   * follower hides on the front change itself, so the manager's window never
   * goes on air for the settle. What remains is the observer's poll, the
   * renderer's dispatch and the backend's hide.
   */
  passwordManagerHideMs: 600,
  /**
   * D11: the screen shows again once another app has held the front for the
   * settle (so a ⌘-Tab pass back to the manager never shows between), plus
   * the same dispatch and show.
   */
  passwordManagerShowMs: 400 + 600,
  /**
   * How long after a hide (or show) press each output may still carry the
   * previous picture: one capture frame, the compositor tick, the encoder
   * and (for the stream) the RTMP leg. Frames inside this edge are not judged.
   */
  hideEdgeMs: 700,
  /**
   * The clock anchor is the first white frame at or after the flash, so every
   * wall time read off a file is quantized to one frame (33 ms at 30 fps) and
   * drifts a few ms over a run. A live frame this close before the Show press
   * is the first frame after it, not a leak; the hidden span ends this early.
   */
  showSlackMs: 70,
  /** The first frosted frame must land within this after the press. */
  hideLatencyMaxMs: 1000,
  /** Likewise the first live frame after Show. */
  showLatencyMaxMs: 1000
})

/** Channel-sum jump between neighbouring pixels that counts as a hard edge. */
export const SHARP_EDGE_THRESHOLD = 200
/**
 * A live fixture frame has at least this share of hard-edge pairs. Measured
 * on this Mac (2026-10-29, 320x180 analysis of a 1920x1080 program): live
 * frames 0.00122 to 0.00149 on the recording, the stream and a clip; the
 * frost 0 on all three. The bounds sit at half the live floor and a third of
 * that, so an encoder or scaler change has to move the picture a long way
 * before either side is misread.
 */
export const SHARP_LIVE_MIN = 0.0006
/** A frosted frame has at most this share (the ramps are 4 px wide at 48 rows). */
export const SHARP_HIDDEN_MAX = 0.00015
/** Share of the hidden span that must be frosted (the rest names its frames). */
export const FROSTED_SHARE_MIN = 1

/**
 * Share of horizontally and vertically adjacent pixel pairs whose channel-sum
 * difference exceeds the threshold. Rows and columns both, so a horizontal
 * edge (the block's top) counts as much as a vertical one.
 */
export function sharpFraction(frame, width, height, threshold = SHARP_EDGE_THRESHOLD) {
  let sharp = 0
  let pairs = 0
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const offset = (y * width + x) * 3
      if (x + 1 < width) {
        const next = offset + 3
        const diff =
          Math.abs(frame[offset] - frame[next]) +
          Math.abs(frame[offset + 1] - frame[next + 1]) +
          Math.abs(frame[offset + 2] - frame[next + 2])
        if (diff > threshold) sharp += 1
        pairs += 1
      }
      if (y + 1 < height) {
        const below = offset + width * 3
        const diff =
          Math.abs(frame[offset] - frame[below]) +
          Math.abs(frame[offset + 1] - frame[below + 1]) +
          Math.abs(frame[offset + 2] - frame[below + 2])
        if (diff > threshold) sharp += 1
        pairs += 1
      }
    }
  }
  return pairs ? sharp / pairs : 0
}

// ---------------------------------------------------------------------------
// The content clock (plan 210 D8)
// ---------------------------------------------------------------------------
//
// The fixture draws, on every frame, the wall time it drew it: 17 black and
// white cells along the top right (scripts/fixtures/fixture-window.swift).
// So any copy of a frame, in any output, says when its picture was on the
// screen, and the hide step judges privacy by content instead of by aligning
// each file's timeline to the wall clock. That alignment hangs on one flash
// and on every leg's timeline staying wall-true; on this Mac it was off by
// 140 to 400 ms (a recording's frame-count timeline catches up after drops,
// and the flash itself takes a capture's latency to reach the file), which
// is more than any edge it was asked to judge (S3 thread, 2026-11-22).

/** Strip geometry (fractions, origin top left), as the fixture draws it. */
export const CONTENT_CLOCK = Object.freeze({
  x0: 0.45,
  x1: 0.97,
  y0: 0.03,
  y1: 0.1,
  /** Guard white, guard black, data bits, even parity. */
  cells: 17,
  dataBits: 14,
  /** One count is this many milliseconds of epoch time. */
  stepMs: 8
})

/** The clock wraps after this long (2^14 × 8 ms, about 131 s). */
export const CONTENT_CLOCK_PERIOD_MS = 2 ** CONTENT_CLOCK.dataBits * CONTENT_CLOCK.stepMs

/** The guards must differ by at least this much luma, or nothing is read. */
const CONTENT_CLOCK_MIN_CONTRAST = 100
/** A data cell this close to the guards' midpoint (share of contrast) is unreadable. */
const CONTENT_CLOCK_AMBIGUOUS_SHARE = 0.2

function cellLuma(frame, width, x0, x1, y0, y1) {
  const xa = Math.max(0, Math.floor(x0))
  const xb = Math.max(xa + 1, Math.ceil(x1))
  const ya = Math.max(0, Math.floor(y0))
  const yb = Math.max(ya + 1, Math.ceil(y1))
  let sum = 0
  let count = 0
  for (let y = ya; y < yb; y += 1) {
    for (let x = xa; x < xb; x += 1) {
      const offset = (y * width + x) * 3
      if (offset + 2 >= frame.length) continue
      sum += 0.299 * frame[offset] + 0.587 * frame[offset + 1] + 0.114 * frame[offset + 2]
      count += 1
    }
  }
  return count ? sum / count : 0
}

/**
 * The fixture's draw time for one rgb24 frame, in milliseconds modulo
 * `CONTENT_CLOCK_PERIOD_MS`, or null when the frame carries no readable clock
 * (the frost, a flash, another window, a damaged strip). Each cell is read
 * from its middle half, so a blurred edge between cells never decides a bit,
 * and the parity bit rejects a strip read wrong.
 */
export function decodeContentClock(frame, width, height, clock = CONTENT_CLOCK) {
  const stripX0 = clock.x0 * width
  const cellWidth = ((clock.x1 - clock.x0) * width) / clock.cells
  const stripY0 = clock.y0 * height
  const stripHeight = (clock.y1 - clock.y0) * height
  const lumas = []
  for (let cell = 0; cell < clock.cells; cell += 1) {
    lumas.push(
      cellLuma(
        frame,
        width,
        stripX0 + (cell + 0.25) * cellWidth,
        stripX0 + (cell + 0.75) * cellWidth,
        stripY0 + 0.25 * stripHeight,
        stripY0 + 0.75 * stripHeight
      )
    )
  }
  const [white, black] = lumas
  const contrast = white - black
  if (!(contrast >= CONTENT_CLOCK_MIN_CONTRAST)) return null
  const middle = (white + black) / 2
  const bits = []
  for (const luma of lumas.slice(2)) {
    if (Math.abs(luma - middle) < contrast * CONTENT_CLOCK_AMBIGUOUS_SHARE) return null
    bits.push(luma > middle)
  }
  const data = bits.slice(0, clock.dataBits)
  const parity = bits[clock.dataBits]
  const ones = data.filter(Boolean).length
  if ((ones % 2 === 1) !== parity) return null
  const value = data.reduce((acc, bit) => acc * 2 + (bit ? 1 : 0), 0)
  return value * clock.stepMs
}

/** The clock's strip when the window fills only `place` of the picture (fractions). */
export function contentClockIn(place, clock = CONTENT_CLOCK) {
  return {
    ...clock,
    x0: place.x + place.width * clock.x0,
    x1: place.x + place.width * clock.x1,
    y0: place.y + place.height * clock.y0,
    y1: place.y + place.height * clock.y1
  }
}

/** The epoch milliseconds a decoded (wrapped) clock value nearest `referenceMs` stands for. */
export function unwrapContentClockMs(moduloMs, referenceMs, periodMs = CONTENT_CLOCK_PERIOD_MS) {
  const base = referenceMs - (((referenceMs % periodMs) + periodMs) % periodMs)
  let best = null
  for (const k of [-1, 0, 1]) {
    const candidate = base + k * periodMs + moduloMs
    if (best == null || Math.abs(candidate - referenceMs) < Math.abs(best - referenceMs))
      best = candidate
  }
  return best
}

/** The sweeping block of the fixture windows: one step per redraw, 12 steps. */
export const REDRAW_TICKS = 12
const REDRAW_BLOCK = Object.freeze({ y: 0.96, width: 0.06, travel: 0.34, minWhite: 180 })

/**
 * Which of its 12 places the fixture's sweeping block stands at, or null when
 * no block of its size is there (the still, a flash, another picture). The
 * window moves it one place per redraw, so two pictures one place apart have
 * no redraw between them. Keep in step with scripts/fixtures/fixture-window.swift.
 */
export function decodeRedrawTick(frame, width, height) {
  const row = Math.floor(height * REDRAW_BLOCK.y) * width * 3
  const white = (x) =>
    [0, 1, 2].every((channel) => frame[row + x * 3 + channel] >= REDRAW_BLOCK.minWhite)
  const until = Math.ceil(width * (REDRAW_BLOCK.travel + REDRAW_BLOCK.width)) + 1
  const places = []
  for (let x = 0; x < until; x += 1) if (white(x)) places.push(x)
  if (places.length === 0) return null
  const first = places[0]
  const last = places.at(-1)
  const run = (last - first + 1) / width
  if (places.length !== last - first + 1 || Math.abs(run - REDRAW_BLOCK.width) > 0.015) return null
  const left = (first + last + 1) / 2 / width - REDRAW_BLOCK.width / 2
  const place = (left / REDRAW_BLOCK.travel) * REDRAW_TICKS
  const tick = Math.round(place)
  return tick >= 0 && tick < REDRAW_TICKS && Math.abs(place - tick) <= 0.35 ? Math.abs(tick) : null
}

/**
 * The probe's per-frame features plus `sharp` (the hard-edge share) and
 * `contentMs` (the fixture's content clock, wrapped, or null) for one rgb24
 * buffer of many frames. With `insetWindow`, the place of a window that does
 * not fill the picture, a frame laid out that way also gets `insetMs`, the
 * same clock read there. The Hide screen verdicts never read that one.
 */
export function frostFeaturesFromRawFrames(
  buffer,
  { width, height, repeatThreshold, insetWindow } = {}
) {
  const features = featuresFromRawFrames(buffer, { width, height, repeatThreshold })
  const frameBytes = width * height * 3
  const insetClock = insetWindow ? contentClockIn(insetWindow) : null
  for (const feature of features) {
    const frame = buffer.subarray(feature.index * frameBytes, (feature.index + 1) * frameBytes)
    feature.sharp = Number(sharpFraction(frame, width, height).toFixed(5))
    feature.contentMs = decodeContentClock(frame, width, height)
    feature.tick = decodeRedrawTick(frame, width, height)
    if (insetClock && feature.contentMs == null && feature.layoutMark)
      feature.insetMs = decodeContentClock(frame, width, height, insetClock)
  }
  return features
}

// ---------------------------------------------------------------------------
// Placing a file on the wall clock, and how often its window sent a picture
// ---------------------------------------------------------------------------

/** A white run this close to a flash, by the content clock, is that flash. */
const FLASH_MATCH_MS = 1000
/** Fewer pictures with a readable clock than this place no file. */
const CLOCK_ANCHOR_MIN_PICTURES = 5

/**
 * The file's offset by the content clock: the middle one of "drawn at" minus
 * "in the file at" over every new picture. `roughOffsetMs` only picks the
 * clock's round (131 s), so it may be many seconds off. A strip that lies
 * elsewhere in the picture (a resized window) can be misread, so more than
 * half of the pictures must agree, or the clock places nothing.
 */
function anchorFromContentClock(features, ptsMs, roughOffsetMs) {
  const offsets = []
  let previous = null
  let frameIndex = null
  for (const feature of features) {
    const pts = ptsMs[feature.index]
    if (pts == null || feature.contentMs == null || feature.contentMs === previous) continue
    previous = feature.contentMs
    frameIndex ??= feature.index
    offsets.push(unwrapContentClockMs(feature.contentMs, pts + roughOffsetMs) - pts)
  }
  if (offsets.length < CLOCK_ANCHOR_MIN_PICTURES) return null
  const offsetMs = median(offsets)
  const agree = offsets.filter((offset) => Math.abs(offset - offsetMs) <= FLASH_MATCH_MS / 2)
  return agree.length * 2 > offsets.length ? { offsetMs, frameIndex } : null
}

/**
 * Places one file on the wall clock: `wallMs = ptsMs + offsetMs`.
 *
 * The fixture flashes white at the start and at the end, but a flash is only
 * in the file when a picture was taken during its 200 ms, and a clip may begin
 * after the first one. So the content clock says which flash a white run is.
 * Taking the only one for the wrong flash moved every time in a file by 12 s
 * (2026-12-26). With no flash in the file the clock itself places it.
 *
 * Without a readable clock (a leg that crops the strip), two white runs are
 * the two flashes, and a lone one is the first only if the file goes on for
 * long enough after it to hold the second.
 *
 * @param {object} input
 * @param {Array<{index:number,centre:string,contentMs?:number|null}>} input.features
 * @param {number[]} input.ptsMs
 * @param {Array<{label:string,drawnAtMs:number}>} input.flashes
 * @returns {{anchor:{offsetMs:number,frameIndex:number,by:string}|null, driftMs:number|null}}
 */
export function anchorFile({ features, ptsMs, flashes }) {
  const start = flashes.find((flash) => flash.label === 'start')
  const end = flashes.find((flash) => flash.label === 'end')
  const last = end ?? start
  if (!last || features.length === 0) return { anchor: null, driftMs: null }
  const runs = features
    .filter(
      (feature, position) =>
        feature.centre === 'white' &&
        features[position - 1]?.centre !== 'white' &&
        ptsMs[feature.index] != null
    )
    .map((feature) => feature.index)
  const clock = anchorFromContentClock(features, ptsMs, last.drawnAtMs - ptsMs.at(-1))
  let startRun
  let endRun
  if (clock) {
    const runOf = (flash) =>
      flash &&
      runs.find(
        (index) => Math.abs(ptsMs[index] + clock.offsetMs - flash.drawnAtMs) <= FLASH_MATCH_MS
      )
    startRun = runOf(start)
    endRun = runOf(end)
  } else if (runs.length > 0) {
    const first = runs[0]
    const second = runs.find((index) => ptsMs[index] >= ptsMs[first] + 1000)
    const holdsBoth = start && end && ptsMs.at(-1) - ptsMs[first] >= end.drawnAtMs - start.drawnAtMs
    if (!start) endRun = first
    else if (!end || second != null || holdsBoth) startRun = first
    else endRun = first
    if (startRun != null && end) endRun = second
  }
  const place = (index, flash, by) =>
    index == null ? null : { offsetMs: flash.drawnAtMs - ptsMs[index], frameIndex: index, by }
  const byStart = place(startRun, start, 'start')
  const byEnd = place(endRun, end, 'end')
  return {
    anchor: byStart ?? byEnd ?? (clock ? { ...clock, by: 'clock' } : null),
    driftMs: byStart && byEnd ? Math.round(byEnd.offsetMs - byStart.offsetMs) : null
  }
}

/**
 * How often the window on program sent a new picture between two places of a
 * file, by the clock drawn into each picture. The frames themselves come at
 * the recording's rate whatever the window does. Gaps run from edge to edge,
 * so a picture that stands still to the end counts, and so does the part of
 * the span a short file doesn't hold. Null rates: no frame had a readable
 * clock. `inset` also reads a window that fills only part of the picture.
 */
export function picturePace({ features, ptsMs, fromPts, toPts, inset = false }) {
  let current = null
  let changedAt = fromPts
  let pictures = 0
  let longestGapMs = 0
  let nextPictureMs = null
  for (const feature of features) {
    const pts = ptsMs[feature.index]
    if (pts == null || pts < fromPts || pts >= toPts) continue
    const reading = feature.contentMs ?? (inset ? feature.insetMs : null) ?? null
    if (reading == null || reading === current) continue
    if (current != null) {
      pictures += 1
      nextPictureMs ??= Math.round(pts - fromPts)
      longestGapMs = Math.max(longestGapMs, pts - changedAt)
      changedAt = pts
    }
    current = reading
  }
  if (current == null || toPts <= fromPts)
    return { pictures: 0, perSecond: null, longestGapMs: null, nextPictureMs: null }
  return {
    pictures,
    perSecond: Number(((pictures * 1000) / (toPts - fromPts)).toFixed(1)),
    longestGapMs: Math.round(Math.max(longestGapMs, toPts - changedAt)),
    nextPictureMs
  }
}

/**
 * The pictures after each switch: when the new window appeared, how long its
 * first picture stood, and how often it sent one until `untilMs`.
 *
 * @param {object} input
 * @param {Array<{label:string,color:string,atMs:number,untilMs:number}>} input.switches
 */
export function switchPaces({ features, ptsMs, offsetMs, switches }) {
  return switches.map(({ label, color, atMs, untilMs }) => {
    const cut = features.find((feature) => {
      const wall = ptsMs[feature.index] + offsetMs
      return wall >= atMs && wall < untilMs && feature.centre === color
    })
    if (!cut) return { label, cutAfterMs: null }
    const fromPts = ptsMs[cut.index]
    return {
      label,
      cutAfterMs: Math.round(fromPts + offsetMs - atMs),
      ...picturePace({ features, ptsMs, fromPts, toPts: untilMs - offsetMs, inset: true })
    }
  })
}

/**
 * New pictures a second the window must send around the hidden span. A window
 * covered by another one sends about one, and then a file without a hidden
 * picture proves little. Hosted Macs reach 5 to 7 with the window in sight.
 */
export const HIDE_MIN_PICTURES_PER_SECOND = 3

/**
 * Whether the window was sending pictures before Hide and after Show. Both
 * spans keep their full length when the file ends inside one: over the 150 ms
 * left of a shed file a single picture would read as seven a second.
 */
export function hidePaceVerdict({ features, ptsMs, frost, budget = HIDE_CONTENT_BUDGET }) {
  if (!frost) return { before: null, after: null, failures: [] }
  const from = ptsMs[frost.firstIndex]
  const to = ptsMs[frost.lastIndex] + budget.showEdgeMs
  const pace = (fromPts, toPts) => picturePace({ features, ptsMs, fromPts, toPts })
  const before = pace(from - budget.liveWindowMs, from)
  const after = pace(to, to + budget.liveWindowMs)
  const failures = []
  for (const [when, { perSecond }] of [
    ['before Hide', before],
    ['after Show', after]
  ])
    if (perSecond == null || perSecond < HIDE_MIN_PICTURES_PER_SECOND)
      failures.push(
        `${perSecond ?? 'no'} new pictures a second ${when} (${HIDE_MIN_PICTURES_PER_SECOND} needed): the test window is covered or stands still, so Hide screen can't be judged`
      )
  return { before, after, failures }
}

/**
 * Judges one output over a hide/show pair, in wall time.
 *
 * - Before the hide press (`liveBeforeMs` back) the frames are live.
 * - Inside the hidden span, after `hideEdgeMs`, every frame is frosted (sharp
 *   at most `SHARP_HIDDEN_MAX`) and still (the motion strip repeats).
 * - After Show plus `hideEdgeMs`, the frames are live again (sharp at least
 *   `SHARP_LIVE_MIN`) and moving.
 * - The fixture's own white flashes (the alignment marks) are not judged as
 *   live or not: a flash has no edges by design, and a file cut soon after the
 *   end flash (a clip) would otherwise fall under the live share on them
 *   alone (issue #1329).
 * - The first frosted frame lands within `hideLatencyMaxMs` of the press, and
 *   the first live frame within `showLatencyMaxMs` of Show.
 *
 * @param {object} input
 * @param {Array<{index:number,sharp:number,repeated:boolean,centre:string}>} input.features
 * @param {number[]} input.ptsMs
 * @param {number} input.offsetMs wall = pts + offset
 * @param {number} input.hideAtMs wall time of the hide press
 * @param {number} input.showAtMs wall time of the show press
 * @param {number} [input.untilMs] wall time where the live-after window ends
 * @param {number} [input.liveBeforeMs] how far before the hide to sample live frames
 */
export function hideSpanVerdict({
  features,
  ptsMs,
  offsetMs,
  hideAtMs,
  showAtMs,
  untilMs = Number.POSITIVE_INFINITY,
  liveBeforeMs = 1500,
  budget = SMART_SCENES_BUDGET,
  sharpLiveMin = SHARP_LIVE_MIN,
  sharpHiddenMax = SHARP_HIDDEN_MAX
}) {
  const verdict = {
    hideAtMs,
    showAtMs,
    liveBefore: { frames: 0, sharpFrames: 0, movingFrames: 0, sharpP50: null },
    hidden: { frames: 0, frostedFrames: 0, stillFrames: 0, leaks: [], sharpMax: null },
    liveAfter: { frames: 0, sharpFrames: 0, movingFrames: 0, sharpP50: null },
    hideLatencyMs: null,
    showLatencyMs: null,
    ok: false,
    failures: []
  }
  const before = []
  const after = []
  let hiddenSharp = []
  for (const feature of features) {
    const pts = ptsMs[feature.index]
    if (pts == null) continue
    const wall = pts + offsetMs
    if (wall >= hideAtMs - liveBeforeMs && wall < hideAtMs) {
      if (feature.centre === 'white') continue
      verdict.liveBefore.frames += 1
      before.push(feature.sharp)
      if (feature.sharp >= sharpLiveMin) verdict.liveBefore.sharpFrames += 1
      if (!feature.repeated) verdict.liveBefore.movingFrames += 1
      continue
    }
    if (wall >= hideAtMs && wall < showAtMs) {
      if (verdict.hideLatencyMs == null && feature.sharp <= sharpHiddenMax) {
        verdict.hideLatencyMs = Math.round(wall - hideAtMs)
      }
      if (wall < hideAtMs + budget.hideEdgeMs || wall >= showAtMs - budget.showSlackMs) continue
      verdict.hidden.frames += 1
      hiddenSharp.push(feature.sharp)
      const frosted = feature.sharp <= sharpHiddenMax
      if (frosted) verdict.hidden.frostedFrames += 1
      else
        verdict.hidden.leaks.push({
          index: feature.index,
          wallMs: Math.round(wall),
          sharp: feature.sharp
        })
      if (feature.repeated) verdict.hidden.stillFrames += 1
      continue
    }
    if (wall >= showAtMs && wall < untilMs) {
      if (verdict.showLatencyMs == null && feature.sharp >= sharpLiveMin) {
        verdict.showLatencyMs = Math.round(wall - showAtMs)
      }
      if (wall < showAtMs + budget.hideEdgeMs || feature.centre === 'white') continue
      verdict.liveAfter.frames += 1
      after.push(feature.sharp)
      if (feature.sharp >= sharpLiveMin) verdict.liveAfter.sharpFrames += 1
      if (!feature.repeated) verdict.liveAfter.movingFrames += 1
    }
  }
  verdict.liveBefore.sharpP50 = median(before)
  verdict.liveAfter.sharpP50 = median(after)
  verdict.hidden.sharpMax = hiddenSharp.length ? Math.max(...hiddenSharp) : null

  const failures = verdict.failures
  if (verdict.liveBefore.frames === 0) failures.push('no frames before the hide')
  else if (verdict.liveBefore.sharpFrames < verdict.liveBefore.frames * 0.8)
    failures.push(
      `only ${verdict.liveBefore.sharpFrames}/${verdict.liveBefore.frames} frames before the hide are live-sharp (p50 ${verdict.liveBefore.sharpP50})`
    )
  if (verdict.hidden.frames === 0) failures.push('no frames inside the hidden span')
  else {
    if (verdict.hidden.frostedFrames < verdict.hidden.frames * FROSTED_SHARE_MIN)
      failures.push(
        `${verdict.hidden.leaks.length} live frame(s) inside the hidden span (sharp max ${verdict.hidden.sharpMax}, allowed ${sharpHiddenMax})`
      )
    if (verdict.hidden.stillFrames < verdict.hidden.frames - 1)
      failures.push(
        `the hidden picture moved: ${verdict.hidden.frames - verdict.hidden.stillFrames} changing frame(s) of ${verdict.hidden.frames}`
      )
  }
  if (verdict.liveAfter.frames === 0) failures.push('no frames after Show')
  else {
    if (verdict.liveAfter.sharpFrames < verdict.liveAfter.frames * 0.8)
      failures.push(
        `only ${verdict.liveAfter.sharpFrames}/${verdict.liveAfter.frames} frames after Show are live-sharp (p50 ${verdict.liveAfter.sharpP50})`
      )
    if (verdict.liveAfter.movingFrames === 0) failures.push('the picture after Show never moved')
  }
  if (verdict.hideLatencyMs == null) failures.push('no frosted frame after the hide press')
  else if (verdict.hideLatencyMs > budget.hideLatencyMaxMs)
    failures.push(
      `first frosted frame ${verdict.hideLatencyMs} ms after the press (> ${budget.hideLatencyMaxMs})`
    )
  if (verdict.showLatencyMs == null) failures.push('no live frame after Show')
  else if (verdict.showLatencyMs > budget.showLatencyMaxMs)
    failures.push(
      `first live frame ${verdict.showLatencyMs} ms after Show (> ${budget.showLatencyMaxMs})`
    )
  verdict.ok = failures.length === 0
  return verdict
}

/**
 * How Hide screen's two edges are judged by content (plan 210 D8, macOS).
 */
export const HIDE_CONTENT_BUDGET = Object.freeze({
  /**
   * A picture drawn this close before the Show press may first reach the
   * glass after it (the window server composites it on a later refresh: two
   * at 60 Hz), so ScreenCaptureKit takes it after the Show and it is the
   * screen shown again, not the hidden one. The hide edge needs no slack:
   * a picture drawn after the gate closed is taken after it and held.
   */
  showDisplaySlackMs: 34,
  /**
   * The block's 12 places repeat, so "one place further" may also be 13
   * redraws. At 30 redraws a second a full round takes 400 ms, however busy
   * the Mac is; two pictures at most this far apart can't be a round apart.
   */
  oneRedrawMaxMs: 300,
  /** Share of live frames that must carry a readable clock, or the judge is blind. */
  minReadableShare: 0.8,
  /** A clock read this far behind the newest one before it is out of order. */
  backwardsToleranceMs: 40,
  /** The frost may be this much shorter than the press span in a file's own timeline. */
  frostShortfallMs: 500,
  /** How far before the hide (and after the show) the live share is sampled. */
  liveWindowMs: 1500,
  /** After the frost ends, frames this close are not judged as live or not. */
  showEdgeMs: 700
})

/**
 * Plan 210 D8 by content: no picture the screen showed while it was hidden
 * may reach the file, at either edge or in between. A frame's picture was
 * drawn at its content clock; one drawn at or after the gate closed
 * (`hideGateAtMs`, the backend's `since`) and before the Show press, less the
 * display slack, is a leak, wherever it sits in the file's timeline.
 *
 * One picture is no leak: the window's last one before the Show, when the file
 * proves nothing was drawn between it and the Show. The screen still shows it
 * then, and the capture puts it back once macOS says nothing changed.
 *
 * Also: enough live frames carry a readable clock (else the judge is blind),
 * and the clock never runs backwards (a picture from before the hide shown
 * again after newer ones is a cache leaking, or a misread).
 *
 * @param {object} input
 * @param {Array<{index:number,sharp:number,centre:string,contentMs:number|null}>} input.features
 * @param {number[]} input.ptsMs
 * @param {number} input.hideGateAtMs wall time the gate closed
 * @param {number} input.showAtMs wall time of the show press
 */
export function hiddenContentVerdict({
  features,
  ptsMs,
  hideGateAtMs,
  showAtMs,
  budget = HIDE_CONTENT_BUDGET,
  sharpLiveMin = SHARP_LIVE_MIN,
  clock = CONTENT_CLOCK
}) {
  const verdict = {
    hideGateAtMs,
    showAtMs,
    readable: 0,
    liveFrames: 0,
    liveReadable: 0,
    leaks: [],
    /** Drawn while hidden, but proven to be what the screen showed at the Show. */
    onScreenAtShow: [],
    backwards: [],
    /** The newest picture drawn before the gate closed, and how long before. */
    lastBeforeHideMs: null,
    /** The first picture after the hidden span, drawn this long after the Show press. */
    firstAfterShowMs: null,
    ok: false,
    failures: []
  }
  const leakFromMs = hideGateAtMs
  const leakUntilMs = showAtMs - budget.showDisplaySlackMs
  /**
   * Proof from the pictures alone: the next one in the file was drawn no
   * earlier than the Show and is the window's very next redraw. `why` says
   * what is missing when it isn't proven.
   */
  const screenAtShowProof = (index) => {
    const at = features.findIndex((feature) => feature.index === index)
    const picture = features[at]
    const next = features
      .slice(at + 1)
      .find((feature) => feature.contentMs !== picture.contentMs || feature.tick !== picture.tick)
    const drawnMs = Math.round(unwrapContentClockMs(picture.contentMs, hideGateAtMs) - showAtMs)
    const nextDrawnMs =
      next?.contentMs == null
        ? null
        : Math.round(unwrapContentClockMs(next.contentMs, hideGateAtMs) - showAtMs)
    const place = picture.tick ?? null
    const nextPlace = next?.tick ?? null
    let why = null
    if (place == null || nextPlace == null || nextDrawnMs == null)
      why = 'a place or a draw time is unreadable'
    else if (nextDrawnMs < 0) why = 'the next picture is from before the show too'
    else if (nextDrawnMs - drawnMs > budget.oneRedrawMaxMs)
      why = `more than ${budget.oneRedrawMaxMs} ms apart, the block may have gone a full round`
    else if (nextPlace !== (place + 1) % REDRAW_TICKS)
      why = 'not one place further, the window drew something in between'
    return { proven: why == null, why, place, nextPlace, drawnMs, nextDrawnMs }
  }
  let newest = null
  for (const feature of features) {
    const live = feature.sharp >= sharpLiveMin && feature.centre !== 'white'
    if (live) verdict.liveFrames += 1
    if (feature.contentMs == null) continue
    verdict.readable += 1
    if (live) verdict.liveReadable += 1
    const drawnAtMs = unwrapContentClockMs(feature.contentMs, hideGateAtMs)
    const pts = ptsMs[feature.index]
    // The clock counts in steps: the picture was drawn in [drawnAt, drawnAt + step).
    if (drawnAtMs >= leakFromMs && drawnAtMs + clock.stepMs <= leakUntilMs) {
      verdict.leaks.push({
        index: feature.index,
        ptsMs: pts == null ? null : Math.round(pts),
        drawnAfterHideMs: Math.round(drawnAtMs - hideGateAtMs),
        drawnBeforeShowMs: Math.round(showAtMs - drawnAtMs)
      })
    }
    if (drawnAtMs < hideGateAtMs) {
      const before = hideGateAtMs - drawnAtMs
      if (verdict.lastBeforeHideMs == null || before < verdict.lastBeforeHideMs)
        verdict.lastBeforeHideMs = Math.round(before)
    } else if (drawnAtMs + clock.stepMs > leakUntilMs) {
      const after = drawnAtMs - showAtMs
      if (verdict.firstAfterShowMs == null || after < verdict.firstAfterShowMs)
        verdict.firstAfterShowMs = Math.round(after)
    }
    if (newest != null && drawnAtMs < newest - budget.backwardsToleranceMs)
      verdict.backwards.push({
        index: feature.index,
        behindMs: Math.round(newest - drawnAtMs)
      })
    newest = newest == null ? drawnAtMs : Math.max(newest, drawnAtMs)
  }
  // The window's last picture before the Show is still the screen after it: a
  // busy Mac redraws it only every 100 ms or so.
  verdict.leaks = verdict.leaks.filter((leak) => {
    leak.proof = screenAtShowProof(leak.index)
    if (!leak.proof.proven) return true
    verdict.onScreenAtShow.push(leak)
    return false
  })
  const failures = verdict.failures
  if (verdict.liveFrames === 0) failures.push('no live frames to read the content clock from')
  else if (verdict.liveReadable < verdict.liveFrames * budget.minReadableShare)
    failures.push(
      `the content clock is readable on only ${verdict.liveReadable}/${verdict.liveFrames} live frames (the judge would be blind)`
    )
  if (verdict.leaks.length > 0) {
    const first = verdict.leaks[0]
    const last = verdict.leaks.at(-1)
    failures.push(
      `${verdict.leaks.length} frame(s) show the screen while it was hidden (drawn ${first.drawnAfterHideMs} ms after the hide … ${last.drawnBeforeShowMs} ms before the show; first at pts ${first.ptsMs} ms)`
    )
  }
  if (verdict.backwards.length > 0)
    failures.push(
      `the content clock ran backwards ${verdict.backwards.length} time(s) (up to ${Math.max(...verdict.backwards.map((entry) => entry.behindMs))} ms): an old picture came back`
    )
  verdict.ok = failures.length === 0
  return verdict
}

/**
 * One line per picture from before the Show that the proof was asked about:
 * both places and draw times, also when it passed. A green run without such a
 * line says nothing about the proof.
 */
export function showProofLines({ leaks, onScreenAtShow }) {
  const signed = (ms) => (ms == null ? 'unreadable' : `${ms > 0 ? '+' : ''}${ms} ms`)
  const lines = [...onScreenAtShow, ...leaks].map(
    ({ proof }) =>
      `picture from before the show: place ${proof.place ?? 'unreadable'} drawn at ${signed(proof.drawnMs)}, next: place ${proof.nextPlace ?? 'unreadable'} drawn at ${signed(proof.nextDrawnMs)}; ` +
      (proof.proven ? 'PROVEN still on screen at the show' : `not proven, a leak: ${proof.why}`)
  )
  return [...new Set(lines)]
}

/**
 * Plan 200 D1: a Screen file shed under load ends early. One that ended
 * before the hide can't show how the hide looks in it, so this names why
 * nobody judged it, and the smoke fails with that. Every picture must prove it: the shed was reported before the
 * hide, each live picture's clock is from before it, and there is no hidden
 * still in the file. Null when that isn't so: then the file is judged as ever.
 *
 * @param {object} input
 * @param {Array<{sharp:number,centre:string}>} input.features
 * @param {ReturnType<typeof hiddenContentVerdict>} input.content
 * @param {number | null} input.shedAtMs wall time the shed was reported
 */
export function shedBeforeHideSkip({
  features,
  content,
  shedAtMs,
  sharpHiddenMax = SHARP_HIDDEN_MAX
}) {
  if (shedAtMs == null || shedAtMs >= content.hideGateAtMs) return null
  if (!content.ok || content.liveReadable < content.liveFrames) return null
  if (content.firstAfterShowMs != null) return null
  if (features.some((feature) => feature.centre !== 'white' && feature.sharp <= sharpHiddenMax))
    return null
  return `separate files shed under load (plan 200 D1) ${Math.round(content.hideGateAtMs - shedAtMs)} ms before the hide; the file ends there after ${features.length} pictures, so Hide screen in the Screen file is not judged`
}

/**
 * The frost itself, judged in the file's own timeline instead of the wall
 * clock (a recording's timeline is not wall-true under load): one unbroken
 * run of frosted, still frames around the press span, no live frame inside
 * it, live frames before it and after it, and roughly as long as the span.
 * Its edges are also placed on the wall clock through the flash anchor, for
 * the coarse latency bounds only.
 *
 * @param {object} input
 * @param {Array<{index:number,sharp:number,repeated:boolean,centre:string}>} input.features
 * @param {number[]} input.ptsMs
 * @param {number} input.offsetMs wall = pts + offset (the flash anchor)
 * @param {number} input.hideAtMs wall time of the hide press
 * @param {number} input.showAtMs wall time of the show press
 * @param {number} [input.untilMs] wall time where the live-after window ends
 */
export function frostRunVerdict({
  features,
  ptsMs,
  offsetMs,
  hideAtMs,
  showAtMs,
  untilMs = Number.POSITIVE_INFINITY,
  budget = HIDE_CONTENT_BUDGET,
  latencyBudget = SMART_SCENES_BUDGET,
  sharpLiveMin = SHARP_LIVE_MIN,
  sharpHiddenMax = SHARP_HIDDEN_MAX
}) {
  const verdict = {
    hideAtMs,
    showAtMs,
    frost: null,
    liveBefore: { frames: 0, sharpFrames: 0, movingFrames: 0, sharpP50: null },
    hidden: { frames: 0, frostedFrames: 0, stillFrames: 0, leaks: [], sharpMax: null },
    liveAfter: { frames: 0, sharpFrames: 0, movingFrames: 0, sharpP50: null },
    hideLatencyMs: null,
    showLatencyMs: null,
    ok: false,
    failures: []
  }
  const failures = verdict.failures
  const span = showAtMs - hideAtMs
  const wall = (feature) => {
    const pts = ptsMs[feature.index]
    return pts == null ? null : pts + offsetMs
  }
  const frosted = (feature) => feature.sharp <= sharpHiddenMax && feature.centre !== 'white'
  // The anchor can be off by a few hundred ms, so the frost is looked for
  // well around the presses; the run itself is what is judged.
  const searchFrom = hideAtMs - budget.liveWindowMs
  const searchTo = showAtMs + budget.liveWindowMs
  let first = null
  let last = null
  for (let position = 0; position < features.length; position += 1) {
    const at = wall(features[position])
    if (at == null || at < searchFrom || at > searchTo) continue
    if (!frosted(features[position])) continue
    if (first == null) first = position
    last = position
  }
  if (first == null) {
    failures.push('no frosted frame around the hide and show presses')
    return verdict
  }
  const run = features.slice(first, last + 1)
  const frameMs =
    ptsMs.length > 1 ? (ptsMs.at(-1) - ptsMs[0]) / Math.max(1, ptsMs.length - 1) : 33.3
  const runFromPts = ptsMs[features[first].index]
  const runToPts = ptsMs[features[last].index] + frameMs
  verdict.frost = {
    firstIndex: features[first].index,
    lastIndex: features[last].index,
    durationMs: Math.round(runToPts - runFromPts)
  }
  const sharps = []
  for (const feature of run) {
    verdict.hidden.frames += 1
    sharps.push(feature.sharp)
    if (frosted(feature)) verdict.hidden.frostedFrames += 1
    else
      verdict.hidden.leaks.push({
        index: feature.index,
        ptsMs: Math.round(ptsMs[feature.index]),
        sharp: feature.sharp
      })
    if (feature.repeated) verdict.hidden.stillFrames += 1
  }
  verdict.hidden.sharpMax = sharps.length ? Math.max(...sharps) : null
  if (verdict.hidden.leaks.length > 0)
    failures.push(
      `${verdict.hidden.leaks.length} live frame(s) inside the frost (sharp max ${verdict.hidden.sharpMax}, allowed ${sharpHiddenMax})`
    )
  if (verdict.hidden.stillFrames < verdict.hidden.frames - 1)
    failures.push(
      `the hidden picture moved: ${verdict.hidden.frames - verdict.hidden.stillFrames} changing frame(s) of ${verdict.hidden.frames}`
    )
  if (verdict.frost.durationMs < span - budget.frostShortfallMs)
    failures.push(
      `the frost lasts ${verdict.frost.durationMs} ms in the file, the screen was hidden for ${span} ms`
    )

  const before = []
  const after = []
  const untilPts = untilMs - offsetMs
  for (const feature of features) {
    const pts = ptsMs[feature.index]
    if (pts == null || feature.centre === 'white') continue
    if (pts >= runFromPts - budget.liveWindowMs && pts < runFromPts) {
      verdict.liveBefore.frames += 1
      before.push(feature.sharp)
      if (feature.sharp >= sharpLiveMin) verdict.liveBefore.sharpFrames += 1
      if (!feature.repeated) verdict.liveBefore.movingFrames += 1
    } else if (pts >= runToPts + budget.showEdgeMs && pts < untilPts) {
      verdict.liveAfter.frames += 1
      after.push(feature.sharp)
      if (feature.sharp >= sharpLiveMin) verdict.liveAfter.sharpFrames += 1
      if (!feature.repeated) verdict.liveAfter.movingFrames += 1
    }
  }
  verdict.liveBefore.sharpP50 = median(before)
  verdict.liveAfter.sharpP50 = median(after)
  if (verdict.liveBefore.frames === 0) failures.push('no frames before the frost')
  else if (verdict.liveBefore.sharpFrames < verdict.liveBefore.frames * 0.8)
    failures.push(
      `only ${verdict.liveBefore.sharpFrames}/${verdict.liveBefore.frames} frames before the frost are live-sharp (p50 ${verdict.liveBefore.sharpP50})`
    )
  if (verdict.liveAfter.frames === 0) failures.push('no frames after the frost')
  else {
    if (verdict.liveAfter.sharpFrames < verdict.liveAfter.frames * 0.8)
      failures.push(
        `only ${verdict.liveAfter.sharpFrames}/${verdict.liveAfter.frames} frames after the frost are live-sharp (p50 ${verdict.liveAfter.sharpP50})`
      )
    if (verdict.liveAfter.movingFrames === 0) failures.push('the picture after Show never moved')
  }
  verdict.hideLatencyMs = Math.round(runFromPts + offsetMs - hideAtMs)
  verdict.showLatencyMs = Math.round(runToPts + offsetMs - showAtMs)
  if (verdict.hideLatencyMs > latencyBudget.hideLatencyMaxMs)
    failures.push(
      `first frosted frame ${verdict.hideLatencyMs} ms after the press (> ${latencyBudget.hideLatencyMaxMs})`
    )
  if (verdict.showLatencyMs > latencyBudget.showLatencyMaxMs)
    failures.push(
      `first live frame ${verdict.showLatencyMs} ms after Show (> ${latencyBudget.showLatencyMaxMs})`
    )
  verdict.ok = failures.length === 0
  return verdict
}

/**
 * D5 against the probe's variant stats (`pixels.latencyMs`, black and
 * wrong-layout totals, cuts seen). Timing is measured, not an absolute gate:
 * main also exceeds 150 ms on this host (plan-231-run/AB/notes.md).
 */
export function switchGate(stats) {
  const failures = []
  if (!stats) return { ok: false, failures: ['no switch statistics'] }
  const pixels = stats.pixels
  if (!pixels) failures.push('no pixel evidence (the recording could not be aligned)')
  else {
    if (pixels.latencyMs?.p95 == null) failures.push('no switch latency measured')
    const black = (pixels.blackFramesTotal ?? 0) + (pixels.afterCutBlackFramesTotal ?? 0)
    if (black > 0) failures.push(`${black} black frame(s)`)
    if ((pixels.wrongLayoutFramesTotal ?? 0) > 0)
      failures.push(`${pixels.wrongLayoutFramesTotal} wrong-layout frame(s)`)
    if (pixels.cutsSeen < stats.switches)
      failures.push(`only ${pixels.cutsSeen}/${stats.switches} cuts seen in the recording`)
  }
  if (stats.failed > 0) failures.push(`${stats.failed} switch(es) refused or never settled`)
  return { ok: failures.length === 0, failures }
}

/** The follow budget: settle, then a switch, plus what the smoke cannot observe. */
export function followBudgetMs(budget = SMART_SCENES_BUDGET) {
  return budget.followSettleMs + budget.switchP95Ms + budget.followObservationSlackMs
}

/**
 * D10 rows: `{ label, expect: 'switch' | 'stay', switched, latencyMs }` where
 * `latencyMs` runs from the moment the OS showed the app in front to the new
 * window's first program frame.
 */
export function followGate(rows, budget = SMART_SCENES_BUDGET) {
  const failures = []
  const limit = followBudgetMs(budget)
  if (!rows?.length) return { ok: false, failures: ['no follow rows'], budgetMs: limit }
  for (const row of rows) {
    if (row.expect === 'switch') {
      if (!row.switched) failures.push(`${row.label}: the stream did not follow`)
      else if (row.latencyMs == null) failures.push(`${row.label}: followed, but no pixel latency`)
      else if (row.latencyMs > limit)
        failures.push(`${row.label}: followed after ${row.latencyMs} ms (> ${limit} ms)`)
    } else if (row.switched) {
      failures.push(`${row.label}: the stream switched although it should have stayed`)
    }
  }
  return { ok: failures.length === 0, failures, budgetMs: limit }
}

/**
 * D11: `{ onFront: {hidden, reason, latencyMs}, onLeave: {hidden},
 * manual: {afterFront: {hidden, reason}, afterLeave: {hidden}, afterShow: {hidden}} }`.
 */
export function passwordManagerGate(result, budget = SMART_SCENES_BUDGET) {
  const failures = []
  if (!result) return { ok: false, failures: ['no password-manager evidence'] }
  if (!result.onFront?.hidden)
    failures.push('the screen did not hide when the listed app came to the front')
  else {
    if (result.onFront.reason !== 'password-manager')
      failures.push(`hidden for "${result.onFront.reason}", not the password-manager list`)
    if (result.onFront.latencyMs == null || result.onFront.latencyMs > budget.passwordManagerHideMs)
      failures.push(
        `hid after ${result.onFront.latencyMs ?? 'n/a'} ms (> ${budget.passwordManagerHideMs} ms)`
      )
  }
  if (result.onLeave?.hidden !== false)
    failures.push('the screen did not come back when the app left the front')
  if (result.manual) {
    if (!result.manual.afterFront?.hidden || result.manual.afterFront.reason !== 'you')
      failures.push('a manual hide did not survive the listed app coming to the front')
    if (!result.manual.afterLeave?.hidden)
      failures.push('a manual hide was auto-shown when the app left the front')
    if (result.manual.afterShow?.hidden !== false)
      failures.push('Show screen did not show after the manual hide')
  } else failures.push('the manual-hide half was not run')
  return { ok: failures.length === 0, failures }
}

/** Step 3: `{ refusedWhileGone, appliedAfterRelaunch, windowIdBefore, windowIdAfter }`. */
export function relaunchGate(result) {
  const failures = []
  if (!result) return { ok: false, failures: ['no relaunch evidence'] }
  if (!result.refusedWhileGone)
    failures.push('applying the scene while its app was quit was not refused')
  if (!result.appliedAfterRelaunch)
    failures.push('the scene did not switch after its app relaunched')
  if (result.windowIdBefore && result.windowIdBefore === result.windowIdAfter)
    failures.push('the relaunched app kept the same window id, so the relaunch proved nothing')
  if (result.appliedAfterRelaunch && result.windowIdAfter !== result.expectedWindowId)
    failures.push(
      `the scene shows ${result.windowIdAfter}, not the relaunched window ${result.expectedWindowId}`
    )
  return { ok: failures.length === 0, failures }
}

/**
 * Step 7 (plan 219): a captured window minimized for a while on the canvas
 * is held, never restarted, and comes back on the same generation; a start
 * on an out-of-sight window is refused with copy the streamer can act on,
 * and goes live once the window is back.
 */
export function outOfSightGate(result) {
  const failures = []
  if (!result) return { ok: false, failures: ['no out-of-sight evidence'] }
  if (!result.noticed) failures.push('no out-of-sight notice while the window was minimized')
  if (result.recoveryPhases?.length)
    failures.push(
      `capture recovery ran (${result.recoveryPhases.join(', ')}) for a window that was only minimized`
    )
  if (result.sourceMissingSeen)
    failures.push('the window went source-missing while it was only minimized')
  if (result.screenStates?.some((state) => state !== 'live'))
    failures.push(
      `the screen preview left live (${result.screenStates.join(', ')}) during the hold`
    )
  if (!(result.framesWhileHidden >= result.framesBefore))
    failures.push('the frame counter reset during the hold, so the generation was replaced')
  if (!(result.framesAfter > result.framesWhileHidden))
    failures.push('frames did not resume after the window was restored')
  if (!result.back) failures.push('no window-back notice after the restore')
  if (result.refusal) {
    if (result.refusal.state !== 'source-missing')
      failures.push(
        `a start on the minimized window answered ${result.refusal.state}, not source-missing`
      )
    if (!result.refusal.copyOk)
      failures.push(`the refusal copy was ${JSON.stringify(result.refusal.message)}`)
    if (!result.refusal.liveAfterRestore)
      failures.push('the same start did not go live once the window was restored')
  } else {
    failures.push('no refusal evidence for a start on the minimized window')
  }
  return { ok: failures.length === 0, failures }
}

/** The plan 219 S2 refusal, without an id, an enum or an engine name. */
export function outOfSightRefusalCopyOk(message) {
  if (typeof message !== 'string') return false
  return (
    / is minimized, hidden or on another desktop\. Bring it back, then try again\.$/.test(
      message
    ) && !/screencapturekit|SourceMissing|ScreenCaptureKit/.test(message)
  )
}

/** Step 1: two scenes made for the fixtures, each with `app` and no `audio`. */
export function newScenesGate(scenes, fixtures) {
  const failures = []
  for (const fixture of fixtures) {
    const scene = (scenes ?? []).find(
      (entry) => entry.visual?.sources?.app?.bundleId === fixture.bundleId
    )
    if (!scene) {
      failures.push(`no scene made for ${fixture.name} (${fixture.bundleId})`)
      continue
    }
    if (scene.name !== fixture.name)
      failures.push(`scene for ${fixture.name} is named "${scene.name}"`)
    if (scene.audio !== undefined)
      failures.push(`scene "${scene.name}" pins audio; Add scene… keeps none`)
    if (scene.visual.sources.app.follows !== true)
      failures.push(`scene "${scene.name}" does not follow`)
    if (scene.visual.sources.screenId) failures.push(`scene "${scene.name}" still names a display`)
  }
  return { ok: failures.length === 0, failures }
}

/**
 * W117: whether a red fixture window of `window` size fills the picture as
 * Fit draws it: centred, and as large as the frame takes. `frame` is one RGB
 * frame. The middle row and the middle column carry the window's red from edge
 * to edge (the marker letter only darkens it).
 */
export function windowFillsPictureVerdict({ frame, width, height, window, tolerance = 0.012 }) {
  const red = (x, y) => {
    const at = (y * width + x) * 3
    return frame[at] > 90 && frame[at] > 2 * frame[at + 1] && frame[at] > 2 * frame[at + 2]
  }
  const extent = (length, isRed) => {
    let first = -1
    let last = -1
    for (let index = 0; index < length; index += 1) {
      if (!isRed(index)) continue
      if (first < 0) first = index
      last = index
    }
    return first < 0 ? null : [first / length, (last + 1) / length]
  }
  const across = extent(width, (x) => red(x, Math.floor(height / 2)))
  const down = extent(height, (y) => red(Math.floor(width / 2), y))
  const fit = Math.min(width / window.width, height / window.height)
  const wanted = [(window.width * fit) / width, (window.height * fit) / height].map((share) => [
    (1 - share) / 2,
    (1 + share) / 2
  ])
  const size = `${window.width}x${window.height}`
  const percent = (range) =>
    range ? range.map((at) => (at * 100).toFixed(1)).join(' to ') : 'none'
  const failures = []
  for (const [name, seen, want] of [
    ['across', across, wanted[0]],
    ['down', down, wanted[1]]
  ]) {
    if (!seen || seen.some((at, index) => Math.abs(at - want[index]) > tolerance))
      failures.push(`the ${size} window covers ${percent(seen)} % ${name}, not ${percent(want)} %`)
  }
  return { ok: failures.length === 0, failures, across, down }
}

/**
 * A start that could only record a whole display while a window is shared: it
 * must be refused in the wanted words, with nothing running and no file left,
 * not even an empty one.
 */
export function windowRefusalVerdict({ name, wanted, refusal, state, files }) {
  const failures = []
  if (refusal == null) failures.push(`${name}: a shared window was not refused`)
  else if (!wanted.test(refusal)) failures.push(`${name}: refused for another reason: ${refusal}`)
  if (!['idle', 'failed'].includes(state))
    failures.push(`${name}: the session is ${state} after it`)
  if (files.length > 0) failures.push(`${name}: left ${files.join(', ')}`)
  return { ok: failures.length === 0, failures, refusal, files }
}

/**
 * The whole run: every step's verdict in one list, in step order, so the
 * summary's last lines name what failed. An output of the hide step that
 * nobody judged is a failure: a green run must mean every output was looked at.
 */
export function smartScenesVerdict(steps) {
  const failures = []
  for (const [name, step] of Object.entries(steps ?? {})) {
    if (!step) {
      failures.push(`${name}: not run`)
      continue
    }
    if (step.skipped) continue
    for (const failure of step.failures ?? []) failures.push(`${name}: ${failure}`)
    if (step.outputs) {
      for (const [output, verdict] of Object.entries(step.outputs)) {
        if (!verdict) {
          failures.push(`${name}: ${output} missing`)
          continue
        }
        for (const failure of verdict.failures ?? []) failures.push(`${name}/${output}: ${failure}`)
        if (verdict.skipped) failures.push(`${name}/${output}: not judged: ${verdict.reason}`)
      }
    }
  }
  return { ok: failures.length === 0, failures }
}

function median(values) {
  const sorted = values.filter((value) => typeof value === 'number').sort((a, b) => a - b)
  if (!sorted.length) return null
  return sorted[Math.floor((sorted.length - 1) / 2)]
}
