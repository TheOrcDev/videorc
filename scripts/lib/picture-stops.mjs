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
 * window from its start to `settleMs` after its end, or if the windows stop
 * coming. Returns what `work` returned. A new compositor run (Clips re-arming,
 * a session starting) has no window at first and is waited for; a recording on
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
  let last = await longestGap()
  /** The longest gap of a window that ended since the last look, else null. */
  const endedWindow = async () => {
    await sleep(pollMs)
    const gap = await longestGap()
    // It is a fraction of a millisecond, never the same twice.
    if (gap === null || gap === last) return null
    last = gap
    return gap
  }
  const silent = () =>
    new Error(`The compositor reported no pictures for ${deadlineMs} ms ${during}`)

  // Start with a new window: a stop from before the work is not its fault. Only
  // one in this window's very last tick still counts, as a real stop should.
  const startedAt = now()
  while ((await endedWindow()) === null) {
    if (now() - startedAt > deadlineMs) throw silent()
  }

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
    let settled = false
    let heardAt = now()
    while (!failed) {
      const gap = await endedWindow()
      if (gap !== null) {
        heardAt = now()
        if (gap > limitMs) {
          throw new Error(`The picture stopped for ${Math.round(gap)} ms ${during}`)
        }
      }
      if (now() - heardAt > deadlineMs) throw silent()
      if (doneAt !== null && gap !== null && now() - doneAt >= settleMs) {
        // A gap is noted when the next tick starts: one in the tick that closes
        // a window is in the window after it, so that one is read too.
        if (settled) return
        settled = true
      }
    }
  })()
  // Settle both before teardown; what went wrong in the work comes first.
  const [result, check] = await Promise.allSettled([running, watching])
  if (result.status === 'rejected') throw result.reason
  if (check.status === 'rejected') throw check.reason
  return result.value
}
