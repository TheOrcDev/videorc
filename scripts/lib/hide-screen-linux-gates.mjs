// Pure gates for the Linux Hide screen check (plan 210 D8), with the drawing
// changing between the processor and the graphics chip. The picture rules are
// the macOS smoke's own (smart-scenes-gate.mjs); this file adds what is
// Linux's: where the check may run, which moment a take really hit, how many
// pictures were judged, and a result that never turns a gap into green.

import {
  CONTENT_CLOCK,
  CONTENT_CLOCK_PERIOD_MS,
  REDRAW_TICKS,
  SHARP_HIDDEN_MAX,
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

/**
 * Every case, and what the chip has to do in it. `needsReturn`: it is only
 * possible where the engine goes back to the chip after a loss.
 */
export const HIDE_CASES = Object.freeze({
  chip: { title: 'the chip draws at the hide, in between and at the show' },
  'lost-and-back': { title: 'the chip is lost and comes back while hidden', needsReturn: true },
  'lost-while-hidden': { title: 'the chip is lost while hidden' },
  'lost-at-hide': { title: 'the chip is lost at the hide' },
  'lost-at-show': { title: 'the chip is lost at the show' },
  'back-at-show': { title: 'the chip comes back at the show', needsReturn: true },
  'practice-at-hide': { title: 'a practice picture is under way at the hide' },
  'practice-at-show': {
    title: 'a practice picture is under way at the show',
    hiddenFromStart: true
  },
  toggles: { title: 'many quick hides and shows across a loss', quick: true },
  processor: { title: 'the processor draws all the time (comparison)' }
})

/** The picture a loss is about is given up this long after it was handed over. */
export const LOSS_WAIT_MS = 250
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
    else if (line.includes('Linux compositor is back on the graphics chip'))
      found.push({ kind: 'back', atMs: at })
    else if (line.includes('the processor is quicker for this scene'))
      found.push({ kind: 'quicker', atMs: at })
    else if (line.includes('Linux compositor using multicore CPU fallback'))
      found.push({ kind: 'never', atMs: at })
  }
  return found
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
 *   untilMs:number}} take
 * @returns {{hit:boolean, why:string, noReturn?:boolean}}
 */
export function momentHit(name, { events, spans, untilMs }) {
  const { hideAtMs } = spans[0]
  const { showAtMs } = spans.at(-1)
  const on = events.find((event) => event.kind === 'on')
  const left = events.filter((event) => event.kind === 'left')
  const back = events.find((event) => event.kind === 'back')
  const no = (why) => ({ hit: false, why })
  const yes = (why) => ({ hit: true, why })
  if (name === 'processor')
    return on || back ? no('the chip drew') : yes('the processor drew every picture')
  if (!on) return no('the chip never drew')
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
  if (name === 'chip')
    return left.some((loss) => loss.atMs - (loss.waitedMs ?? 0) < showAtMs + AFTER_SHOW_MS)
      ? no('the chip was lost to something else')
      : sideAt(events, hideAtMs) === 'chip'
        ? yes('the chip drew every picture around both presses')
        : no('the chip did not draw yet at the hide')
  if (left.length !== 1) return no(`the chip was lost ${left.length} times, once was wanted`)
  if (on.atMs > hideAtMs) return no('the chip did not draw yet at the hide')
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
    return during(showAtMs) ? yes(offset(showAtMs)) : no(`show ${offset(showAtMs)}`)
  if (name === 'toggles')
    return spans.length >= 6 && hideAtMs < handedOver && showAtMs > loss.atMs
      ? yes(`${spans.length} times, the loss among them`)
      : no('the loss was not among the presses')
  // What is left needs the way back.
  if (hideAtMs >= handedOver) return no('hidden only after the loss')
  if (!back)
    return untilMs - loss.atMs >= RETURN_WAIT_MS
      ? { hit: false, noReturn: true, why: 'the engine did not go back to the chip' }
      : no('the take ended before the chip could come back')
  if (name === 'lost-and-back')
    return back.atMs < showAtMs ? yes('lost and back while hidden') : no('back only after the show')
  const edge = Math.round(back.atMs - showAtMs)
  return Math.abs(edge) <= BACK_EDGE_MS
    ? yes(`back ${edge} ms from the show`)
    : no(`back ${edge} ms from the show, more than ${BACK_EDGE_MS}`)
}

/**
 * Lines a file up with the wall clock by the draw times in its own pictures:
 * the middle of all of them. Coarse on purpose (a capture's latency is in it);
 * whether a picture is a leak is never decided by it.
 * @returns {number|null} wall = pts + offset
 */
export function clockOffsetMs(features, ptsMs, nearMs) {
  const offsets = features
    .filter((feature) => feature.contentMs != null && Number.isFinite(ptsMs[feature.index]))
    .map((feature) => unwrapContentClockMs(feature.contentMs, nearMs) - ptsMs[feature.index])
    .sort((a, b) => a - b)
  return offsets.length ? offsets[Math.floor(offsets.length / 2)] : null
}

/** The test window's lines about its pictures: when drawn, which place, when seen. */
export function shownPictures(output) {
  return [...String(output).matchAll(/^shown drawn_ms=(\d+) place=(\d+) at_ms=([\d.]+)$/gm)].map(
    ([, drawn, place, at]) => ({
      drawnMs: Number(drawn),
      tick: Number(place),
      seenMs: Number(at)
    })
  )
}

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
    if (next.tick !== (picture.tick + 1) % REDRAW_TICKS) continue
    const contentMs =
      Math.floor((picture.drawnMs % CONTENT_CLOCK_PERIOD_MS) / CONTENT_CLOCK.stepMs) *
      CONTENT_CLOCK.stepMs
    found.add(pictureKey({ contentMs, tick: picture.tick }))
  }
  return found
}

/**
 * The pictures that provably were gone at the show: the desktop showed the
 * window's next one before it. A leak without any doubt; every other picture
 * from before the show that is not cleared is one without proof.
 */
export function goneAtShow(shown, showAtMs) {
  const found = new Set()
  for (const [at, picture] of shown.entries()) {
    if (picture.drawnMs >= showAtMs || !(shown[at + 1]?.seenMs < showAtMs)) continue
    const contentMs =
      Math.floor((picture.drawnMs % CONTENT_CLOCK_PERIOD_MS) / CONTENT_CLOCK.stepMs) *
      CONTENT_CLOCK.stepMs
    found.add(pictureKey({ contentMs, tick: picture.tick }))
  }
  return found
}

/** One drawn picture of the test window: its draw time and its redraw place. */
export const pictureKey = (feature) =>
  feature?.contentMs == null || feature.tick == null
    ? 'unreadable'
    : `${feature.contentMs}/${feature.tick}`

/**
 * One output of one take. Red for a picture drawn while hidden, for a live
 * picture inside the hidden run, for a picture that moves there, and for an
 * output in which nothing could be judged.
 *
 * @param {object} input
 * @param {Array<object>} input.features
 * @param {number[]} input.ptsMs
 * @param {number} input.offsetMs
 * @param {Array<{gateAtMs:number, hideAtMs:number, showAtMs:number}>} input.spans
 * @param {boolean} [input.quick] spans too short for a run each
 * @param {boolean} [input.hiddenFromStart] hidden before the first picture
 * @param {Set<string>} [input.provenElsewhere] pictureKey of the pictures that the
 *   recording of the same take proves to be the screen at the show. Only for the
 *   Preview: it is sampled, so the window's next redraw may be missing in it.
 * @param {ReturnType<typeof shownPictures>} [input.shown] what the test window was told
 *   by the desktop about its pictures
 */
export function judgeOutput({
  features,
  ptsMs,
  offsetMs,
  spans,
  quick = false,
  hiddenFromStart = false,
  provenElsewhere = new Set(),
  shown = []
}) {
  const failures = []
  const leaks = []
  const proven = new Set()
  const byIndex = new Map(features.map((feature) => [feature.index, feature]))
  for (const [index, span] of spans.entries()) {
    const content = hiddenContentVerdict({
      features,
      ptsMs,
      hideGateAtMs: span.gateAtMs,
      showAtMs: span.showAtMs
    })
    for (const { index: at } of content.onScreenAtShow) proven.add(pictureKey(byIndex.get(at)))
    const seen = stillSeenAtShow(shown, span.showAtMs)
    const real = content.leaks.filter((leak) => {
      const key = pictureKey(byIndex.get(leak.index))
      if (seen.has(key)) proven.add(key)
      return !seen.has(key) && !provenElsewhere.has(key)
    })
    leaks.push(...real)
    const gone = goneAtShow(shown, span.showAtMs)
    const provenGone = real.filter((leak) => gone.has(pictureKey(byIndex.get(leak.index))))
    if (real.length)
      failures.push(
        `${provenGone.length} of ${real.length} pictures drawn while it was hidden were PROVABLY GONE at the show, the others have no proof either way`
      )
    // Said once, not once for every span.
    for (const failure of content.failures) {
      if (/while it was hidden/.test(failure) && real.length === 0) continue
      if (!failures.includes(failure) && (index === 0 || /while it was hidden/.test(failure)))
        failures.push(failure)
    }
  }
  const hiddenPictures = features.filter(
    (feature) => feature.sharp <= SHARP_HIDDEN_MAX && feature.centre !== 'white'
  ).length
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
    failures.push(
      ...run.failures.filter(
        (failure) => !(hiddenFromStart && failure === 'no frames before the frost')
      )
    )
  }
  if (features.length === 0) failures.push('no picture was judged')
  if (hiddenPictures === 0) failures.push('no picture of the hidden time was judged')
  return {
    ok: failures.length === 0,
    failures,
    judged: features.length,
    hiddenPictures,
    leaks: leaks.length,
    provenAtShow: [...proven],
    hideLatencyMs: run?.hideLatencyMs ?? null,
    showLatencyMs: run?.showLatencyMs ?? null
  }
}

/**
 * A failure that no missed moment and no full computer explains. A still that
 * comes too late or stays too short is one: the picture from before the hide
 * was on air instead, although nothing in it was drawn while hidden.
 */
export const isPrivacyFailure = (failure) =>
  /while it was hidden|inside the frost|hidden picture moved|no frosted frame|first frosted frame|the frost lasts/.test(
    failure
  )

/**
 * One take: `counts` (its moment was hit and every output could be judged),
 * or it has to be repeated. A privacy failure is red either way.
 */
export function takeVerdict({ moment, outputs, shedAtMs = null }) {
  const failures = []
  let repeat = moment.hit ? null : moment.why
  for (const name of OUTPUTS) {
    const output = outputs[name]
    if (!output) {
      failures.push(`${name}: not judged`)
      continue
    }
    const bad = output.failures ?? []
    // A file that ended early has a short still. That alone says nothing.
    const leaky = bad.some(
      (failure) => isPrivacyFailure(failure) && !/the frost lasts/.test(failure)
    )
    if (name === 'screenFile' && shedAtMs != null && !leaky) {
      repeat ??= 'the Screen file ended early under load'
      continue
    }
    failures.push(...bad.map((failure) => `${name}: ${failure}`))
  }
  const red = failures.some((failure) => isPrivacyFailure(failure))
  return {
    ok: failures.length === 0 && repeat == null,
    red: red || (repeat == null && failures.length > 0),
    repeat,
    noReturn: moment.noReturn === true,
    failures
  }
}

/**
 * The result over all takes. A case without enough takes that count is red.
 * One that needs the way back to the chip is "not possible" only when the run
 * said that this engine has none and every take confirmed it.
 *
 * @param {{wanted:string[], takesPerCase:number, takes:Array<{case:string, verdict:object,
 *   outputs:object}>, chipDoesNotReturn?:boolean}} run
 */
export function runVerdict({ wanted, takesPerCase, takes, chipDoesNotReturn = false }) {
  const cases = {}
  const failures = []
  const notPossible = []
  for (const name of wanted) {
    const own = takes.filter((take) => take.case === name)
    const good = own.filter((take) => take.verdict.ok)
    const red = own.filter((take) => take.verdict.red)
    const noReturn = own.filter((take) => take.verdict.noReturn)
    const row = {
      takes: own.length,
      counted: good.length,
      repeated: own.length - good.length - red.length
    }
    if (red.length) {
      row.state = 'red'
      failures.push(`${name}: ${red.length} of ${own.length} takes: ${red[0].verdict.failures[0]}`)
    } else if (HIDE_CASES[name].needsReturn && noReturn.length && !good.length) {
      row.state = chipDoesNotReturn ? 'not possible' : 'red'
      if (chipDoesNotReturn) notPossible.push(name)
      else
        failures.push(
          `${name}: the engine did not go back to the chip. If this version never does, say so with --chip-does-not-return`
        )
    } else if (good.length < takesPerCase) {
      row.state = 'red'
      failures.push(
        `${name}: only ${good.length} of ${takesPerCase} takes count (last: ${own.at(-1)?.verdict.repeat ?? 'none ran'})`
      )
    } else row.state = 'green'
    if (chipDoesNotReturn && HIDE_CASES[name].needsReturn && good.length)
      failures.push(`${name}: the engine did go back to the chip, --chip-does-not-return is wrong`)
    cases[name] = row
  }
  // Only takes that count, or a gap could hide behind a repeated one.
  const outputs = {}
  for (const name of OUTPUTS) {
    const rows = takes.filter((take) => take.verdict.ok).map((take) => take.outputs[name])
    const sum = (key) => rows.reduce((total, row) => total + (row?.[key] ?? 0), 0)
    outputs[name] = { judged: sum('judged'), hiddenPictures: sum('hiddenPictures') }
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
      `${row.state.toUpperCase().padEnd(12)} ${HIDE_CASES[name].title}: ${row.counted} takes count, ${row.repeated} repeated`
    )
  for (const [name, row] of Object.entries(verdict.outputs))
    lines.push(`${name}: ${row.judged} pictures judged, ${row.hiddenPictures} of them hidden`)
  for (const name of verdict.notPossible)
    lines.push(
      `NOT POSSIBLE, so not tested: ${HIDE_CASES[name].title} (this engine stays on the processor after a loss)`
    )
  for (const gap of NOT_COVERED) lines.push(`Not covered: ${gap}`)
  for (const failure of verdict.failures) lines.push(`FAIL ${failure}`)
  return lines
}
