import assert from 'node:assert/strict'
import { test } from 'node:test'

import { withoutPictureStops } from './picture-stops.mjs'

/**
 * A compositor on a clock of its own: `windows` are [end, longest gap] pairs,
 * a null gap a new run that has none yet. `workMs` is how long the work takes.
 */
function compositor(windows, workMs) {
  let at = 0
  // The watcher's pauses and the work each move the clock on, so the work also
  // ends once the watcher has given up.
  const pass = async (ms) => {
    at += ms
    await new Promise((done) => setImmediate(done))
  }
  return {
    work: async () => {
      while (at < workMs) await pass(50)
      return 'shown'
    },
    clock: () => at,
    options: {
      during: 'around a banner change',
      now: () => at,
      sleep: pass,
      readStats: async () => {
        const gap = windows.filter(([end]) => end <= at).at(-1)?.[1]
        return gap == null ? {} : { compositorTickGapMaxMs: gap }
      }
    }
  }
}

test('steady pictures pass, and the window the change ended in is waited for', async () => {
  const { work, options, clock } = compositor(
    [
      [0, 34.1],
      [1_900, 34.2],
      [3_900, 34.3]
    ],
    1_500
  )
  assert.equal(await withoutPictureStops(work, options), 'shown')
  // 1,900 ends only 400 ms after the work: what the change did may come later.
  assert.ok(clock() >= 3_900 && clock() < 4_100, `${clock()}`)
})

test('a stop during the change or just after it fails with its length', async () => {
  for (const windows of [
    [
      [0, 34.1],
      [1_000, 412.4],
      [3_000, 34.2]
    ],
    [
      [0, 34.1],
      [1_900, 34.2],
      [3_900, 412.4]
    ]
  ]) {
    const { work, options } = compositor(windows, 1_500)
    await assert.rejects(withoutPictureStops(work, options), /stopped for 412 ms around a banner/)
  }
})

test('a stop from before the change is not its fault', async () => {
  const { work, options } = compositor(
    [
      [0, 900.5],
      [2_000, 34.2]
    ],
    300
  )
  assert.equal(await withoutPictureStops(work, options), 'shown')
})

test('a new run without a window yet is waited for', async () => {
  const { work, options } = compositor(
    [
      [0, 34.1],
      [200, null],
      [6_000, 34.2]
    ],
    300
  )
  assert.equal(await withoutPictureStops(work, options), 'shown')
})

test('a compositor that never reports again fails', async () => {
  const { work, options } = compositor([[0, 34.1]], 300)
  await assert.rejects(withoutPictureStops(work, options), /no pictures for 15000 ms/)
})

test('work that fails says so at once', async () => {
  const { options, clock } = compositor([[0, 34.1]], 300)
  const work = async () => {
    throw new Error('already being imported')
  }
  await assert.rejects(withoutPictureStops(work, options), /already being imported/)
  assert.ok(clock() <= 200)
})
