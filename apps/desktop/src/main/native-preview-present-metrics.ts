export interface NativePreviewPresentMetricInput {
  frameId?: number
  /**
   * How long the compositor's run had held pictures on purpose, in all. A picture
   * that says nothing leaves the total known so far.
   */
  heldTotalMs?: number
  /** The rate the compositor draws at. */
  targetFps?: number
  frameAgeMs?: number
  compositorUpdatedAt?: string
}

export interface NativePreviewPresentMetricSnapshot {
  presentFps?: number
  intervalP95Ms?: number
  intervalP99Ms?: number
  inputToPresentLatencyMs?: number
  inputToPresentLatencyP50Ms?: number
  inputToPresentLatencyP95Ms?: number
  inputToPresentLatencyP99Ms?: number
}

const SAMPLE_LIMIT = 900
/**
 * The rate reported to Health covers this long. A still screen gets one picture
 * a second, so over the last 900 the gaps of a window swap stayed in the rate
 * for minutes, and Health said "Slow display".
 */
const PRESENT_RATE_WINDOW_MS = 8_000
/** The compositor's lowest rate, for a frame that names none. */
const LOWEST_TARGET_FPS = 30

/**
 * The gaps a presenter answers for: from the first time a picture was shown to
 * the first time the next one was, less the time the compositor held the first
 * on purpose. A still screen gets one picture
 * a second, and Health read that second as "Slow frames". The time comes with
 * each picture, so a presenter that stalls still shows it.
 */
export class NativePreviewOwnGaps {
  private last:
    | { presentedAtMs: number; frameId?: number; shownAtMs: number; heldTotalMs?: number }
    | undefined
  /**
   * Each picture of the last seconds, for the rate: from the first time the one
   * before it was shown to the first time this one was. The same picture shown
   * again (a resize) is no new one.
   */
  private rated: { atMs: number; ownMs: number; heldMs: number }[] = []
  private targetFps = 0

  /** The gap this present ends: none for the first one, or a picture shown again. */
  record(
    input: Pick<NativePreviewPresentMetricInput, 'frameId' | 'heldTotalMs' | 'targetFps'>,
    nowMs: number
  ): number | undefined {
    const last = this.last
    const clockWentBack = last !== undefined && nowMs < last.presentedAtMs
    const again =
      last !== undefined && input.frameId !== undefined && last.frameId === input.frameId
    this.targetFps = input.targetFps ?? this.targetFps
    const lastHeldTotalMs = last?.heldTotalMs
    const heldTotalMs = input.heldTotalMs ?? lastHeldTotalMs
    this.last = {
      presentedAtMs: nowMs,
      frameId: input.frameId,
      // Never later than `presentedAtMs`, or the hold would grow by the difference.
      shownAtMs: again && !clockWentBack ? last.shownAtMs : nowMs,
      heldTotalMs
    }
    if (clockWentBack) {
      this.rated = []
    }
    if (!last || clockWentBack || again) {
      return undefined
    }
    const gapMs = nowMs - last.shownAtMs
    // What came on top since the last picture shown, whatever was skipped in
    // between. A lower total is a new run's, all of it held since then.
    const heldSinceMs =
      heldTotalMs === undefined || lastHeldTotalMs === undefined
        ? 0
        : heldTotalMs >= lastHeldTotalMs
          ? heldTotalMs - lastHeldTotalMs
          : heldTotalMs
    const heldMs = Math.min(gapMs, heldSinceMs)
    const ownMs = gapMs - heldMs
    this.rated.push({ atMs: nowMs, ownMs, heldMs })
    while (nowMs - this.rated[0].atMs >= PRESENT_RATE_WINDOW_MS) {
      this.rated.shift()
    }
    return ownMs
  }

  /**
   * Pictures shown on time, per second, over the last seconds. A held picture
   * was on time at every tick it was held for, so that time counts as pictures
   * at the usual gap. Left out instead, one late picture weighed as much as a
   * second of a still screen. The native feed counts the same way
   * (`Telemetry::own_rate`), and the tests of both hold the same numbers.
   */
  presentFps(): number | undefined {
    const ownMs = this.rated.map((picture) => picture.ownMs).sort((left, right) => left - right)
    const heldMs = this.rated.reduce((sum, picture) => sum + picture.heldMs, 0)
    const spanMs = ownMs.reduce((sum, own) => sum + own, heldMs)
    if (spanMs <= 0) {
      return undefined
    }
    // Never counted faster than the compositor draws: the usual gap of a still
    // screen is a few ms when its pictures come a little early.
    const tickMs = 1000 / Math.max(this.targetFps, LOWEST_TARGET_FPS)
    const usualMs = Math.max(ownMs[Math.floor(ownMs.length / 2)], tickMs)
    return ((ownMs.length + heldMs / usualMs) * 1000) / spanMs
  }

  reset(): void {
    this.last = undefined
    this.rated = []
    this.targetFps = 0
  }
}

/** Health calls the app busy when the picture on screen is older than this. */
const QUIET_SOURCE_MS = 150
/**
 * Two ages of one capture differ by the time between them, give or take this or a
 * tenth of that time (the native feed's ages are less exact).
 */
const SAME_CAPTURE_MS = 5

/**
 * How old each picture was when it was shown. While a source is quiet (its
 * window closed, or its capture hung) the same capture is shown again, a second
 * older each time, and Health says so. Its next capture ends that: kept, those
 * ages were the P95 of the still window after it for minutes. The native feed
 * counts the same way (`Telemetry::note_latency`).
 */
export class NativePreviewLatencies {
  private samplesMs: number[] = []
  private latest: { atMs: number; latencyMs: number } | undefined
  /** How many of the last samples are one old capture, shown again. */
  private quietSamples = 0

  record(atMs: number, latencyMs: number): void {
    if (!Number.isFinite(latencyMs)) {
      return
    }
    const latest = this.latest
    // Negative when the clock stepped back: nothing says it is a repeat then.
    const passedMs = latest === undefined ? -1 : atMs - latest.atMs
    const again =
      latest !== undefined &&
      passedMs >= 0 &&
      // More than the time passed is no repeat: the app was late.
      Math.abs(latencyMs - latest.latencyMs - passedMs) <= Math.max(SAME_CAPTURE_MS, passedMs / 10)
    this.latest = { atMs, latencyMs }
    if (!again) {
      this.samplesMs.length = Math.max(0, this.samplesMs.length - this.quietSamples)
      this.quietSamples = 0
    } else if (latencyMs > QUIET_SOURCE_MS) {
      this.quietSamples += 1
    }
    recordLimited(this.samplesMs, latencyMs)
  }

  percentile(rank: number): number | undefined {
    return percentile(this.samplesMs, rank)
  }

  reset(): void {
    this.samplesMs = []
    this.latest = undefined
    this.quietSamples = 0
  }
}

export class NativePreviewPresentMetrics {
  private readonly ownGaps = new NativePreviewOwnGaps()
  private presentIntervalsMs: number[] = []
  private readonly inputLatencies = new NativePreviewLatencies()
  private cachedPercentiles:
    | { computedAtMs: number; fields: NativePreviewPresentMetricSnapshot }
    | undefined
  private refreshCount = 0

  constructor(
    private readonly nowMs: () => number = () => Date.now(),
    private readonly percentileCacheTtlMs = 250
  ) {}

  record(
    input: NativePreviewPresentMetricInput
  ): NativePreviewPresentMetricSnapshot & { recordedAtMs: number } {
    const nowMs = this.nowMs()
    const gapMs = this.ownGaps.record(input, nowMs)
    if (gapMs !== undefined) {
      recordLimited(this.presentIntervalsMs, gapMs)
    }

    const inputToPresentLatencyMs = inputLatencyMs(input, nowMs)
    if (inputToPresentLatencyMs !== undefined) {
      this.inputLatencies.record(nowMs, inputToPresentLatencyMs)
    }

    const telemetryFields = this.telemetryFields(nowMs)
    return {
      ...telemetryFields,
      recordedAtMs: nowMs,
      inputToPresentLatencyMs
    }
  }

  get telemetryRefreshCount(): number {
    return this.refreshCount
  }

  reset(): void {
    this.ownGaps.reset()
    this.presentIntervalsMs = []
    this.inputLatencies.reset()
    this.cachedPercentiles = undefined
    this.refreshCount = 0
  }

  private telemetryFields(nowMs: number): NativePreviewPresentMetricSnapshot {
    const cached = this.cachedPercentiles
    if (
      cached &&
      nowMs >= cached.computedAtMs &&
      nowMs - cached.computedAtMs < this.percentileCacheTtlMs
    ) {
      return cached.fields
    }
    const fields = {
      presentFps: this.ownGaps.presentFps(),
      intervalP95Ms: percentile(this.presentIntervalsMs, 0.95),
      intervalP99Ms: percentile(this.presentIntervalsMs, 0.99),
      inputToPresentLatencyP50Ms: this.inputLatencies.percentile(0.5),
      inputToPresentLatencyP95Ms: this.inputLatencies.percentile(0.95),
      inputToPresentLatencyP99Ms: this.inputLatencies.percentile(0.99)
    }
    this.cachedPercentiles = { computedAtMs: nowMs, fields }
    this.refreshCount += 1
    return fields
  }
}

function inputLatencyMs(input: NativePreviewPresentMetricInput, nowMs: number): number | undefined {
  if (typeof input.frameAgeMs !== 'number' || !Number.isFinite(input.frameAgeMs)) {
    return undefined
  }
  const updatedAtMs =
    typeof input.compositorUpdatedAt === 'string' ? Date.parse(input.compositorUpdatedAt) : NaN
  const handoffAgeMs = Number.isFinite(updatedAtMs) ? Math.max(0, nowMs - updatedAtMs) : 0
  return Math.max(0, Math.round(input.frameAgeMs + handoffAgeMs))
}

function recordLimited(samples: number[], value: number): void {
  if (!Number.isFinite(value)) {
    return
  }
  samples.push(value)
  if (samples.length > SAMPLE_LIMIT) {
    samples.splice(0, samples.length - SAMPLE_LIMIT)
  }
}

function percentile(samples: number[], rank: number): number | undefined {
  if (samples.length === 0) {
    return undefined
  }
  const sorted = [...samples].sort((left, right) => left - right)
  return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * rank) - 1))]
}
