import assert from 'node:assert/strict'
import { test } from 'node:test'

import { endedTakeStatus, takeEnded, takeStarted } from './take-status.mjs'

const take = { state: 'recording', sessionId: 'take-1', outputPath: '/r/take-1.mkv' }
const ring = { state: 'recording', sessionId: 'ring-2', replayOnly: true }

test('the Clips ring alone is no take starting', () => {
  assert.equal(takeStarted(take), true)
  assert.equal(takeStarted(ring), false)
  assert.equal(takeStarted({ state: 'starting', sessionId: 'take-1' }), false)
  assert.equal(takeStarted(null), false)
})

test('a take ends when it stops, or when the ring re-arms after it', () => {
  assert.equal(takeEnded('take-1', take), false)
  assert.equal(takeEnded('take-1', { ...take, state: 'stopping' }), false)
  assert.equal(takeEnded('take-1', { ...take, state: 'idle' }), true)
  assert.equal(takeEnded('take-1', { state: 'failed', sessionId: 'take-1' }), true)
  // The ring re-armed before the first poll: the take is over.
  assert.equal(takeEnded('take-1', ring), true)
  // Another (non-ring) session runs: not this take.
  assert.equal(takeEnded('take-1', { state: 'recording', sessionId: 'take-3' }), true)
  // No id on a status: only its state decides.
  assert.equal(takeEnded('take-1', { state: 'recording' }), false)
})

test("the ended status is the take's own, never the ring's", () => {
  const idle = { ...take, state: 'idle' }
  assert.equal(endedTakeStatus(take, idle), idle)
  const ended = endedTakeStatus(take, ring)
  assert.equal(ended.sessionId, 'take-1')
  assert.equal(ended.state, 'idle')
  assert.equal(ended.outputPath, '/r/take-1.mkv')
  assert.equal(ended.replayOnly, undefined)
})
