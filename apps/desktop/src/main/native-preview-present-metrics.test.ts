import { describe, expect, it } from 'vitest'

import {
  NativePreviewLatencies,
  NativePreviewOwnGaps,
  NativePreviewPresentMetrics
} from './native-preview-present-metrics'

describe('native preview present metrics', () => {
  it('measures native present cadence and input-to-present latency', () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    const request = {
      frameAgeMs: 5,
      compositorUpdatedAt: new Date(990).toISOString()
    }

    expect(metrics.record(request)).toMatchObject({
      inputToPresentLatencyMs: 15,
      presentFps: undefined
    })
    nowMs = 1_016
    expect(metrics.record(request)).toMatchObject({
      presentFps: 62.5,
      intervalP95Ms: 16,
      intervalP99Ms: 16,
      inputToPresentLatencyMs: 31,
      inputToPresentLatencyP95Ms: 31
    })
  })

  // The same steps are in the native feed's tests (`feed.rs`).
  it('keeps the app busy after a closed window only until the next one shows', () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    const show = (gapMs: number, frameAgeMs: number): { p95: number; age: number } => {
      nowMs += gapMs
      const shown = metrics.record({ frameAgeMs })
      return { p95: shown.inputToPresentLatencyP95Ms!, age: shown.inputToPresentLatencyMs! }
    }
    for (let picture = 0; picture < 300; picture += 1) {
      expect(show(33, 12)).toEqual({ p95: 12, age: 12 })
    }
    // Closed: the last capture again each second. Busy at once by its age, and
    // by the P95 too when it lasts, as for a capture that hangs.
    for (let second = 1; second <= 15; second += 1) {
      expect(show(1_000, 12 + second * 1_000).age).toBeGreaterThan(150)
    }
    expect(show(1_000, 16_012).p95).toBeGreaterThan(1_000)
    // The new window: quiet from its first picture on, though it is still.
    for (let picture = 0; picture < 300; picture += 1) {
      expect(show(picture === 0 ? 400 : 1_000, 20).p95).toBeLessThanOrEqual(50)
    }
    // An app that is late with new captures is still busy, also when it is on
    // time now and then.
    for (let picture = 0; picture < 60; picture += 1) {
      show(183, picture % 4 === 3 ? 20 : 170)
    }
    expect(show(183, 20)).toEqual({ p95: 170, age: 20 })
    // And after a source that went quiet, its late pictures count again.
    show(1_000, 1_170)
    expect(show(183, 170)).toEqual({ p95: 170, age: 170 })
    // One picture in ten is suddenly late, by more than the time since the one
    // before it: no repeat, so they all count.
    for (let picture = 0; picture < 900; picture += 1) {
      show(33, picture % 10 === 5 ? 200 : 20)
    }
    expect(show(33, 20)).toEqual({ p95: 200, age: 20 })
    // On time again, then closed on a busy computer: the ages are less exact.
    for (let picture = 0; picture < 900; picture += 1) {
      show(33, 20)
    }
    for (let second = 1; second <= 50; second += 1) {
      show(1_000, 20 + (second % 2 === 0 ? 30 : 0) + second * 1_000)
    }
    expect(show(400, 20)).toEqual({ p95: 20, age: 20 })
  })

  it('takes no late picture for a repeat when the clock steps back, nor an age that is no number', () => {
    const latencies = new NativePreviewLatencies()
    latencies.record(10_000, 170)
    latencies.record(5_000, 170)
    latencies.record(5_033, 20)
    expect(latencies.percentile(1)).toBe(170)
    expect(latencies.percentile(0.5)).toBe(170)

    // A broken age ends no quiet spell; the next capture does.
    latencies.reset()
    latencies.record(1_000, 20)
    latencies.record(2_000, 1_020)
    latencies.record(3_000, Number.POSITIVE_INFINITY)
    expect(latencies.percentile(1)).toBe(1_020)
    latencies.record(4_000, 20)
    expect(latencies.percentile(1)).toBe(20)
    expect(latencies.percentile(0.5)).toBe(20)
  })

  it('resets only the measurement window', () => {
    let nowMs = 2_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    metrics.record({ frameAgeMs: 2 })
    nowMs += 20
    expect(metrics.record({ frameAgeMs: 2 }).presentFps).toBe(50)

    metrics.reset()
    expect(metrics.record({ frameAgeMs: 2 }).presentFps).toBeUndefined()
  })

  it('keeps percentile and cadence assembly on telemetry ticks, not presents', () => {
    let nowMs = 10_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 250)

    for (let index = 0; index < 10_000; index += 1) {
      metrics.record({ frameAgeMs: index % 4 })
      nowMs += 1
    }

    expect(metrics.telemetryRefreshCount).toBeGreaterThanOrEqual(40)
    expect(metrics.telemetryRefreshCount).toBeLessThanOrEqual(41)
  })

  it('keeps each current sample timestamp independent of the percentile cache', () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 250)
    expect(metrics.record({ frameAgeMs: 114 })).toMatchObject({
      recordedAtMs: 1_000,
      inputToPresentLatencyMs: 114,
      inputToPresentLatencyP95Ms: 114
    })
    nowMs += 16
    expect(metrics.record({ frameAgeMs: 2 })).toMatchObject({
      recordedAtMs: 1_016,
      inputToPresentLatencyMs: 2,
      inputToPresentLatencyP95Ms: 114
    })
    metrics.reset()
    expect(metrics.record({ frameAgeMs: 2 })).toMatchObject({
      recordedAtMs: 1_016,
      inputToPresentLatencyMs: 2,
      inputToPresentLatencyP95Ms: 2
    })
  })

  /** The numbers after pictures shown at these gaps, each after a hold. */
  function report(count: number, shown: (index: number) => [gapMs: number, heldMs: number]) {
    let nowMs = 1_000
    let heldTotalMs = 0
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    let last = metrics.record({ frameId: 0, heldTotalMs })
    for (let index = 0; index < count; index += 1) {
      const [gapMs, heldMs] = shown(index)
      nowMs += gapMs
      heldTotalMs += heldMs
      last = metrics.record({ frameId: index + 1, heldTotalMs })
    }
    return last
  }

  // Health calls the Preview slow above one and a half frame times (50 ms at 30 fps).
  it.each<[string, (index: number) => [number, number]]>([
    ['a still screen, one picture a second', () => [1_000, 967]],
    ['a still screen that starts to move', (index) => (index < 9 ? [1_000, 967] : [33, 0])],
    ['a source at half the rate', () => [66, 33]]
  ])('reports no slow frames for %s', (_name, shown) => {
    const numbers = report(60, shown)
    expect(numbers.intervalP95Ms).toBeLessThanOrEqual(50)
    expect(numbers.presentFps).toBeGreaterThanOrEqual(27)
  })

  it.each<[string, (index: number) => [number, number]]>([
    ['pauses of 150 ms with a moving source', () => [183, 0]],
    ['pauses of 150 ms with a held tick in between', () => [183, 33]],
    ['pauses of 150 ms right after a long hold', (index) => (index < 20 ? [1_000, 967] : [183, 0])],
    ['an app that shows one in four pictures of a still screen', () => [4_000, 3_868]],
    ['a compositor that stalls', () => [1_000, 0]]
  ])('still reports %s', (_name, shown) => {
    const numbers = report(60, shown)
    expect(numbers.intervalP95Ms).toBeGreaterThan(100)
    expect(numbers.presentFps).toBeLessThan(27)
  })

  // Four window swaps, each with a real gap, and then a still window.
  const swaps = (index: number): [number, number] =>
    index >= 240 ? [1_000, 967] : index % 60 === 59 ? [900, 0] : [33, 0]

  it('lets the gaps of a window swap go after seconds, not after hundreds of pictures', () => {
    expect(report(241, swaps).presentFps).toBeLessThan(27)
    for (const still of [9, 25, 120, 900]) {
      expect(report(240 + still, swaps).presentFps).toBeGreaterThanOrEqual(27)
    }
  })

  type Run = [count: number, heldMs: number, ownMs: number]

  // The same rows are in `the_rate_reads_the_same_in_both_apps` of the native
  // feed (`crates/videorc-preview/src/feed.rs`): Health must read the same.
  it.each<{ name: string; targetFps: number; redrawn?: boolean; runs: Run[]; fps: number }>([
    {
      name: 'a slow display while a resize shows each picture again',
      targetFps: 30,
      redrawn: true,
      runs: [[4, 967, 48]],
      fps: 20.83
    },
    { name: 'pictures a little early', targetFps: 60, runs: [[8, 983, 1]], fps: 60.96 },
    {
      name: 'early pictures and one hitch',
      targetFps: 60,
      runs: [
        [4, 983, 0],
        [2, 983, 17],
        [1, 983, 300]
      ],
      fps: 58.19
    },
    {
      name: 'half of the pictures late',
      targetFps: 30,
      runs: [
        [4, 967, 33],
        [4, 967, 183]
      ],
      fps: 5.85
    },
    {
      name: 'a hitch just under eight seconds ago',
      targetFps: 60,
      runs: [
        [1, 0, 900],
        [480, 0, 16]
      ],
      fps: 56.06
    },
    {
      name: 'a hitch more than eight seconds ago',
      targetFps: 60,
      runs: [
        [1, 0, 900],
        [520, 0, 16]
      ],
      fps: 62.5
    }
  ])('rates $name', ({ targetFps, redrawn, runs, fps }) => {
    let nowMs = 1_000
    let frameId = 0
    let heldTotalMs = 0
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    let last = metrics.record({ frameId, targetFps, heldTotalMs })
    for (const [count, heldMs, ownMs] of runs) {
      for (let index = 0; index < count; index += 1) {
        const shownAtMs = nowMs
        if (redrawn) {
          nowMs += 10
          metrics.record({ frameId, targetFps, heldTotalMs })
        }
        nowMs = shownAtMs + heldMs + ownMs
        heldTotalMs += heldMs
        frameId += 1
        last = metrics.record({ frameId, targetFps, heldTotalMs })
      }
    }
    expect(last.presentFps).toBeCloseTo(fps, 1)
  })

  it('calls one late picture on a still screen no slow display', () => {
    const numbers = report(60, (index) => [index === 55 ? 1_150 : 1_000, 967])
    expect(numbers.presentFps).toBeGreaterThanOrEqual(27)
  })

  it('still reports a late picture after a held one was shown again', () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    metrics.record({ frameId: 1, heldTotalMs: 0 })
    for (let index = 0; index < 9; index += 1) {
      nowMs += 33
      metrics.record({ frameId: 1, heldTotalMs: 0 })
    }
    // 1150 ms for a picture held for 967: the next one came 150 ms late.
    nowMs += 703 + 150
    expect(metrics.record({ frameId: 2, heldTotalMs: 967 }).intervalP99Ms).toBe(183)
  })

  // The same steps are in `a_held_picture_shown_again_is_no_slow_frame` of the
  // native feed (`crates/videorc-preview/src/feed.rs`).
  it('calls a held picture shown again no slow frame', () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    metrics.record({ frameId: 0, heldTotalMs: 0 })
    for (let picture = 1; picture <= 30; picture += 1) {
      // A resize, 800 ms into the held second.
      nowMs += 800
      const resized = metrics.record({ frameId: picture - 1, heldTotalMs: (picture - 1) * 967 })
      expect(resized.intervalP95Ms ?? 0).toBeLessThanOrEqual(50)
      nowMs += 200
      const next = metrics.record({ frameId: picture, heldTotalMs: picture * 967 })
      expect(next.intervalP95Ms).toBeLessThanOrEqual(50)
    }
  })

  // The same steps are in `a_skipped_picture_takes_no_held_time_with_it` of the
  // native feed (`crates/videorc-preview/src/feed.rs`).
  it.each([2, 8, 30])(
    'loses no held time with a skipped picture after %i still seconds',
    (still) => {
      let nowMs = 1_000
      let heldTotalMs = 0
      const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
      metrics.record({ frameId: 0, heldTotalMs })
      for (let frameId = 1; frameId <= still; frameId += 1) {
        nowMs += 1_000
        heldTotalMs += 967
        metrics.record({ frameId, heldTotalMs })
      }
      // It moves after most of a second. Nobody shows that picture.
      nowMs += 900
      heldTotalMs += 867
      let longestMs = 0
      for (let frameId = still + 2; frameId < still + 200; frameId += 1) {
        nowMs += 33
        const shown = metrics.record({ frameId, heldTotalMs })
        expect(shown.presentFps).toBeGreaterThanOrEqual(27)
        longestMs = Math.max(longestMs, shown.intervalP99Ms ?? 0)
      }
      // One skipped picture is one late frame, no more.
      expect(longestMs).toBe(66)
    }
  )

  // As `a_new_backend_counts_its_held_time_from_nothing` of the native feed.
  it("counts a new backend's held time from nothing", () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    metrics.record({ frameId: 900, heldTotalMs: 60_000 })
    nowMs += 500
    expect(metrics.record({ frameId: 1, heldTotalMs: 467 }).intervalP99Ms).toBe(33)
    nowMs += 1_000
    expect(metrics.record({ frameId: 2, heldTotalMs: 467 + 967 }).intervalP99Ms).toBe(33)
  })

  // The same steps are in `a_picture_that_says_no_hold_hides_no_stall_after_it`
  // of the native feed.
  it.each([60_000, undefined])(
    'hides no stall after a picture that says no hold (%s)',
    (before) => {
      let nowMs = 1_000
      const gaps = new NativePreviewOwnGaps()
      const show = (frameId: number, gapMs: number, heldTotalMs?: number) =>
        gaps.record({ frameId, heldTotalMs }, (nowMs += gapMs))
      show(1, 0, before)
      expect(show(2, 33)).toBe(33)
      expect(show(3, 33)).toBe(33)
      expect(show(4, 5_000, 60_000)).toBe(5_000)
      // Held again, and then a new backend.
      expect(show(5, 1_000, 60_967)).toBe(33)
      expect(show(6, 33, 0)).toBe(33)
    }
  )

  it('takes the hold off for presents that name no frame', () => {
    let nowMs = 1_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    metrics.record({ heldTotalMs: 0 })
    nowMs += 1_000
    expect(metrics.record({ heldTotalMs: 967 }).intervalP95Ms).toBe(33)
  })

  it('never lets a clock that steps back hide a stall', () => {
    let nowMs = 10_000
    const metrics = new NativePreviewPresentMetrics(() => nowMs, 0)
    metrics.record({ frameId: 1, heldTotalMs: 0 })
    nowMs -= 5_000
    metrics.record({ frameId: 1, heldTotalMs: 0 })
    // Held for 33 ms on purpose, and 150 ms late.
    nowMs += 183
    expect(metrics.record({ frameId: 2, heldTotalMs: 33 }).intervalP95Ms).toBe(150)
  })
})
