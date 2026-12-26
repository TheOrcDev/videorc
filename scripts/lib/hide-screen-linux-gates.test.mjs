import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { join } from 'node:path'
import { test } from 'node:test'

import {
  FAULTS,
  HIDE_CASES,
  JUDGED_REGION,
  NOT_COVERED,
  OUTPUTS,
  chipEvents,
  clockOffsetMs,
  engineProblem,
  faultVerdict,
  isolatedDesktopProblem,
  judgeOutput,
  momentHit,
  resultLines,
  runVerdict,
  shownPictures,
  sideAt,
  stillSeenAtShow,
  takeVerdict
} from './hide-screen-linux-gates.mjs'
import { CONTENT_CLOCK_PERIOD_MS, decodeContentClock } from './smart-scenes-gate.mjs'

const T0 = Date.parse('2026-12-26T05:00:00.000Z')
const iso = (ms) => new Date(T0 + ms).toISOString()
const window = join(import.meta.dirname, '..', 'fixtures', 'linux-hide-screen-window.py')
const hasPython = spawnSync('python3', ['--version']).status === 0

test(
  'the window draws the clock the judge reads, over a whole round of it',
  {
    skip: hasPython ? false : 'python3 is not here'
  },
  () => {
    for (const at of [T0, T0 + 8, T0 + 4096, T0 + 77_777, T0 + CONTENT_CLOCK_PERIOD_MS - 8]) {
      const run = spawnSync('python3', [window, '--print-cells', String(at)], { encoding: 'utf8' })
      assert.equal(run.status, 0, run.stderr)
      const cells = run.stdout.trim()
      assert.equal(cells.length, 17)
      const [width, height] = [320, 180]
      const frame = Buffer.alloc(width * height * 3, 60)
      for (let y = 0; y < height; y += 1)
        for (let x = 0; x < width; x += 1) {
          const cell = Math.floor(((x / width - 0.45) / 0.52) * 17)
          if (y / height < 0.03 || y / height > 0.1 || cell < 0 || cell > 16) continue
          frame.fill(cells[cell] === '1' ? 255 : 0, (y * width + x) * 3, (y * width + x) * 3 + 3)
        }
      assert.equal(
        decodeContentClock(frame, width, height),
        Math.floor((at % CONTENT_CLOCK_PERIOD_MS) / 8) * 8
      )
    }
  }
)

test('the window and the judge mean the same part of the picture', async () => {
  const { readFileSync } = await import('node:fs')
  assert.match(readFileSync(window, 'utf8'), new RegExp(`^REGION = ${JUDGED_REGION}$`, 'm'))
})

const lab = {
  platform: 'linux',
  env: { VIDEORC_HIDE_SCREEN_LAB: '1', XDG_RUNTIME_DIR: '/lab/rt', WAYLAND_DISPLAY: 'wayland-0' },
  runUser: false,
  interfaces: ['lo'],
  devices: []
}

test('it runs only where no real screen, session, network or device is in reach', () => {
  assert.equal(isolatedDesktopProblem(lab), null)
  assert.match(isolatedDesktopProblem({ ...lab, platform: 'darwin' }), /Linux/)
  assert.match(isolatedDesktopProblem({ ...lab, env: {} }), /VIDEORC_HIDE_SCREEN_LAB/)
  assert.match(isolatedDesktopProblem({ ...lab, runUser: true }), /run\/user/)
  assert.match(
    isolatedDesktopProblem({ ...lab, env: { ...lab.env, XDG_RUNTIME_DIR: '/run/user/1000' } }),
    /run\/user/
  )
  assert.match(isolatedDesktopProblem({ ...lab, interfaces: ['lo', 'enp5s0'] }), /enp5s0/)
  assert.match(isolatedDesktopProblem({ ...lab, devices: ['/dev/video0'] }), /video0/)
})

test('the engine with faults is never taken for a real one, nor the other way round', () => {
  assert.equal(engineProblem({ hasFaults: false, fault: null }), null)
  assert.equal(engineProblem({ hasFaults: true, fault: 'pass-while-hidden' }), null)
  assert.match(engineProblem({ hasFaults: true, fault: null }), /never use it/)
  assert.match(engineProblem({ hasFaults: false, fault: 'pass-while-hidden' }), /no faults/)
  assert.match(engineProblem({ hasFaults: true, fault: 'typo' }), /unknown fault/)
})

const onLine = (ms, slowest = 9) =>
  `\u001b[2m${iso(ms)}\u001b[0m \u001b[32m INFO\u001b[0m videorc_backend::compositor::linux_gl_slot: Linux compositor using hardware EGL/GLES after_ms=900 practice_pictures=4 slowest_ms=${slowest} processor_ms=100 processor_assumed=false`
const leftLine = (ms, waited = 500) =>
  `${iso(ms)}  WARN videorc_backend::compositor::linux_gl_slot: Linux compositor left the graphics chip limit="picture" waited_ms=${waited} pictures=96 on_for_s=3.2 next_try_s=10 detail="none"`
const backLine = (ms) =>
  `${iso(ms)}  INFO videorc_backend::compositor::linux_gl_slot: Linux compositor is back on the graphics chip after 10.1 s (try 1)`

test('the log says who drew', () => {
  const events = chipEvents(
    ['noise', onLine(1000), leftLine(5000), backLine(15_100), 'Linux compositor left'].join('\n')
  )
  assert.deepEqual(
    events.map((event) => event.kind),
    ['on', 'left', 'back']
  )
  assert.deepEqual(events[0], {
    kind: 'on',
    atMs: T0 + 1000,
    afterMs: 900,
    practice: 4,
    slowestMs: 9
  })
  assert.equal(events[1].waitedMs, 500)
  assert.deepEqual(
    [500, 2000, 6000, 16_000].map((ms) => sideAt(events, T0 + ms)),
    ['processor', 'chip', 'processor', 'chip']
  )
})

const take = (log, hide, show, until = 40_000) => ({
  events: chipEvents(log.join('\n')),
  spans: [{ hideAtMs: T0 + hide, showAtMs: T0 + show }],
  untilMs: T0 + until
})

test('a take counts only when the log shows its moment', () => {
  const calm = [onLine(1000)]
  const lost = [onLine(1000), leftLine(5000)]
  const both = [...lost, backLine(15_100)]
  const hit = (name, ...args) => momentHit(name, take(...args)).hit
  assert.equal(hit('chip', calm, 3000, 7000), true)
  assert.equal(hit('chip', calm, 500, 7000), false)
  assert.equal(hit('chip', lost, 3000, 7000), false)
  // Lost before the hide, right after the show, and long after it.
  assert.equal(hit('chip', [onLine(1000), leftLine(2500)], 3000, 7000), false)
  assert.equal(hit('chip', [onLine(1000), leftLine(8900)], 3000, 7000), false)
  assert.equal(hit('chip', [onLine(1000), leftLine(9100)], 3000, 7000), true)
  assert.equal(hit('processor', [], 3000, 7000), true)
  assert.equal(hit('processor', calm, 3000, 7000), false)
  assert.equal(hit('lost-while-hidden', lost, 3000, 9000), true)
  assert.equal(hit('lost-while-hidden', lost, 6000, 9000), false)
  assert.equal(hit('lost-at-hide', lost, 4600, 9000), true)
  assert.equal(hit('lost-at-hide', lost, 4400, 9000), false)
  assert.equal(hit('lost-at-hide', lost, 5100, 9000), false)
  assert.equal(hit('lost-at-show', lost, 2000, 4800), true)
  assert.equal(hit('lost-at-show', lost, 2000, 5200), false)
  assert.equal(hit('lost-and-back', both, 3000, 18_000), true)
  assert.equal(hit('lost-and-back', both, 3000, 15_000), false)
  assert.equal(hit('back-at-show', both, 3000, 15_000), true)
  assert.equal(hit('back-at-show', both, 3000, 14_000), false)
  assert.equal(hit('lost-at-hide', [...lost, leftLine(20_000)], 4700, 9000), false)
  // Without the chip nothing about it counts.
  for (const name of Object.keys(HIDE_CASES))
    if (name !== 'processor') assert.equal(hit(name, [], 3000, 7000), false, name)
})

test('a practice picture counts only while it was held', () => {
  // Asked at 100 ms (1000 - 900), held for 700 ms.
  const held = [onLine(1000, 702)]
  const hit = (name, ...args) => momentHit(name, take(...args)).hit
  assert.equal(hit('practice-at-hide', held, 600, 5000), true)
  assert.equal(hit('practice-at-hide', held, 200, 5000), false)
  assert.equal(hit('practice-at-hide', held, 900, 5000), false)
  assert.equal(hit('practice-at-show', held, -2000, 600), true)
  assert.equal(hit('practice-at-show', held, -2000, 2000), false)
  assert.equal(hit('practice-at-hide', [onLine(1000, 9)], 600, 5000), false)
})

test('an engine that stays on the processor after a loss is named, not passed', () => {
  const lost = [onLine(1000), leftLine(5000)]
  const long = momentHit('lost-and-back', take(lost, 3000, 21_000, 24_000))
  assert.deepEqual([long.hit, long.noReturn], [false, true])
  const short = momentHit('lost-and-back', take(lost, 3000, 9000, 12_000))
  assert.deepEqual([short.hit, short.noReturn], [false, undefined])
})

// 30 pictures a second: live with the clock, the still while hidden.
const FROST = { sharp: 0, contentMs: null, tick: null, centre: 'other' }
function pictures({ hide = 3000, show = 7000, until = 10_000, change = () => null } = {}) {
  const features = []
  const ptsMs = []
  for (let index = 0; index * (100 / 3) < until; index += 1) {
    const at = index * (100 / 3)
    const hidden = at >= hide && at < show
    const drawn = Math.floor((T0 + at - 20) / 8) * 8
    const live = {
      sharp: 0.01,
      centre: 'red',
      repeated: false,
      contentMs: drawn % CONTENT_CLOCK_PERIOD_MS,
      tick: index % 12
    }
    const plain = hidden ? { ...FROST, repeated: at - hide > 33 } : live
    features.push({ index, ...(change({ at, index, hidden, live }) ?? plain) })
    ptsMs.push(at)
  }
  const span = { gateAtMs: T0 + hide, hideAtMs: T0 + hide, showAtMs: T0 + show }
  return { features, ptsMs, offsetMs: clockOffsetMs(features, ptsMs, T0), spans: [span] }
}

const before = {
  contentMs: (Math.floor((T0 + 2900) / 8) * 8) % CONTENT_CLOCK_PERIOD_MS,
  tick: 3,
  repeated: true
}

test('a clean output is green and says how much was judged', () => {
  const verdict = judgeOutput(pictures())
  assert.deepEqual(verdict.failures, [])
  assert.deepEqual([verdict.ok, verdict.judged, verdict.hiddenPictures], [true, 300, 120])
  assert.ok(Math.abs(pictures().offsetMs - T0) < 40)
})

test('one picture drawn while hidden is red, in the middle and at both edges', () => {
  for (const when of [3100, 5000, 6900]) {
    const verdict = judgeOutput(
      pictures({ change: ({ at, live }) => (Math.abs(at - when) < 17 ? live : null) })
    )
    assert.equal(verdict.ok, false, `at ${when}`)
    assert.ok(verdict.leaks >= 1, `at ${when}`)
  }
})

test('the picture from before the hide that stays on air is a leak, in any take', () => {
  const late = judgeOutput(
    pictures({
      change: ({ at, live }) => (at >= 3000 && at < 6800 ? { ...live, ...before } : null)
    })
  )
  assert.equal(late.leaks, 0, 'nothing in it was drawn while hidden')
  assert.match(late.failures.join(), /first frosted frame/)
  const missed = { hit: false, why: 'the chip was lost to something else' }
  const verdict = takeVerdict({ moment: missed, outputs: { ...all(), recording: late } })
  assert.equal(verdict.red, true)
  assert.equal(faultVerdict({ fault: 'pass-while-hidden', outputs: all(late) }).ok, true)
  // The Screen file that ended early inside the hidden time is no leak.
  const short = { ...good, ok: false, failures: ['the frost lasts 900 ms in the file, …'] }
  const shed = takeVerdict({
    moment: hitMoment,
    outputs: { ...all(), screenFile: short },
    shedAtMs: T0
  })
  assert.equal(shed.red, false)
  const inFull = takeVerdict({ moment: hitMoment, outputs: { ...all(), screenFile: short } })
  assert.equal(inFull.red, true)
})

test('the kept picture put back at the show is red', () => {
  const kept = Math.floor((T0 + 6000) / 8) * 8
  const verdict = judgeOutput(
    pictures({
      change: ({ at, live }) =>
        at >= 7000 && at < 7100
          ? { ...live, tick: 3, contentMs: kept % CONTENT_CLOCK_PERIOD_MS }
          : null
    })
  )
  assert.match(verdict.failures.join(), /while it was hidden/)
})

test('a sampled picture is cleared only by the same picture, proven in the recording', () => {
  // Drawn 43 ms before the show and still on the glass at it.
  const drawn = Math.floor((T0 + 6957) / 8) * 8
  const last = { contentMs: drawn % CONTENT_CLOCK_PERIOD_MS, tick: 5 }
  const shown = pictures({
    change: ({ at, index, live }) => {
      if (at >= 7000 && at < 7030) return { ...live, ...last }
      return at >= 7030 ? { ...live, tick: (index - 211 + 6) % 12 } : null
    }
  })
  const recording = judgeOutput(shown)
  assert.deepEqual(recording.failures, [])
  assert.deepEqual(recording.provenAtShow, [`${last.contentMs}/5`])
  const kept = shown.features.filter((f) => f.index < 211 || f.index > 213)
  const sampled = { ...shown, features: kept }
  assert.match(judgeOutput(sampled).failures.join(), /while it was hidden/)
  const provenElsewhere = new Set(recording.provenAtShow)
  assert.deepEqual(judgeOutput({ ...sampled, provenElsewhere }).failures, [])
  // Another picture proves nothing about this one.
  const other = new Set([`${last.contentMs + 8}/5`, 'unreadable'])
  assert.match(judgeOutput({ ...sampled, provenElsewhere: other }).failures.join(), /hidden/)
})

test('the desktop says which picture was on the glass at the show', () => {
  const line = (drawn, place, seen) =>
    `shown drawn_ms=${T0 + drawn} place=${place} at_ms=${T0 + seen}.5`
  const key = (drawn, tick) =>
    `${(Math.floor((T0 + drawn) / 8) * 8) % CONTENT_CLOCK_PERIOD_MS}/${tick}`
  const at = (...lines) => [
    ...stillSeenAtShow(shownPictures(['ready x', ...lines].join('\n')), T0 + 7000)
  ]
  // Its successor was drawn before the show too, but seen only after it.
  assert.deepEqual(at(line(6931, 10, 6950), line(6995, 11, 7012), line(7030, 0, 7045)), [
    key(6931, 10),
    key(6995, 11)
  ])
  // The successor was seen before the show: that picture was gone.
  assert.deepEqual(at(line(6900, 9, 6920), line(6931, 10, 6990)), [])
  // A picture is missing between them, or nothing was said about the next one.
  assert.deepEqual(at(line(6931, 10, 6950), line(6995, 0, 7012)), [])
  assert.deepEqual(at(line(6931, 10, 6950)), [])
})

test('a picture that was gone at the show stays a leak, whatever the window says', () => {
  const kept = Math.floor((T0 + 6900) / 8) * 8
  const leak = pictures({
    change: ({ at, live }) =>
      at >= 7000 && at < 7030
        ? { ...live, tick: 3, contentMs: kept % CONTENT_CLOCK_PERIOD_MS }
        : null
  })
  const said = (seen) => [
    { drawnMs: kept, tick: 3, seenMs: kept + 15 },
    { drawnMs: kept + 60, tick: 4, seenMs: T0 + seen }
  ]
  assert.match(
    judgeOutput({ ...leak, shown: said(6990) }).failures.join(),
    /1 of 1 .* PROVABLY GONE/
  )
  assert.match(judgeOutput(leak).failures.join(), /0 of 1 .* PROVABLY GONE/)
  assert.deepEqual(judgeOutput({ ...leak, shown: said(7010) }).failures, [])
})

test('an old picture from before the hide that stays is red', () => {
  const old = pictures().features[80]
  const whole = judgeOutput(
    pictures({ change: ({ hidden }) => (hidden ? { ...old, repeated: true } : null) })
  )
  assert.match(whole.failures.join(), /no frosted frame/)
  const half = judgeOutput(
    pictures({ change: ({ at }) => (at > 4000 && at < 4500 ? { ...old, repeated: false } : null) })
  )
  assert.match(half.failures.join(), /inside the frost/)
})

test('nothing judged is red, for files and for Preview samples', () => {
  const none = judgeOutput({ ...pictures(), features: [], ptsMs: [] })
  assert.match(none.failures.join(), /no picture was judged/)
  const noHidden = judgeOutput({
    ...pictures({ change: ({ live }) => live }),
    quick: true
  })
  assert.match(noHidden.failures.join(), /no picture of the hidden time/)
})

test('hidden from the start needs no pictures before it, and still finds a leak', () => {
  const clean = { ...pictures({ hide: 0, show: 3000 }), hiddenFromStart: true }
  assert.deepEqual(judgeOutput(clean).failures, [])
  assert.match(
    judgeOutput({ ...clean, hiddenFromStart: false }).failures.join(),
    /no frames before/
  )
  const leak = pictures({
    hide: 0,
    show: 3000,
    change: ({ at, live }) => (Math.abs(at - 1500) < 17 ? live : null)
  })
  assert.equal(judgeOutput({ ...leak, hiddenFromStart: true }).ok, false)
})

test('quick presses are judged span by span', () => {
  const spans = [0, 1, 2].map((n) => ({
    gateAtMs: T0 + 3000 + n * 600,
    hideAtMs: T0 + 3000 + n * 600,
    showAtMs: T0 + 3300 + n * 600
  }))
  const hiddenAt = (at) => spans.some((s) => T0 + at >= s.hideAtMs && T0 + at < s.showAtMs)
  const make = (leakAt) =>
    pictures({
      hide: 99_999,
      show: 99_999,
      change: ({ at, live }) =>
        hiddenAt(at) && !(Math.abs(at - leakAt) < 17) ? { ...FROST, repeated: true } : live
    })
  assert.deepEqual(judgeOutput({ ...make(-1), spans, quick: true }).failures, [])
  assert.equal(judgeOutput({ ...make(4350), spans, quick: true }).ok, false)
})

const good = { ok: true, failures: [], judged: 300, hiddenPictures: 120 }
const all = (row = good) => Object.fromEntries(OUTPUTS.map((name) => [name, row]))
const hitMoment = { hit: true, why: 'hit' }

test('a leak is red even when the take missed its moment', () => {
  const leak = {
    ...good,
    ok: false,
    failures: ['1 frame(s) show the screen while it was hidden (…)']
  }
  const missed = { hit: false, why: 'the chip was lost to something else' }
  const verdict = takeVerdict({ moment: missed, outputs: { ...all(), clip: leak } })
  assert.deepEqual([verdict.ok, verdict.red], [false, true])
  const only = takeVerdict({ moment: missed, outputs: all() })
  assert.deepEqual([only.ok, only.red, only.repeat], [false, false, missed.why])
})

test('a Screen file that ended early is repeated, a missing output is red', () => {
  const short = { ...good, ok: false, failures: ['no frames after the frost'] }
  const shed = takeVerdict({
    moment: hitMoment,
    outputs: { ...all(), screenFile: short },
    shedAtMs: T0
  })
  assert.deepEqual([shed.ok, shed.red], [false, false])
  const { preview: _gone, ...missing } = all()
  assert.equal(takeVerdict({ moment: hitMoment, outputs: missing }).red, true)
})

const made = (name, over = {}) => ({
  case: name,
  outputs: all(),
  verdict: { ok: true, red: false, repeat: null, noReturn: false, failures: [], ...over }
})

test('the result is green only with enough takes that count', () => {
  const takes = [made('chip'), made('chip')]
  const run = (extra) => runVerdict({ wanted: ['chip'], takesPerCase: 2, takes, ...extra })
  assert.equal(run().ok, true)
  assert.deepEqual(run().outputs.preview, { judged: 600, hiddenPictures: 240 })
  assert.equal(run({ takesPerCase: 3 }).ok, false)
  assert.equal(run({ takes: [] }).ok, false)
  assert.equal(run({ wanted: ['chip', 'lost-at-hide'] }).cases['lost-at-hide'].state, 'red')
})

test('an output with nothing judged turns the whole result red', () => {
  const empty = made('chip')
  empty.outputs = { ...all(), preview: { ...good, judged: 0, hiddenPictures: 0 } }
  const verdict = runVerdict({ wanted: ['chip'], takesPerCase: 1, takes: [empty] })
  assert.match(verdict.failures.join(), /preview: no picture was judged/)
})

test('no way back to the chip is said out loud, and only when it is true', () => {
  const noReturn = made('lost-and-back', { ok: false, noReturn: true, repeat: 'did not go back' })
  const run = (takes, chipDoesNotReturn) =>
    runVerdict({
      wanted: ['chip', 'lost-and-back'],
      takesPerCase: 1,
      takes: [made('chip'), ...takes],
      chipDoesNotReturn
    })
  assert.equal(run([noReturn], false).ok, false)
  const said = run([noReturn], true)
  assert.deepEqual([said.ok, said.cases['lost-and-back'].state], [true, 'not possible'])
  assert.match(
    resultLines({ verdict: said, desktop: 'KDE', engine: 'main' }).join('\n'),
    /NOT POSSIBLE, so not tested: the chip is lost and comes back while hidden/
  )
  // It said so, but the engine did come back, or never showed that it doesn't.
  assert.equal(run([made('lost-and-back')], true).ok, false)
  assert.equal(run([], true).ok, false)
})

test('every result names what it does not cover', () => {
  const verdict = runVerdict({ wanted: ['chip'], takesPerCase: 1, takes: [made('chip')] })
  const text = resultLines({ verdict, desktop: 'KDE', engine: 'main' }).join('\n')
  for (const gap of NOT_COVERED) assert.ok(text.includes(`Not covered: ${gap}`))
  assert.match(text, /clip: 300 pictures judged, 120 of them hidden/)
})

test('a fault put in on purpose has to be found in every output it reaches', () => {
  const leak = { ...good, ok: false, failures: ['2 live frame(s) inside the frost (…)'] }
  assert.equal(faultVerdict({ fault: 'pass-while-hidden', outputs: all(leak) }).ok, true)
  assert.equal(
    faultVerdict({ fault: 'pass-while-hidden', outputs: { ...all(leak), clip: good } }).ok,
    false
  )
  // Red for another reason is not "found".
  const other = { ...good, ok: false, failures: ['no frames after the frost'] }
  assert.equal(faultVerdict({ fault: 'pass-while-hidden', outputs: all(other) }).ok, false)
  // The Screen file never comes from the chip.
  const chipOnly = { ...all(leak), screenFile: good }
  assert.equal(faultVerdict({ fault: 'chip-passes-while-hidden', outputs: chipOnly }).ok, true)
  const processor = { fault: 'chip-passes-while-hidden', processor: true }
  assert.equal(faultVerdict({ ...processor, outputs: all() }).ok, true)
  assert.equal(faultVerdict({ ...processor, outputs: chipOnly }).ok, false)
  for (const plan of Object.values(FAULTS)) assert.ok(plan.case in HIDE_CASES)
})
