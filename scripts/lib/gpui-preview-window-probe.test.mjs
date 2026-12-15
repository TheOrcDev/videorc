import test from 'node:test'
import assert from 'node:assert/strict'

import { describeLostClose, lostCloseCause } from '../gpui-preview-window-probe.mjs'

test('describeLostClose names which side lost a close by the window button', () => {
  assert.equal(
    describeLostClose(3),
    'the window was still open and a second close landed in 3 ms: the app lost the first close'
  )
  assert.equal(describeLostClose(null), 'the window is still open and a second close was lost too')
})

test('lostCloseCause sends one more close and reports how it went', async () => {
  const sent = []
  let closed = false
  const command = async (name) => {
    sent.push(name)
    closed = true
    return {}
  }
  const cause = await lostCloseCause(
    command,
    async () => ({ closed }),
    (seen) => seen.closed
  )
  assert.deepEqual(sent, ['preview-window-os-close'])
  assert.match(cause, /second close landed in \d+ ms: the app lost the first close/)
})

test('lostCloseCause reports a second close that could not be sent', async () => {
  const command = async () => {
    throw new Error('preview-window-os-close: the Preview window closed.')
  }
  const cause = await lostCloseCause(
    command,
    async () => ({}),
    () => false
  )
  assert.equal(
    cause,
    'a second close could not be sent (preview-window-os-close: the Preview window closed.)'
  )
})

test('lostCloseCause reports a second close that never landed', async () => {
  const cause = await lostCloseCause(
    async () => ({}),
    async () => ({ closed: false }),
    (seen) => seen.closed,
    { budgetMs: 120 }
  )
  assert.equal(cause, 'the window is still open and a second close was lost too')
})
