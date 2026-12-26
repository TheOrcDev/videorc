import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { test } from 'node:test'
import { setTimeout as sleep } from 'node:timers/promises'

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
  glassKnown,
  isolatedDesktopProblem,
  judgeOutput,
  lagMs,
  momentHit,
  resultLines,
  runVerdict,
  screenFileEndedAt,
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
const starter = join(import.meta.dirname, '..', 'fixtures', 'linux-pause-thread.py')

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
const quickerLine = (ms) =>
  `${iso(ms)}  INFO videorc_backend::compositor::linux_gl_slot: Linux compositor: the graphics chip answers again after 9.0 s; the processor is quicker for this scene`

// With nothing but the chip's own line the processor drew nothing.
const take = (log, hide, show, until = 40_000, processorPictures = log.length === 1 ? 0 : 30) => ({
  events: chipEvents(log.join('\n')),
  spans: [{ hideAtMs: T0 + hide, showAtMs: T0 + show }],
  untilMs: T0 + until,
  processorPictures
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
  assert.equal(hit('chip', [onLine(1000), leftLine(9100)], 3000, 7000, 9000, 0), true)
  // The engine can leave the chip without a word, or with another line.
  const quiet = (processorPictures) =>
    momentHit('chip', { ...take(calm, 3000, 7000), processorPictures }).hit
  assert.deepEqual([quiet(0), quiet(3), quiet(null)], [true, false, false])
  assert.equal(hit('chip', [...calm, quickerLine(5000)], 3000, 7000), false)
  assert.equal(hit('lost-while-hidden', [onLine(1000), leftLine(2000)], 3000, 9000), false)
  // Hidden only after the chip had stopped answering: that is no loss at the show.
  assert.equal(hit('lost-at-show', lost, 4700, 4900), false)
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

const oldOn = (ms) =>
  `${iso(ms)}  INFO videorc_backend::compositor: Linux compositor using hardware EGL/GLES`
const oldLeft = (ms) =>
  `${iso(ms)}  WARN videorc_backend::compositor: Linux GLES compositor stopped; using the CPU compositor reason=ContextLost`

test("0.40.1's own lines are read the same way", () => {
  const lost = [oldOn(1000), oldLeft(5000)]
  assert.deepEqual(
    chipEvents(lost.join('\n')).map((event) => [event.kind, event.waitedMs]),
    [
      ['on', undefined],
      ['left', 500]
    ]
  )
  const moment = (name, ...args) => momentHit(name, take(...args))
  assert.equal(moment('chip', [oldOn(1000)], 3000, 7000).hit, true)
  assert.equal(moment('chip', lost, 3000, 7000).hit, false)
  assert.equal(moment('lost-while-hidden', lost, 3000, 9000).hit, true)
  assert.equal(moment('lost-at-hide', lost, 4600, 9000).hit, true)
  assert.equal(moment('lost-at-show', lost, 2000, 4800).hit, true)
  assert.equal(moment('lost-and-back', lost, 3000, 21_000, 24_000).lacks, 'return')
  // It takes the chip at once, so there is no practice picture to press in.
  for (const name of ['practice-at-hide', 'practice-at-show']) {
    for (const drewSome of [0, 20]) {
      const none = moment(name, [oldOn(1000)], 900, 7000, 9000, drewSome)
      assert.deepEqual([none.hit, none.lacks], [false, 'practice'])
    }
  }
})

test('a take whose chip state cannot be read never counts, in any case', () => {
  const other = `${iso(4000)}  WARN videorc_backend::compositor: Linux compositor does something new`
  const lost = [onLine(1000), leftLine(5000)]
  const good = {
    chip: [[onLine(1000)], 3000, 7000, 9000, 0],
    processor: [[], 3000, 7000, 9000, 120],
    'lost-while-hidden': [lost, 3000, 9000, 11_000, 120],
    'lost-at-hide': [lost, 4700, 9000, 11_000, 120],
    'lost-at-show': [lost, 2000, 4800, 7000, 60]
  }
  for (const [name, args] of Object.entries(good)) {
    const hit = (change) => {
      const [log, hide, show, until, count] = args
      return momentHit(
        name,
        take(change.log ?? log, hide, show, until, 'count' in change ? change.count : count)
      ).hit
    }
    assert.equal(hit({}), true, name)
    assert.equal(hit({ log: [...args[0], other] }), false, `${name}, a line nobody knows`)
    assert.equal(hit({ count: null }), false, `${name}, the engine did not count`)
    // The count says the opposite of the log.
    assert.equal(hit({ count: name === 'chip' ? 5 : 0 }), false, `${name}, they do not fit`)
  }
})

test('a practice picture counts only while it was held', () => {
  // Asked at 100 ms (1000 - 900), held for 700 ms.
  const held = [onLine(1000, 702)]
  const hit = (name, log, hide, show) => momentHit(name, take(log, hide, show, 9000, 30)).hit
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
  assert.deepEqual([long.hit, long.lacks], [false, 'return'])
  const short = momentHit('lost-and-back', take(lost, 3000, 9000, 12_000))
  assert.deepEqual([short.hit, short.lacks], [false, undefined])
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
  const verdict = verdictOf({ moment: missed, outputs: { ...all(), recording: late } })
  assert.equal(verdict.red, true)
  assert.equal(faultVerdict({ fault: 'pass-while-hidden', outputs: all(late) }).ok, true)
  assert.match(late.failures.join(), /on air while the screen was hidden/)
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
  assert.match(judgeOutput({ ...leak, shown: said(6990) }).failures.join(), /1 PROVABLY GONE/)
  assert.match(judgeOutput(leak).failures.join(), /[^1]0 PROVABLY GONE/)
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
const verdictOf = (take) => takeVerdict({ knowsGlass: true, ...take })

test('a leak is red even when the take missed its moment', () => {
  const leak = {
    ...good,
    ok: false,
    failures: ['1 frame(s) show the screen while it was hidden (…)']
  }
  const missed = { hit: false, why: 'the chip was lost to something else' }
  const verdict = verdictOf({ moment: missed, outputs: { ...all(), clip: leak } })
  assert.deepEqual([verdict.ok, verdict.red], [false, true])
  const only = verdictOf({ moment: missed, outputs: all() })
  assert.deepEqual([only.ok, only.red, only.repeat], [false, false, missed.why])
})

/** The first pictures of a take's output, as of a file that ended early. */
const cutAt = (end, make = {}) => {
  const whole = pictures(make)
  const features = whole.features.filter((feature) => whole.ptsMs[feature.index] < end)
  return judgeOutput({ ...whole, features, ptsMs: whole.ptsMs.slice(0, features.length) })
}
const shedTake = (screenFile, moment = hitMoment) =>
  verdictOf({ moment, outputs: { ...all(), screenFile }, shedAtMs: T0 + 5000 })

test('a Screen file that ended early is repeated only when its own end explains it', () => {
  for (const end of [2500, 5000]) {
    const verdict = shedTake(cutAt(end))
    assert.deepEqual([verdict.ok, verdict.red], [false, false], `ended at ${end}`)
    assert.equal(verdict.repeat, 'the Screen file ended early under load')
    // Without the engine's own word that it ended the file, it stays red.
    const unsaid = verdictOf({ moment: hitMoment, outputs: { ...all(), screenFile: cutAt(end) } })
    assert.equal(unsaid.red, true, `ended at ${end}, not said`)
  }
  // The still is there, then the picture from before the hide until the file ends.
  const old = {
    change: ({ at, live }) => (at >= 5000 && at < 7000 ? { ...live, ...before } : null)
  }
  for (const end of [5400, 6900, 8000]) {
    const verdict = shedTake(cutAt(end, old))
    assert.equal(verdict.red, true, `ended at ${end}`)
  }
})

test('a loss in the hidden time does not turn an early end or an empty file into a leak', () => {
  const stalls = [{ fromMs: T0 + 4500, toMs: T0 + 5000 }]
  const whole = pictures()
  const features = whole.features.filter((feature) => whole.ptsMs[feature.index] < 2500)
  const short = judgeOutput({ ...whole, features, ptsMs: whole.ptsMs.slice(0, 75), stalls })
  const verdict = shedTake(short)
  assert.deepEqual([verdict.ok, verdict.red], [false, false], short.failures.join('; '))
  const none = { ...whole, features: [], ptsMs: [], stalls, hiddenFromStart: true }
  assert.match(judgeOutput(none).failures.join(), /no picture was judged/)
})

test('an output that nobody could judge is red, also in a take without the way back', () => {
  const { preview: _gone, ...missing } = all()
  assert.equal(verdictOf({ moment: hitMoment, outputs: missing }).red, true)
  const noReturn = { hit: false, lacks: 'return', why: 'the engine did not go back to the chip' }
  assert.equal(verdictOf({ moment: noReturn, outputs: all() }).lacks, 'return')
  for (const failure of [
    'the file is missing',
    'no readable clock in it',
    'the content clock is readable on only 3/90 live frames (the judge would be blind)',
    'the content clock ran backwards 1 time(s) (up to 4000 ms): an old picture came back',
    'no picture of the hidden time was judged'
  ]) {
    const outputs = { ...all(), stream: { ...good, ok: false, failures: [failure] } }
    const verdict = verdictOf({ moment: noReturn, outputs })
    assert.deepEqual([verdict.red, verdict.lacks], [true, null], failure)
  }
})

test('an old picture that comes back after the show is a leak in any take', () => {
  const back = judgeOutput(
    pictures({
      change: ({ at, live }) => (at >= 8000 && at < 8100 ? { ...live, ...before } : null)
    })
  )
  assert.match(back.failures.join(), /ran backwards/)
  const missed = { hit: false, why: 'the chip was lost to something else' }
  assert.equal(verdictOf({ moment: missed, outputs: { ...all(), clip: back } }).red, true)
})

test('the screen at the show is cleared only when it came on air with the show', () => {
  // Drawn before the show and on the glass until after it: fine from the show on.
  const make = (drawnAt, start) => {
    const drawn = Math.floor((T0 + drawnAt) / 8) * 8
    const last = { contentMs: drawn % CONTENT_CLOCK_PERIOD_MS, tick: 5 }
    const shot = pictures({
      change: ({ at, live }) => (at >= start && at < 7030 ? { ...live, ...last } : null)
    })
    const shown = [
      { seq: 209, drawnMs: drawn, tick: 5, seenMs: drawn + 15 },
      { seq: 210, drawnMs: T0 + 7010, tick: 6, seenMs: T0 + 7025 }
    ]
    return { ...shot, shown }
  }
  assert.deepEqual(judgeOutput(make(6957, 6999)).failures, [])
  assert.deepEqual(judgeOutput(make(6600, 6999)).failures, [])
  assert.match(judgeOutput(make(6600, 6700)).failures.join(), /while (it|the screen) was hidden/)
  // The Preview has the wall clock's own times, so not one picture may be early.
  const sampled = { ...make(6930, 6960), offsetMs: T0, sampled: true }
  assert.match(judgeOutput(sampled).failures.join(), /while (it|the screen) was hidden/)
})

test('every hide needs a still of its own, unless the engine waited for a lost chip', () => {
  const spans = Array.from({ length: 10 }, (_, n) => ({
    gateAtMs: T0 + 3000 + n * 400,
    hideAtMs: T0 + 3000 + n * 400,
    showAtMs: T0 + 3200 + n * 400
  }))
  // The file stands still from 4490 to 5000, over the whole hide 5 (4600 to 4800).
  const frozenAt = (picture) => ({
    ...pictures({
      hide: 99_999,
      show: 99_999,
      change: ({ at, live }) => {
        if (at >= 4490 && at < 5000) return { ...live, ...picture, repeated: true }
        const hidden = spans.some((s) => T0 + at >= s.hideAtMs && T0 + at < s.showAtMs)
        return hidden ? { ...FROST, repeated: true } : live
      }
    }),
    offsetMs: T0,
    spans,
    quick: true
  })
  const at = (ms) => ({
    contentMs: (Math.floor((T0 + ms) / 8) * 8) % CONTENT_CLOCK_PERIOD_MS,
    tick: 3
  })
  const stalls = [{ fromMs: T0 + 4500, toMs: T0 + 5000 }]
  const waited = judgeOutput({ ...frozenAt(at(4480)), stalls })
  assert.deepEqual([waited.failures, waited.frozenHides], [[], 1])
  // Nobody waited, the wait was elsewhere, or the picture was drawn while hidden.
  assert.match(judgeOutput(frozenAt(at(4480))).failures.join(), /hide 5 has no still/)
  const elsewhere = [{ fromMs: T0 + 3900, toMs: T0 + 4400 }]
  assert.match(
    judgeOutput({ ...frozenAt(at(4480)), stalls: elsewhere }).failures.join(),
    /hide 5 has no still/
  )
  assert.equal(judgeOutput({ ...frozenAt(at(4650)), stalls }).ok, false)
})

test('pictures the desktop said nothing about are not taken for none', () => {
  const picture = { drawnMs: T0 + 6500, tick: 4, seenMs: T0 + 6515 }
  const next = { drawnMs: T0 + 6930, tick: 5, seenMs: T0 + 7010 }
  const cleared = (a, b) =>
    stillSeenAtShow(
      [
        { ...picture, ...a },
        { ...next, ...b }
      ],
      T0 + 7000
    )
  // Twelve are missing in between: the same place again, but another number.
  assert.equal(cleared({ seq: 100 }, { seq: 113 }).size, 0)
  assert.equal(cleared({ seq: 100 }, { seq: 101 }).size, 1)
  // Without numbers the time in between decides.
  assert.equal(cleared({}, {}).size, 0)
  assert.equal(cleared({ drawnMs: T0 + 6900 }, {}).size, 1)
})

test('a hide is not measured by the still of the one before it', () => {
  // Ten presses, 200 ms hidden and 200 ms live; the file reads `late` ms early,
  // and one still of them starts 150 ms after its press.
  const spans = Array.from({ length: 10 }, (_, n) => ({
    gateAtMs: T0 + 3000 + n * 400,
    hideAtMs: T0 + 3000 + n * 400,
    showAtMs: T0 + 3200 + n * 400
  }))
  const make = ({ late = 0, endsEarlyBy = 0 }) => {
    const shot = pictures({
      hide: 99_999,
      show: 99_999,
      change: ({ at, live }) => {
        const real = T0 + at + late
        const n = spans.findIndex((s) => real >= s.hideAtMs && real < s.showAtMs)
        const from = n === 3 ? spans[3].hideAtMs + 150 : spans[n]?.hideAtMs
        const hidden = n >= 0 && real >= from && real < spans[n].showAtMs - endsEarlyBy
        return hidden ? { ...FROST, repeated: true } : live
      }
    })
    return { ...shot, offsetMs: T0, spans, quick: true }
  }
  assert.ok(lagMs(make({})) <= 34, `${lagMs(make({}))} ms`)
  const measured = lagMs(make({ late: 90 }))
  assert.ok(measured >= 60 && measured <= 124, `${measured} ms`)
  // Every hide ends 100 ms early: live pictures on air while it was hidden.
  assert.match(judgeOutput(make({ endsEarlyBy: 100 })).failures.join(), /on air while the screen/)
})

test('a hide that ends 90 ms early is a leak once the file is lined up', () => {
  const early = pictures({
    change: ({ at, live }) => (at >= 6910 && at < 7000 ? { ...live, ...before } : null)
  })
  assert.match(judgeOutput(early).failures.join(), /on air while the screen was hidden/)
})

test('a picture that shows a time after the show was not on air before it', () => {
  const own = (ms) => (Math.floor(ms / 8) * 8) % CONTENT_CLOCK_PERIOD_MS
  // Lined up by the pictures before the hide; from the show on it reads 100 ms early.
  const judge = (contentMs, until) => {
    const shot = pictures({
      change: ({ at, live }) =>
        at >= 6900 && at < until ? { ...live, contentMs: contentMs(T0 + at + 104) } : null
    })
    return judgeOutput({ ...shot, offsetMs: T0 }).failures
  }
  assert.deepEqual(judge(own, 99_999), [])
  // One without a readable clock, or drawn before the show, gets no such excuse.
  for (const contentMs of [() => null, () => own(T0 + 2900)])
    assert.match(judge(contentMs, 7000).join(), /on air while the screen/)
})

test('the picture from before a hide may stay only as long as the engine waits', () => {
  const last = {
    ...before,
    contentMs: (Math.floor((T0 + 2960) / 8) * 8) % CONTENT_CLOCK_PERIOD_MS
  }
  const until = (ms, stall) =>
    judgeOutput({
      ...pictures({
        change: ({ at, live }) => (at >= 2970 && at < 3000 + ms ? { ...live, ...last } : null)
      }),
      offsetMs: T0,
      stalls: stall ? [{ fromMs: T0 + stall[0], toMs: T0 + stall[1] }] : []
    })
  assert.deepEqual(until(200).failures, [])
  assert.match(until(400).failures.join(), /stayed on air 4\d\d ms after the press .allowed 300/)
  const late = until(450, [2950, 3450])
  assert.deepEqual([late.failures, late.lateStills], [[], 1])
  assert.ok(late.oldPictureMs >= 450 && late.oldPictureMs <= 484, `${late.oldPictureMs} ms`)
  assert.match(until(900, [2950, 3450]).failures.join(), /stayed on air/)
  // A wait of seconds excuses no picture that stands for seconds.
  assert.match(until(900, [2950, 7950]).failures.join(), /allowed 700/)
  // A loss long after the hide explains nothing about its still.
  assert.match(until(400, [4500, 5000]).failures.join(), /allowed 300/)
  const missed = { hit: false, why: 'the chip was lost to something else' }
  const red = takeVerdict({ moment: missed, outputs: { ...all(), clip: until(400) } })
  assert.equal(red.red, true)
  // It is never told as plain green.
  const take = { case: 'lost-at-hide', verdict: { ok: true }, outputs: all(late) }
  const verdict = runVerdict({ wanted: ['lost-at-hide'], takesPerCase: 1, takes: [take] })
  assert.deepEqual([verdict.ok, verdict.cases['lost-at-hide'].state], [true, 'late still'])
  const said = resultLines({ verdict, desktop: 'KDE', engine: 'x' }).join('\n')
  assert.match(said, /LATE STILL, not plain green: .* recording 4\d\d, stream 4\d\d/)
})

test('a take counts only when the desktop said what was on the screen at every show', () => {
  const said = [6950, 6985, 7020, 7055].map((at, n) => ({
    seq: n + 5,
    drawnMs: T0 + at,
    tick: n + 5,
    seenMs: T0 + at + 10
  }))
  const at = (...shows) => shows.map((ms) => ({ showAtMs: T0 + ms }))
  assert.equal(glassKnown(said, at(7000)), true)
  assert.equal(glassKnown(said, at(7000, 7040)), true)
  assert.equal(glassKnown(said, at(7000, 9000)), false, 'nothing said about the second')
  const gap = said.filter((picture) => picture.seq !== 7)
  assert.equal(glassKnown(gap, at(7000)), false, 'one is missing just there')
  const old = said.map((picture) => ({ ...picture, seq: null }))
  assert.equal(glassKnown(old, at(7000)), false, 'a log without numbers')
  const verdict = takeVerdict({ moment: hitMoment, outputs: all() })
  assert.deepEqual([verdict.ok, verdict.red], [false, false])
  assert.match(verdict.repeat, /did not say/)
})

test('the log says when the Screen file ended early', () => {
  const said = `${iso(4200)}  WARN videorc_backend::recording: a separate source file ended early file="screen"`
  assert.equal(screenFileEndedAt(said), T0 + 4200)
  assert.equal(screenFileEndedAt(said.replace('screen', 'camera')), null)
})

const made = (name, over = {}) => ({
  case: name,
  outputs: all(),
  verdict: { ok: true, red: false, repeat: null, lacks: null, failures: [], ...over }
})

test('the result is green only with enough takes that count', () => {
  const takes = [made('chip'), made('chip')]
  const run = (extra) => runVerdict({ wanted: ['chip'], takesPerCase: 2, takes, ...extra })
  assert.equal(run().ok, true)
  assert.deepEqual(run().outputs.preview, {
    judged: 600,
    hiddenPictures: 240,
    frozenHides: 0
  })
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
  const noReturn = made('lost-and-back', { ok: false, lacks: 'return', repeat: 'did not go back' })
  const run = (takes, without) =>
    runVerdict({
      wanted: ['chip', 'lost-and-back'],
      takesPerCase: 1,
      takes: [made('chip'), ...takes],
      without
    })
  assert.equal(run([noReturn], []).ok, false)
  const said = run([noReturn], ['return'])
  assert.deepEqual([said.ok, said.cases['lost-and-back'].state], [true, 'not possible'])
  assert.match(
    resultLines({ verdict: said, desktop: 'KDE', engine: 'main' }).join('\n'),
    /NOT POSSIBLE, so not tested: the chip is lost and comes back while hidden/
  )
  // It said so, but the engine did come back, or never showed that it doesn't.
  assert.equal(run([made('lost-and-back')], ['return']).ok, false)
  assert.equal(run([], ['return']).ok, false)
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

test(
  'one thread of a program stands still for a moment, and only that one',
  { skip: process.platform === 'linux' && hasPython ? false : 'for Linux with python3' },
  async () => {
    const program = `
import ctypes, sys, threading, time
def run(name):
    ctypes.CDLL(None).prctl(15, name.encode(), 0, 0, 0)
    while True:
        sys.stdout.write(f"{name} {time.time() * 1000:.0f}\\n"); sys.stdout.flush(); time.sleep(0.02)
threading.Thread(target=run, args=("linux-gpu-compo",), daemon=True).start()
run("another")
`
    const child = spawn('python3', [starter, 'python3', '-c', program], {
      stdio: ['ignore', 'pipe', 'inherit', 'pipe']
    })
    const seen = { 'linux-gpu-compo': [], another: [] }
    createInterface({ input: child.stdout }).on('line', (line) => {
      const [name, at] = line.split(' ')
      seen[name]?.push(Number(at))
    })
    const answers = []
    createInterface({ input: child.stdio[3] }).on('line', (line) => answers.push(line))
    try {
      while (seen.another.length < 10) await sleep(10)
      child.stdio[3].write('pause linux-gpu-compositor 300\npause nobody 10\n')
      while (answers.length < 3) await sleep(10)
      await sleep(100)
      assert.match(answers.join('|'), /^paused \d+\|resumed \d+\|failed 0 threads/)
      const [from, to] = answers.map((line) => Number(line.split(' ')[1]))
      assert.ok(to - from >= 290, `${to - from} ms`)
      const inside = (name) => seen[name].filter((at) => at > from + 5 && at < to - 5).length
      assert.equal(inside('linux-gpu-compo'), 0)
      assert.ok(inside('another') >= 5)
      assert.ok(
        seen['linux-gpu-compo'].some((at) => at >= to),
        'it goes on afterwards'
      )
    } finally {
      child.kill('SIGTERM')
      await once(child, 'exit')
    }
  }
)
