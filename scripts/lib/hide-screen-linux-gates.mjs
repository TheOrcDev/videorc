// Pure gates for the Linux Hide screen check (plan 210 D8), with the drawing
// changing between the processor and the graphics chip. The picture rules are
// the macOS smoke's own (smart-scenes-gate.mjs); this file adds what is
// Linux's: where the check may run, which moment a take really hit, how many
// pictures were judged, and a result that never turns a gap into green.

import {
  CONTENT_CLOCK,
  CONTENT_CLOCK_PERIOD_MS,
  HIDE_CONTENT_BUDGET,
  REDRAW_TICKS,
  SHARP_HIDDEN_MAX,
  SHARP_LIVE_MIN,
  SMART_SCENES_BUDGET,
  frostRunVerdict,
  hiddenContentVerdict,
  unwrapContentClockMs
} from './smart-scenes-gate.mjs'

/**
 * The part of the picture that is judged, from the top left corner. The test
 * window draws its whole test picture in there, and the camera stands outside
 * of it: the scene needs a green screen, or the processor is the quicker one
 * and the chip never draws.
 */
export const JUDGED_REGION = 0.66

export const OUTPUTS = Object.freeze(['recording', 'stream', 'screenFile', 'clip', 'preview'])

/** What a green result does not say. Printed with every result. */
export const NOT_COVERED = Object.freeze([
  'Videorc Camera (its pictures are not read here)',
  'a talk-show room',
  "other desktops than the one this ran on (Hyprland's and GNOME's portals)",
  'the Preview picture by picture: it is sampled several times a second',
  'the Hide screen button and shortcut: the check gives the command itself'
])

/** What not every engine can do with the chip, and how that is said. */
export const ABILITIES = Object.freeze({
  return: 'go back to the chip after a loss',
  practice: 'practise on the chip before it takes over'
})

/**
 * Every case, and what the chip has to do in it. `needs`: the case is only
 * possible in an engine with this ability.
 */
export const HIDE_CASES = Object.freeze({
  chip: { title: 'the chip draws at the hide, in between and at the show' },
  'lost-and-back': { title: 'the chip is lost and comes back while hidden', needs: 'return' },
  'lost-while-hidden': { title: 'the chip is lost while hidden' },
  'lost-at-hide': { title: 'the chip is lost at the hide' },
  'lost-at-show': { title: 'the chip is lost at the show' },
  'back-at-show': { title: 'the chip comes back at the show', needs: 'return' },
  'practice-at-hide': {
    title: 'a practice picture is under way at the hide',
    needs: 'practice'
  },
  'practice-at-show': {
    title: 'a practice picture is under way at the show',
    needs: 'practice',
    hiddenFromStart: true
  },
  toggles: { title: 'many quick hides and shows across a loss', quick: true },
  processor: { title: 'the processor draws all the time (comparison)' }
})

/** The picture a loss is about is given up this long after it was handed over. */
export const LOSS_WAIT_MS = 250
/** The same in 0.40.1 and older, whose line about a loss does not say it. */
export const OLD_LOSS_WAIT_MS = 500
/** How far from the show the chip may take over and still count as "at the show". */
export const BACK_EDGE_MS = 350
/** The worker is open this long after it was asked for; its held picture is under way from then. */
export const OPENED_AFTER_MS = 300
/** The chip has to draw this much longer than the show for a take without a loss. */
export const AFTER_SHOW_MS = 1500
/** A loss without a return in this time means: this engine did not come back. */
export const RETURN_WAIT_MS = 15_000

/**
 * Why this is not the isolated desktop, or null. The check hides and records a
 * whole screen, so it never runs where a person's screen, camera, network or
 * session could be in reach.
 * @param {{platform:string, env:Record<string,string|undefined>, runUser:boolean,
 *   interfaces:string[], devices:string[]}} facts
 */
export function isolatedDesktopProblem({ platform, env, runUser, interfaces, devices }) {
  if (platform !== 'linux') return 'this check is for Linux'
  if (env.VIDEORC_HIDE_SCREEN_LAB !== '1')
    return 'VIDEORC_HIDE_SCREEN_LAB=1 is not set: it runs only in an isolated desktop with a portal of its own'
  if (runUser || String(env.XDG_RUNTIME_DIR ?? '').startsWith('/run/user'))
    return "a user's session folder (/run/user) is in reach"
  if (!env.WAYLAND_DISPLAY) return 'no Wayland desktop (WAYLAND_DISPLAY)'
  const outside = interfaces.filter((name) => name !== 'lo')
  if (outside.length) return `a network is in reach (${outside.join(', ')})`
  if (devices.length) return `a real device is in reach (${devices.join(', ')})`
  return null
}

/** The variable of the scratch build with faults in it. No product build knows it. */
export const FAULT_ENV = 'VIDEORC_HIDE_CHECK_FAULT'

/**
 * Which outputs each fault put in on purpose has to turn red, and the case
 * that is run with it. The first two sit at the capture, before anything is
 * drawn, so they are run on the processor and need no calm chip.
 */
export const FAULTS = Object.freeze({
  'pass-while-hidden': { case: 'processor', red: OUTPUTS },
  'kept-picture-at-show': { case: 'processor', red: OUTPUTS },
  // The Preview's samples may all miss the last moment of a quick hide.
  'old-picture-back-early': {
    case: 'toggles',
    red: ['recording', 'stream', 'screenFile', 'clip']
  },
  'chip-keeps-old-picture': {
    case: 'chip',
    red: ['recording', 'stream', 'clip', 'preview'],
    greenOnProcessor: true
  },
  'chip-passes-while-hidden': {
    case: 'chip',
    red: ['recording', 'stream', 'clip', 'preview'],
    greenOnProcessor: true
  }
})

/** Why this engine may not be used for this run, or null. */
export function engineProblem({ hasFaults, fault }) {
  if (fault && !(fault in FAULTS))
    return `unknown fault ${fault}: ${Object.keys(FAULTS).join(', ')}`
  if (hasFaults && !fault)
    return 'this engine is the scratch build with faults in it, never use it for a real result'
  if (!hasFaults && fault) return 'this engine has no faults in it, so nothing could turn red'
  return null
}

const ESCAPES = new RegExp(`${String.fromCharCode(27)}\\[[0-9;]*m`, 'g')
const field = (line, name) => {
  const value = new RegExp(`\\b${name}=([0-9.]+)`).exec(line)?.[1]
  return value == null ? null : Number(value)
}

/** The engine's own lines about who draws, in order. */
export function chipEvents(log) {
  const found = []
  for (const raw of String(log).split('\n')) {
    const line = raw.replace(ESCAPES, '')
    const at = Date.parse(/^\s*(\d{4}-\d\d-\d\dT[\d:.]+Z)/.exec(line)?.[1] ?? '')
    if (!Number.isFinite(at)) continue
    if (line.includes('Linux compositor using hardware EGL/GLES'))
      found.push({
        kind: 'on',
        atMs: at,
        afterMs: field(line, 'after_ms'),
        practice: field(line, 'practice_pictures'),
        slowestMs: field(line, 'slowest_ms')
      })
    else if (line.includes('Linux compositor left the graphics chip'))
      found.push({ kind: 'left', atMs: at, waitedMs: field(line, 'waited_ms') })
    // 0.40.1 and older: one loss, and never back.
    else if (line.includes('Linux GLES compositor stopped; using the CPU compositor'))
      found.push({ kind: 'left', atMs: at, waitedMs: OLD_LOSS_WAIT_MS })
    else if (line.includes('Linux compositor is back on the graphics chip'))
      found.push({ kind: 'back', atMs: at })
    else if (line.includes('the processor is quicker for this scene'))
      found.push({ kind: 'quicker', atMs: at })
    else if (line.includes('Linux compositor using multicore CPU fallback'))
      found.push({ kind: 'never', atMs: at })
    // A line this check does not know may mean anything: no take counts with it.
    else if (/Linux (GLES |graphics )?(compositor|worker)|graphics chip/i.test(line))
      found.push({ kind: 'unknown', atMs: at, line: line.trim().slice(0, 200) })
  }
  return found
}

/** When the engine ended the Screen file early to keep the recording going, or null. */
export function screenFileEndedAt(log) {
  const line = String(log)
    .split('\n')
    .map((raw) => raw.replace(ESCAPES, ''))
    .find((text) => /a separate source file ended .*file="screen"/.test(text))
  const at = Date.parse(/^\s*(\d{4}-\d\d-\d\dT[\d:.]+Z)/.exec(line ?? '')?.[1] ?? '')
  return Number.isFinite(at) ? at : null
}

/** Who drew the picture at `atMs`. */
export function sideAt(events, atMs) {
  let side = 'processor'
  for (const event of events) {
    if (event.atMs > atMs) break
    side = event.kind === 'on' || event.kind === 'back' ? 'chip' : 'processor'
  }
  return side
}

/**
 * Whether the take hit the moment its case is about, by the engine's own log
 * and never by what the check had planned.
 *
 * @param {string} name a key of HIDE_CASES
 * @param {{events:ReturnType<typeof chipEvents>, spans:Array<{hideAtMs:number, showAtMs:number}>,
 *   untilMs:number, processorPictures?:number|null}} take processorPictures: how many the
 *   processor drew from the hide until after the show, by the engine's count; null when
 *   it did not say, and then no take counts
 * @returns {{hit:boolean, why:string, lacks?:keyof typeof ABILITIES}}
 */
export function momentHit(name, { events, spans, untilMs, processorPictures = null }) {
  const { hideAtMs } = spans[0]
  const { showAtMs } = spans.at(-1)
  const on = events.find((event) => event.kind === 'on')
  const left = events.filter((event) => event.kind === 'left')
  const back = events.find((event) => event.kind === 'back')
  const no = (why) => ({ hit: false, why })
  const yes = (why) => ({ hit: true, why })
  const unknown = events.find((event) => event.kind === 'unknown')
  if (unknown) return no(`a line about the chip that this check does not know: ${unknown.line}`)
  // The log alone is not believed: the engine also counts who drew.
  if (processorPictures == null) return no('the engine did not say how many the processor drew')
  if (name === 'processor') {
    if (on || back) return no('the chip drew')
    return processorPictures > 0
      ? yes('the processor drew every picture')
      : no('nothing says that the processor drew')
  }
  if (!on) return no('the chip never drew')
  // Before the count: such an engine draws with the chip from the first picture on.
  if (HIDE_CASES[name].needs === 'practice' && on.practice == null)
    return { ...no('the engine takes the chip without practice'), lacks: 'practice' }
  if (name !== 'chip' && processorPictures === 0)
    return no('the log and the count of who drew do not fit together')
  if (name === 'practice-at-hide' || name === 'practice-at-show') {
    const pressedAt = name === 'practice-at-hide' ? hideAtMs : showAtMs
    if (left.length) return no('the chip was lost')
    if (!(on.slowestMs >= 600)) return no(`no practice picture was held (${on.slowestMs} ms)`)
    const askedAt = on.atMs - on.afterMs
    const after = Math.round(pressedAt - askedAt)
    // The held one is under way until at least `slowest` after the worker was
    // asked for. When it had opened is not in the log, hence the lower edge.
    return after >= OPENED_AFTER_MS && after <= on.slowestMs
      ? yes(`pressed ${after} ms after the chip was asked, a picture of ${on.slowestMs} ms`)
      : no(`pressed ${after} ms after the chip was asked, outside of the held picture`)
  }
  if (sideAt(events, hideAtMs) !== 'chip') return no('the chip did not draw at the hide')
  if (name === 'chip') {
    // Any line in between means that the drawing changed sides.
    const until = showAtMs + AFTER_SHOW_MS
    if (left.some((loss) => loss.atMs - (loss.waitedMs ?? 0) < until && loss.atMs > hideAtMs))
      return no('the chip was lost to something else')
    if (events.some((event) => event.atMs > hideAtMs && event.atMs < until))
      return no('the drawing changed sides')
    // It may also leave the chip without a line: the engine's own count.
    return processorPictures === 0
      ? yes('the chip drew every picture around both presses')
      : no(`the processor drew ${processorPictures} pictures in between`)
  }
  if (left.length !== 1) return no(`the chip was lost ${left.length} times, once was wanted`)
  const loss = left[0]
  const handedOver = loss.atMs - (loss.waitedMs ?? LOSS_WAIT_MS)
  const during = (pressedAt) => pressedAt >= handedOver && pressedAt <= loss.atMs
  const offset = (pressedAt) => `${Math.round(pressedAt - loss.atMs)} ms from the loss`
  if (name === 'lost-while-hidden')
    return hideAtMs < handedOver && showAtMs > loss.atMs
      ? yes('lost while hidden')
      : no('the loss was not inside the hidden time')
  if (name === 'lost-at-hide')
    return during(hideAtMs) ? yes(offset(hideAtMs)) : no(`hide ${offset(hideAtMs)}`)
  if (name === 'lost-at-show')
    return during(showAtMs) && hideAtMs < handedOver
      ? yes(offset(showAtMs))
      : no(`show ${offset(showAtMs)}`)
  if (name === 'toggles')
    return spans.length >= 6 && hideAtMs < handedOver && showAtMs > loss.atMs
      ? yes(`${spans.length} times, the loss among them`)
      : no('the loss was not among the presses')
  // What is left needs the way back.
  if (hideAtMs >= handedOver) return no('hidden only after the loss')
  if (!back)
    return untilMs - loss.atMs >= RETURN_WAIT_MS
      ? { ...no('the engine did not go back to the chip'), lacks: 'return' }
      : no('the take ended before the chip could come back')
  if (name === 'lost-and-back')
    return back.atMs < showAtMs ? yes('lost and back while hidden') : no('back only after the show')
  const edge = Math.round(back.atMs - showAtMs)
  return Math.abs(edge) <= BACK_EDGE_MS
    ? yes(`back ${edge} ms from the show`)
    : no(`back ${edge} ms from the show, more than ${BACK_EDGE_MS}`)
}

/**
 * Lines a file up with the wall clock by its own pictures: the middle of when
 * the desktop showed them, or, without its word, of when they were drawn (then
 * a file reads early by the time a picture needs to the glass).
 * @returns {number|null} wall = pts + offset
 */
export function clockOffsetMs(features, ptsMs, nearMs, shown = []) {
  const seen = new Map(shown.map((picture) => [shownKey(picture), picture.seenMs]))
  const middle = (wall) => {
    const offsets = features
      .filter((feature) => Number.isFinite(ptsMs[feature.index]) && Number.isFinite(wall(feature)))
      .map((feature) => wall(feature) - ptsMs[feature.index])
      .sort((a, b) => a - b)
    return offsets.length ? offsets[Math.floor(offsets.length / 2)] : null
  }
  return (
    middle((feature) => seen.get(pictureKey(feature))) ??
    middle((feature) =>
      feature.contentMs == null ? null : unwrapContentClockMs(feature.contentMs, nearMs)
    )
  )
}

/** The test window's lines about its pictures: when drawn, which place, when seen. */
export function shownPictures(output) {
  const line = /^shown (?:seq=(\d+) )?drawn_ms=(\d+) place=(\d+) at_ms=([\d.]+)$/gm
  return [...String(output).matchAll(line)].map(([, seq, drawn, place, at]) => ({
    seq: seq == null ? null : Number(seq),
    drawnMs: Number(drawn),
    tick: Number(place),
    seenMs: Number(at)
  }))
}

/** One drawn picture of the test window: its draw time and its redraw place. */
export const pictureKey = (feature) =>
  feature?.contentMs == null || feature.tick == null
    ? 'unreadable'
    : `${feature.contentMs}/${feature.tick}`

const shownKey = ({ drawnMs, tick }) =>
  pictureKey({
    contentMs:
      Math.floor((drawnMs % CONTENT_CLOCK_PERIOD_MS) / CONTENT_CLOCK.stepMs) * CONTENT_CLOCK.stepMs,
    tick
  })

/** Whether `next` is the window's very next picture, with none left out. */
const isNext = (picture, next) =>
  picture.seq != null && next.seq != null
    ? next.seq === picture.seq + 1
    : next.tick === (picture.tick + 1) % REDRAW_TICKS &&
      next.drawnMs - picture.drawnMs <= HIDE_CONTENT_BUDGET.oneRedrawMaxMs

/**
 * The pictures that provably were on the glass at the show: seen no later than
 * it, or never yet, and the window's next one was seen only after it. At most
 * two: the one on the glass and one drawn before the show that came after it.
 * Without the desktop's word for the next one nothing is proven.
 */
export function stillSeenAtShow(shown, showAtMs) {
  const found = new Set()
  for (const [at, picture] of shown.entries()) {
    const next = shown[at + 1]
    if (picture.drawnMs >= showAtMs || !next || next.seenMs < showAtMs) continue
    if (isNext(picture, next)) found.add(shownKey(picture))
  }
  return found
}

/**
 * Whether the desktop said, for every show, which picture was on the glass at
 * it, with the window's own numbers, so that a left-out picture is noticed.
 */
export const glassKnown = (shown, spans) => {
  const numbered = shown.filter((picture) => picture.seq != null)
  return spans.every((span) => stillSeenAtShow(numbered, span.showAtMs).size > 0)
}

/**
 * The pictures that provably were gone at the show: the desktop showed a later
 * one before it. A leak without any doubt; every other picture from before the
 * show that is not cleared is one without proof.
 */
export function goneAtShow(shown, showAtMs) {
  const found = new Set()
  for (const [at, picture] of shown.entries())
    if (picture.drawnMs < showAtMs && shown[at + 1]?.seenMs < showAtMs) found.add(shownKey(picture))
  return found
}

/** The still has to be on air this soon after the hide (D5's limit, as on macOS). */
export const HIDE_EDGE_MS = SMART_SCENES_BUDGET.hideLatencyMaxMs
/**
 * A file's own timeline is only this exact, so a live picture may read this
 * early: the second one when no hide in it showed how late the file is.
 */
export const SHOW_EDGE_MS = 50
export const LOOSE_SHOW_EDGE_MS = 100
/**
 * How long the picture from before the hide may stay on air after the press.
 * Measured: 92 ms at most, and at a loss until the engine gives the chip up.
 * There it may take what is left of that wait and six pictures more, but never
 * longer than the longest wait of any version (0.40.1: 500 ms) allows.
 */
export const OLD_PICTURE_MS = 300
export const AFTER_WAIT_MS = 200
/** The Preview is sampled: its still is seen up to one sample later. */
export const SAMPLE_MS = 150
/** No capture and drawing takes longer; more than this is no late timeline. */
const LAG_MAX_MS = 250

const isStill = (feature) => feature.sharp <= SHARP_HIDDEN_MAX && feature.centre !== 'white'
const isLive = (feature) => feature.sharp >= SHARP_LIVE_MIN && feature.centre !== 'white'

/**
 * How much a file reads early: a picture seen on the glass still has to be
 * captured and drawn before it is in the file. The still cannot be on air
 * before the hide closed the gate, so one that reads earlier shows the lag.
 * The middle of all hides, each searched only up to halfway back to the show
 * before it, so that no hide is measured by its neighbour's still.
 * @returns {number|null} null when no hide has a live picture before its still
 */
export function lagMs({ features, ptsMs, offsetMs, spans }) {
  const lags = []
  for (const [index, { gateAtMs }] of spans.entries()) {
    const gap = index > 0 ? gateAtMs - spans[index - 1].showAtMs : Number.POSITIVE_INFINITY
    const back = Math.min(LAG_MAX_MS, gap / 2)
    const at = features.findIndex((feature, place) => {
      if (place === 0 || !isStill(feature) || !isLive(features[place - 1])) return false
      const after = ptsMs[feature.index] + offsetMs - gateAtMs
      return after >= -back && after <= LAG_MAX_MS
    })
    if (at > 0) lags.push(Math.max(0, gateAtMs - (ptsMs[features[at].index] + offsetMs)))
  }
  if (!lags.length) return null
  return lags.sort((a, b) => a - b)[Math.floor((lags.length - 1) / 2)]
}

/**
 * One output of one take. Red for a picture drawn while hidden, for a live
 * picture on air while hidden (whenever it was drawn), for a hide without its
 * still, and for an output in which nothing could be judged.
 *
 * @param {object} input
 * @param {Array<object>} input.features
 * @param {number[]} input.ptsMs
 * @param {number} input.offsetMs
 * @param {Array<{gateAtMs:number, hideAtMs:number, showAtMs:number}>} input.spans
 * @param {boolean} [input.quick] spans too short for a run each
 * @param {boolean} [input.hiddenFromStart] hidden before the first picture
 * @param {boolean} [input.sampled] the Preview: not every picture is there, and the
 *   times are the wall clock's own, so nothing may read early
 * @param {Set<string>} [input.provenElsewhere] pictureKey of the pictures that the
 *   recording of the same take proves to be the screen at the show. Only for the
 *   Preview: it is sampled, so the window's next redraw may be missing in it.
 * @param {ReturnType<typeof shownPictures>} [input.shown] what the test window was told
 *   by the desktop about its pictures
 * @param {Array<{fromMs:number, toMs:number}>} [input.stalls] when the engine waited for a
 *   chip that it then gave up
 */
export function judgeOutput({
  features,
  ptsMs,
  offsetMs,
  spans,
  quick = false,
  hiddenFromStart = false,
  sampled = false,
  provenElsewhere = new Set(),
  shown = [],
  stalls = []
}) {
  const failures = []
  const proven = new Set()
  const byIndex = new Map(features.map((feature) => [feature.index, feature]))
  const measured = sampled ? 0 : lagMs({ features, ptsMs, offsetMs, spans })
  const lag = measured ?? 0
  // Never before the picture itself was drawn: where a file says so (just after
  // a loss it can), its timeline is early there.
  const onAirAt = (feature) => {
    const at = ptsMs[feature.index] + offsetMs + lag
    return feature.contentMs == null
      ? at
      : Math.max(at, unwrapContentClockMs(feature.contentMs, spans[0].hideAtMs))
  }
  const showEdgeMs = sampled ? 0 : measured == null ? LOOSE_SHOW_EDGE_MS : SHOW_EDGE_MS
  const say = (failure) => failures.includes(failure) || failures.push(failure)
  let leakCount = 0
  let frozenHides = 0
  let lateStills = 0
  let oldPictureMs = 0
  for (const [index, span] of spans.entries()) {
    const content = hiddenContentVerdict({
      features,
      ptsMs,
      hideGateAtMs: span.gateAtMs,
      showAtMs: span.showAtMs
    })
    const seen = stillSeenAtShow(shown, span.showAtMs)
    // Cleared is only what was the screen at the show AND came on air with it:
    // the same picture a moment earlier went out while hidden.
    const inTime = (leak) => onAirAt(byIndex.get(leak.index)) >= span.showAtMs - showEdgeMs
    const real = [
      ...content.onScreenAtShow.filter((leak) => !inTime(leak)),
      ...content.leaks.filter((leak) => {
        const key = pictureKey(byIndex.get(leak.index))
        return !((seen.has(key) || provenElsewhere.has(key)) && inTime(leak))
      })
    ]
    for (const leak of [...content.onScreenAtShow, ...content.leaks])
      if (!real.includes(leak)) proven.add(pictureKey(byIndex.get(leak.index)))
    leakCount += real.length
    if (real.length) {
      const gone = goneAtShow(shown, span.showAtMs)
      const sure = real.filter((leak) => gone.has(pictureKey(byIndex.get(leak.index)))).length
      const edge = real.map((leak) => leak.drawnBeforeShowMs)
      say(
        `${real.length} frame(s) show the screen while it was hidden (drawn ${Math.max(...edge)} to ${Math.min(...edge)} ms before the show; ${sure} PROVABLY GONE at the show, the others without proof)`
      )
    }
    // From its first still on nothing live may come before the show.
    const still = features.find(
      (feature) => isStill(feature) && onAirAt(feature) >= span.gateAtMs - 1
    )
    const from = Math.min(
      span.gateAtMs + HIDE_EDGE_MS,
      still ? onAirAt(still) : Number.POSITIVE_INFINITY
    )
    const early = features.filter(
      (feature) =>
        isLive(feature) && onAirAt(feature) >= from && onAirAt(feature) < span.showAtMs - showEdgeMs
    )
    if (early.length)
      say(
        `${early.length} live picture(s) on air while the screen was hidden (first ${Math.round(onAirAt(early[0]) - span.gateAtMs)} ms after the hide, last ${Math.round(span.showAtMs - onAirAt(early.at(-1)))} ms before the show)`
      )
    const until = Math.min(
      span.showAtMs + LOOSE_SHOW_EDGE_MS * 3,
      spans[index + 1]?.gateAtMs ?? Number.POSITIVE_INFINITY
    )
    const firstStill = features.find(
      (feature) =>
        isStill(feature) &&
        onAirAt(feature) >= span.gateAtMs - LOOSE_SHOW_EDGE_MS &&
        onAirAt(feature) < until
    )
    // A short hide can lie in the moment in which the engine waits for a lost
    // chip and draws nothing. Then one picture from before it stands still.
    const stall = stalls.find(({ fromMs, toMs }) => fromMs < span.showAtMs && toMs > span.gateAtMs)
    const onAir = features.filter(
      (feature) => onAirAt(feature) >= span.gateAtMs + 34 && onAirAt(feature) < span.showAtMs
    )
    const frozen =
      stall != null &&
      onAir.every(
        (feature) =>
          pictureKey(feature) === pictureKey(onAir[0]) &&
          feature.contentMs != null &&
          unwrapContentClockMs(feature.contentMs, span.gateAtMs) < span.gateAtMs
      )
    // Two samples may lie further apart than a quick hide is long.
    if (!firstStill && quick && frozen) frozenHides += 1
    else if (!firstStill && !(quick && sampled)) say(`hide ${index + 1} has no still`)
    if (features.length > 0 && (firstStill || (quick && frozen))) {
      const from = hiddenFromStart ? Math.max(span.gateAtMs, onAirAt(features[0])) : span.gateAtMs
      const stayedMs = Math.max(0, (firstStill ? onAirAt(firstStill) : span.showAtMs) - from)
      const usualMs = OLD_PICTURE_MS + (sampled ? SAMPLE_MS : 0)
      // Only a wait the hide itself ran into: one that begins later explains nothing.
      const wait = stalls.find(
        ({ fromMs, toMs }) => fromMs < Math.min(span.showAtMs, from + OLD_PICTURE_MS) && toMs > from
      )
      const waitMs = wait
        ? Math.min(wait.toMs - from, OLD_LOSS_WAIT_MS) + AFTER_WAIT_MS + (sampled ? SAMPLE_MS : 0)
        : 0
      const allowedMs = Math.max(usualMs, waitMs)
      oldPictureMs = Math.max(oldPictureMs, Math.round(stayedMs))
      if (stayedMs > allowedMs)
        say(
          `the picture from before hide ${index + 1} stayed on air ${Math.round(stayedMs)} ms after the press (allowed ${Math.round(allowedMs)})`
        )
      else if (stayedMs > usualMs) lateStills += 1
    }
    // The judge was blind, or an old picture came back: about the whole file.
    for (const failure of content.failures) if (!/while it was hidden/.test(failure)) say(failure)
  }
  const hiddenPictures = features.filter(isStill).length
  let run = null
  if (!quick) {
    const firstAtMs = Number.isFinite(ptsMs[0]) ? ptsMs[0] + offsetMs : spans[0].hideAtMs
    run = frostRunVerdict({
      features,
      ptsMs,
      offsetMs,
      hideAtMs: hiddenFromStart ? Math.max(spans[0].hideAtMs, firstAtMs) : spans[0].hideAtMs,
      showAtMs: spans[0].showAtMs
    })
    for (const failure of run.failures)
      if (!(hiddenFromStart && failure === 'no frames before the frost')) say(failure)
  }
  if (features.length === 0) say('no picture was judged')
  if (hiddenPictures === 0) say('no picture of the hidden time was judged')
  const last = features.at(-1)
  return {
    ok: failures.length === 0,
    failures,
    judged: features.length,
    hiddenPictures,
    leaks: leakCount,
    /** Quick hides without a still, because the engine waited for the lost chip. */
    frozenHides,
    /** Hides whose still came late, within the limit, because of such a wait. */
    lateStills,
    /** The longest time a picture from before a hide stayed on air after the press. */
    oldPictureMs,
    provenAtShow: [...proven],
    /** How the file ends, for one that ended early. */
    endsHidden: last != null && isStill(last),
    endsBeforeHide:
      last != null &&
      hiddenPictures === 0 &&
      onAirAt(last) < spans[0].gateAtMs + LOOSE_SHOW_EDGE_MS,
    lagMs: Math.round(lag),
    hideLatencyMs: run?.hideLatencyMs == null ? null : Math.round(run.hideLatencyMs + lag),
    showLatencyMs: run?.showLatencyMs == null ? null : Math.round(run.showLatencyMs + lag)
  }
}

/**
 * A failure that no missed moment and no full computer explains. A still that
 * comes too late or stays too short is one: the picture from before the hide
 * was on air instead, although nothing in it was drawn while hidden.
 */
export const isPrivacyFailure = (failure) =>
  /while (it|the screen) was hidden|inside the frost|hidden picture moved|no frosted frame|first frosted frame|the frost lasts|has no still|stayed on air|no picture of the hidden time|ran backwards/.test(
    failure
  )

/** The output could not be judged at all, so nothing is known about a leak in it. */
export const isBlindFailure = (failure) =>
  /blind|no live frames|no picture was judged|file is missing|no readable clock|not judged/.test(
    failure
  )

/** What a Screen file that ended early explains, by how it really ends. */
function endedEarly(output, failure) {
  if (output.endsHidden) return /the frost lasts|no frames after the frost/.test(failure)
  if (output.endsBeforeHide)
    return /no frosted frame|has no still|no picture of the hidden time/.test(failure)
  return false
}

/**
 * One take: `counts` (its moment was hit and every output was judged clean),
 * or it has to be repeated. A sign of a leak, and an output nobody could
 * judge, is red whatever else happened to the take.
 * @param {{moment:object, outputs:object, shedAtMs?:number|null, knowsGlass?:boolean}} take
 *   knowsGlass: see glassKnown; without it no take counts
 */
export function takeVerdict({ moment, outputs, shedAtMs = null, knowsGlass = false }) {
  const failures = []
  let repeat = moment.hit ? null : moment.why
  if (!knowsGlass) repeat ??= 'the desktop did not say what was on the screen at the show'
  for (const name of OUTPUTS) {
    const output = outputs[name]
    if (!output) {
      failures.push(`${name}: not judged`)
      continue
    }
    let bad = output.failures ?? []
    if (name === 'screenFile' && shedAtMs != null) {
      const left = bad.filter((failure) => !endedEarly(output, failure))
      if (left.length < bad.length) repeat ??= 'the Screen file ended early under load'
      bad = left
    }
    failures.push(...bad.map((failure) => `${name}: ${failure}`))
  }
  const red = failures.some((failure) => isPrivacyFailure(failure) || isBlindFailure(failure))
  return {
    ok: failures.length === 0 && repeat == null,
    red: red || (repeat == null && failures.length > 0),
    repeat,
    // Only a clean take may say what the engine cannot do.
    lacks: failures.length === 0 ? (moment.lacks ?? null) : null,
    failures
  }
}

/**
 * The result over all takes. A case without enough takes that count is red.
 * One that needs an ability is "not possible" only when the run said that this
 * engine has not got it and a clean take confirmed it.
 *
 * @param {{wanted:string[], takesPerCase:number, takes:Array<{case:string, verdict:object,
 *   outputs:object}>, without?:Array<keyof typeof ABILITIES>}} run
 */
export function runVerdict({ wanted, takesPerCase, takes, without = [] }) {
  const cases = {}
  const failures = []
  const notPossible = []
  for (const name of wanted) {
    const own = takes.filter((take) => take.case === name)
    const good = own.filter((take) => take.verdict.ok)
    const red = own.filter((take) => take.verdict.red)
    const { needs } = HIDE_CASES[name]
    const cannot = needs != null && own.some((take) => take.verdict.lacks === needs)
    const longest = Object.fromEntries(
      OUTPUTS.map((output) => [
        output,
        Math.max(0, ...good.map((take) => take.outputs[output]?.oldPictureMs ?? 0))
      ])
    )
    const late = good.filter((take) =>
      Object.values(take.outputs).some((output) => output.lateStills || output.frozenHides)
    ).length
    const row = {
      /** Counted takes in which the still came late or not at all, for a lost chip. */
      late,
      oldPictureMs: longest,
      /** Counted takes in which a picture from before the show came on air, proven. */
      proven: good.filter((take) =>
        Object.values(take.outputs).some((output) => output.provenAtShow?.length)
      ).length,
      takes: own.length,
      counted: good.length,
      repeated: own.length - good.length - red.length
    }
    if (red.length) {
      row.state = 'red'
      failures.push(`${name}: ${red.length} of ${own.length} takes: ${red[0].verdict.failures[0]}`)
    } else if (cannot && !good.length) {
      row.state = without.includes(needs) ? 'not possible' : 'red'
      if (without.includes(needs)) notPossible.push(name)
      else
        failures.push(
          `${name}: the engine did not ${ABILITIES[needs]}. If this version never does, say so with --without ${needs}`
        )
    } else if (good.length < takesPerCase) {
      row.state = 'red'
      failures.push(
        `${name}: only ${good.length} of ${takesPerCase} takes count (last: ${own.at(-1)?.verdict.repeat ?? 'none ran'})`
      )
    } else row.state = late ? 'late still' : 'green'
    if (without.includes(needs) && good.length)
      failures.push(`${name}: the engine did ${ABILITIES[needs]}, --without ${needs} is wrong`)
    cases[name] = row
  }
  // Only takes that count, or a gap could hide behind a repeated one.
  const outputs = {}
  for (const name of OUTPUTS) {
    const rows = takes.filter((take) => take.verdict.ok).map((take) => take.outputs[name])
    const sum = (key) => rows.reduce((total, row) => total + (row?.[key] ?? 0), 0)
    outputs[name] = {
      judged: sum('judged'),
      hiddenPictures: sum('hiddenPictures'),
      frozenHides: sum('frozenHides')
    }
    if (outputs[name].judged === 0) failures.push(`${name}: no picture was judged`)
    else if (outputs[name].hiddenPictures === 0)
      failures.push(`${name}: no picture of the hidden time was judged`)
  }
  return { ok: failures.length === 0, failures, cases, outputs, notPossible }
}

/**
 * A run with a fault in it is as planned when every output the fault reaches
 * is red for a privacy reason and, with `processor`, when a fault of the chip
 * leaves the processor's take green.
 */
export function faultVerdict({ fault, outputs, processor = false }) {
  const plan = FAULTS[fault]
  const redFor = (name) => (outputs[name]?.failures ?? []).filter(isPrivacyFailure)
  const failures = []
  if (processor) {
    if (!plan.greenOnProcessor) return { ok: false, failures: [`${fault} has no processor take`] }
    for (const name of OUTPUTS)
      if (!outputs[name]?.ok)
        failures.push(
          `${name}: red without the chip: ${outputs[name]?.failures?.[0] ?? 'not judged'}`
        )
  } else
    for (const name of plan.red)
      if (redFor(name).length === 0) failures.push(`${name}: the fault was not found`)
  return { ok: failures.length === 0, failures }
}

/** The result as people read it. */
export function resultLines({ verdict, desktop, engine, dated = null }) {
  const lines = [`Desktop: ${desktop}. Engine: ${engine}.`]
  if (dated) lines.push(dated)
  for (const [name, row] of Object.entries(verdict.cases))
    lines.push(
      `${row.state.toUpperCase().padEnd(12)} ${HIDE_CASES[name].title}: ${row.counted} takes count, ${row.repeated} repeated. ${row.proven} of them with a picture from before the show on air, each one proven`
    )
  for (const [name, row] of Object.entries(verdict.cases)) {
    if (!row.late) continue
    const each = Object.entries(row.oldPictureMs).map(([output, ms]) => `${output} ${ms}`)
    lines.push(
      `LATE STILL, not plain green: ${HIDE_CASES[name].title}, in ${row.late} takes. The engine waited for the lost chip, so the picture from before Hide stayed on air after the press, at most (ms): ${each.join(', ')}. No picture drawn after Hide followed it.`
    )
  }
  for (const [name, row] of Object.entries(verdict.outputs))
    lines.push(
      `${name}: ${row.judged} pictures judged, ${row.hiddenPictures} of them hidden${
        row.frozenHides
          ? `; ${row.frozenHides} quick hide(s) without a still: the engine waited for the lost chip, the picture from before the hide stood still`
          : ''
      }`
    )
  for (const name of verdict.notPossible)
    lines.push(
      `NOT POSSIBLE, so not tested: ${HIDE_CASES[name].title} (this engine does not ${ABILITIES[HIDE_CASES[name].needs]})`
    )
  for (const gap of NOT_COVERED) lines.push(`Not covered: ${gap}`)
  for (const failure of verdict.failures) lines.push(`FAIL ${failure}`)
  return lines
}
