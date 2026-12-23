import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  paceFailures,
  placeFailures,
  playCost,
  playWindowFailures,
  redrawFailures
} from './notes-prompter.mjs'

const at = (remainingPx, draws, secondsLeft = 0) => ({ remainingPx, draws, secondsLeft })

test('one redraw a device pixel passes; more, or a jump, does not', () => {
  const seconds = 5
  const run = (draws, scale = 1) =>
    redrawFailures({ before: at(500, 10), after: at(400, 10 + draws), seconds, scale })
  assert.deepEqual(run(100), [])
  assert.deepEqual(run(200, 2), [])
  assert.match(run(300)[0], /nothing changed/)
  assert.match(run(20)[0], /jumps/)
  assert.match(redrawFailures({ before: at(5, 1), after: at(5, 1), seconds, scale: 1 })[0], /move/)
})

test('fast text is held to sixty redraws a second', () => {
  const fast = { before: at(5000, 0), after: at(4000, 300), seconds: 5, scale: 2 }
  assert.deepEqual(redrawFailures(fast), [])
  assert.equal(redrawFailures({ ...fast, after: at(4000, 700) }).length, 1)
})

test('the pace is the clock', () => {
  assert.deepEqual(paceFailures({ before: at(0, 0, 40), after: at(0, 0, 35), seconds: 5 }), [])
  assert.equal(paceFailures({ before: at(0, 0, 40), after: at(0, 0, 38), seconds: 5 }).length, 1)
})

test('a new layout keeps the row that held the words', () => {
  const text = 'One two three four five six\nSeven eight'
  const row = (place) => ({ place })
  const check = (before, after) =>
    placeFailures({ text, before: row(before), after: row(after), what: 'size' }).length
  assert.equal(check(14, 8), 0)
  assert.equal(check(14, 20), 1)
  assert.equal(check(33, 8), 1, 'another paragraph')
})

test('a bench window counts only when Notes did what it was asked', () => {
  const reading = (state, remainingPx, draws) => ({ state, remainingPx, draws })
  const check = (wanted, before, after) => playWindowFailures({ wanted, before, after })
  assert.deepEqual(check('playing', reading('playing', 900, 5), reading('playing', 700, 300)), [])
  assert.deepEqual(check('paused', reading('paused', 900, 5), reading('paused', 900, 5)), [])
  // Covered by the main window, it paused by itself: 0 redraws is no pass.
  const covered = check('playing', reading('playing', 900, 5), reading('paused', 900, 5))
  assert.equal(covered.length, 3)
  assert.match(covered.join(), /drew nothing/)
  assert.match(check('paused', reading('paused', 900, 5), reading('paused', 900, 9))[0], /4 times/)
})

test('a CPU that drifts evenly is not a cost', () => {
  const window = (wanted, totalPct, textRedraws = 0) => ({
    wanted,
    cpu: { totalPct },
    textRedraws,
    textSeconds: 10
  })
  const run = [window('paused', 10), window('playing', 14, 300), window('playing', 15, 280)]
  assert.deepEqual(playCost([...run, window('paused', 13)]), {
    costPct: 3,
    textRedrawsPerSecond: 29
  })
})
