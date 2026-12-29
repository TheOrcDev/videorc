import assert from 'node:assert/strict'
import test from 'node:test'

import { waitUntilStill } from './ui-stands-still.mjs'

/** An element at `yAt(ms)`, on a clock that only the wait's own pauses move. */
function moving(yAt) {
  let ms = 0
  const read = async () => {
    const y = yAt(ms)
    return y === null ? null : { bounds: { x: 364, y } }
  }
  const options = {
    now: () => ms,
    sleep: async (pause) => {
      ms += pause
    }
  }
  return { read, options, elapsed: () => ms }
}

test('a jump starts the wait again', async () => {
  const row = moving((ms) => (ms < 1500 ? 324 : 298))
  const element = await waitUntilStill(row.read, row.options)
  assert.equal(element.bounds.y, 298)
  assert.equal(row.elapsed(), 3500)
})

test('an element without a place is not still', async () => {
  const row = moving((ms) => (ms < 3000 ? null : 298))
  await waitUntilStill(row.read, row.options)
  assert.equal(row.elapsed(), 5000)
})

test('one that never rests fails with the places it had', async () => {
  const row = moving((ms) => 300 + Math.floor(ms / 1000))
  await assert.rejects(
    waitUntilStill(row.read, { ...row.options, timeoutMs: 4000 }),
    /did not stand still for 2000 ms within 4000 ms: 0 ms .*"y":300.*1000 ms .*"y":301/
  )
})
