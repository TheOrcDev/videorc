import test from 'node:test'
import assert from 'node:assert/strict'

import {
  failureReason,
  githubAnnotation,
  recordLatencyOutcomeLine
} from './record-latency-outcome.mjs'

test('a failure names its phase, its reason on one line and what the run had found', () => {
  const error = new Error(
    'record-latency smoke FAIL: cycle 2 duration gate failed: final artifact duration 3.01s was only 75.3% of the requested 4.00s\n  at x'
  )
  assert.equal(
    recordLatencyOutcomeLine({
      error,
      phase: 'cycle 2/5 verify',
      cyclesDone: 1,
      cycles: 5,
      ringGuarded: true,
      steppedDown: '1280x720'
    }),
    'FAIL at cycle 2/5 verify: cycle 2 duration gate failed: final artifact duration 3.01s was only 75.3% of the requested 4.00s | at x [1/5 cycles done, clip buffer SKIP (software encoder guard), takes judged at 1280x720]'
  )
})

test('a run that passed its cycles but could not tear down is still a FAIL, and says so', () => {
  assert.equal(
    recordLatencyOutcomeLine({
      phase: 'teardown',
      cyclesDone: 5,
      cycles: 5,
      cleanupFailures: [{ owner: 'app', error: new Error('Owned app teardown was not confirmed.') }]
    }),
    'FAIL at teardown [5/5 cycles done, teardown failed (app: Owned app teardown was not confirmed.)]'
  )
})

test('a clean run is a PASS line', () => {
  assert.equal(
    recordLatencyOutcomeLine({ phase: 'report', cyclesDone: 5, cycles: 5 }),
    'PASS [5/5 cycles done]'
  )
})

test('a very long reason is cut, never spread over lines', () => {
  const reason = failureReason(new Error(`x${'y'.repeat(2000)}\nz`))
  assert.ok(reason.length <= 700)
  assert.doesNotMatch(reason, /\n/)
})

test('annotations escape the workflow-command characters', () => {
  assert.equal(
    githubAnnotation('error', 'smoke: a, b', '50% done\nnext'),
    '::error title=smoke%3A a%2C b::50%25 done%0Anext'
  )
})
