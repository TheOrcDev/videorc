import assert from 'node:assert/strict'
import { test } from 'node:test'

import { paceFailures, placeFailures, redrawFailures } from './notes-prompter.mjs'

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
