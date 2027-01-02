import assert from 'node:assert/strict'
import { test } from 'node:test'

import { withoutPictureStops } from './picture-stops.mjs'

/**
 * A compositor on a clock of its own: `windows` are [end, longest gap] pairs,
 * a null gap a new run that has none yet. The work takes `workMs`.
 */
function compositor(windows, workMs) {
  let at = 0
  let startedAt = null
  // The watcher's pauses and the work each move the clock on, so the work also
  // ends once the watcher has given up.
  const pass = async (ms) => {
    at += ms
    await new Promise((done) => setImmediate(done))
  }
  return {
    work: async () => {
      startedAt = at
      while (at < startedAt + workMs) await pass(50)
      return 'shown'
    },
    clock: () => at,
    startedAt: () => startedAt,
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

const near = (at, expected) =>
  assert.ok(at >= expected && at < expected + 200, `${at}, not ${expected}`)

/** Windows of 2 s with steady pictures, but for the gaps named by their end. */
const windows = (gaps = {}) =>
  Array.from({ length: 8 }, (_, i) => i * 2_000).map((end, i) => [end, gaps[end] ?? 34 + i / 10])

test('the work starts with a new window, and two are read after it settled', async () => {
  const { work, options, clock, startedAt } = compositor(windows(), 1_500)
  assert.equal(await withoutPictureStops(work, options), 'shown')
  near(startedAt(), 2_000)
  // Done at 3,500: the window to 4,000 ends too soon after, 6,000 and 8,000 count.
  near(clock(), 8_000)
})

test('a stop during the work, or reported in any window read after it, fails', async () => {
  // 8,000: the stop was in the tick that closed the window before (#3666).
  for (const end of [4_000, 6_000, 8_000]) {
    const { work, options } = compositor(windows({ [end]: 412.4 }), 1_500)
    await assert.rejects(
      withoutPictureStops(work, options),
      /stopped for 412 ms around a banner/,
      `${end}`
    )
  }
})

test('a stop from before the work is not its fault, reported yet or not', async () => {
  for (const end of [0, 2_000]) {
    const { work, options } = compositor(windows({ [end]: 900.5 }), 300)
    assert.equal(await withoutPictureStops(work, options), 'shown', `${end}`)
  }
})

test('a new run without a window yet is waited for, before the work and after', async () => {
  for (const restart of [200, 2_200]) {
    const steady = [
      [0, 34.1],
      [2_000, 34.2],
      [8_000, 34.3],
      [10_000, 34.4],
      [12_000, 34.5]
    ]
    const run = steady.filter(([end]) => end < restart || end >= 8_000)
    const at = run.findIndex(([end]) => end >= 8_000)
    run.splice(at, 0, [restart, null])
    const { work, options } = compositor(run, 300)
    assert.equal(await withoutPictureStops(work, options), 'shown', `${restart}`)
  }
})

test('a compositor that goes silent fails, before the work, after it and between windows', async () => {
  for (const heard of [1, 2, 3]) {
    const { work, options, startedAt } = compositor(windows().slice(0, heard), 300)
    await assert.rejects(withoutPictureStops(work, options), /no pictures for 15000 ms/, `${heard}`)
    assert.equal(startedAt() === null, heard === 1, 'no work on a silent compositor')
  }
})

test('a silence during long work fails, though the windows come back', async () => {
  const late = windows().map(([end, gap]) => [end < 4_000 ? end : end + 16_000, gap])
  const { work, options } = compositor(late, 25_000)
  await assert.rejects(withoutPictureStops(work, options), /no pictures for 15000 ms/)
})

test('work that fails says so at once', async () => {
  const { options, clock } = compositor(windows(), 300)
  const work = async () => {
    throw new Error('already being imported')
  }
  await assert.rejects(withoutPictureStops(work, options), /already being imported/)
  assert.ok(clock() <= 2_200)
})
