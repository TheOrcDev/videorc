// Did the picture stop while something changed (a banner shown, an image
// imported)? The compositor notes every gap between two ticks, and publishes
// the longest of each 2 s window as `compositorTickGapMaxMs`.
//
// `compositor.status` can't tell (#3664): without a Preview surface it is also
// written once per window, so its `frameAgeMs` is missing until a new run's
// first window ends, and stays small while the picture stands still.

/** Longer than any window, a Clips re-arm and a slow computer included. */
const WINDOW_DEADLINE_MS = 15_000

/**
 * Runs `work` and fails if the picture stopped for more than `limitMs` in any
 * window from its start to `settleMs` after its end, or if no window comes at
 * all. Returns what `work` returned. A new compositor run (Clips re-arming, a
 * session starting) has no window at first and is waited for; a recording on
 * the D3D11 path has none, so its picture needs another check.
 */
export async function withoutPictureStops(
  work,
  {
    readStats,
    during,
    limitMs = 250,
    settleMs = 600,
    deadlineMs = WINDOW_DEADLINE_MS,
    pollMs = 100,
    now = Date.now,
    sleep = (ms) => new Promise((done) => setTimeout(done, ms))
  }
) {
  const longestGap = async () => {
    const gap = (await readStats())?.compositorTickGapMaxMs
    return Number.isFinite(gap) ? gap : null
  }
  // A window that ended before the work says nothing about it.
  let last = await longestGap()
  let doneAt = null
  let failed = false
  const running = Promise.resolve()
    .then(work)
    .catch((error) => {
      failed = true
      throw error
    })
    .finally(() => {
      doneAt = now()
    })
  const watching = (async () => {
    while (!failed) {
      await sleep(pollMs)
      const gap = await longestGap()
      // A window's longest gap is a fraction of a millisecond, never the same twice.
      const ended = gap !== null && gap !== last
      if (gap !== null) last = gap
      if (ended && gap > limitMs) {
        throw new Error(`The picture stopped for ${Math.round(gap)} ms ${during}`)
      }
      if (doneAt === null) continue
      if (ended && now() - doneAt >= settleMs) return
      if (now() - doneAt > deadlineMs) {
        throw new Error(`The compositor reported no pictures for ${deadlineMs} ms ${during}`)
      }
    }
  })()
  // Settle both before teardown; what went wrong in the work comes first.
  const [result, check] = await Promise.allSettled([running, watching])
  if (result.status === 'rejected') throw result.reason
  if (check.status === 'rejected') throw check.reason
  return result.value
}
