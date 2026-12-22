export interface NativePreviewPresentMetricInput {
  frameId?: number
  /** How long the picture before this one was held on purpose. */
  heldBeforeMs?: number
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

/**
 * The gaps a presenter answers for: between two presents, less the time the
 * compositor held the first picture on purpose. A still screen gets one picture
 * a second, and Health read that second as "Slow frames". The time comes with
 * each picture, so a presenter that stalls still shows it.
 */
export class NativePreviewOwnGaps {
  private last: { presentedAtMs: number; frameId?: number; shownAtMs: number } | undefined
  private recent: { endedAtMs: number; ownMs: number; heldMs: number }[] = []

  /** The gap this present ends, or undefined for the first one. */
  record(
    input: Pick<NativePreviewPresentMetricInput, 'frameId' | 'heldBeforeMs'>,
    nowMs: number
  ): number | undefined {
    const last = this.last
    const clockWentBack = last !== undefined && nowMs < last.presentedAtMs
    const again =
      last !== undefined && input.frameId !== undefined && last.frameId === input.frameId
    this.last = {
      presentedAtMs: nowMs,
      frameId: input.frameId,
      // Never later than `presentedAtMs`, or the hold would grow by the difference.
      shownAtMs: again && !clockWentBack ? last.shownAtMs : nowMs
    }
    if (clockWentBack) {
      this.recent = []
    }
    if (!last || clockWentBack) {
      return undefined
    }
    const gapMs = nowMs - last.presentedAtMs
    // What showing the last picture again already covered is spent.
    const spentMs = last.presentedAtMs - last.shownAtMs
    const heldMs = again ? 0 : Math.min(gapMs, Math.max(0, (input.heldBeforeMs ?? 0) - spentMs))
    this.recent.push({ endedAtMs: nowMs, ownMs: gapMs - heldMs, heldMs })
    while (nowMs - this.recent[0].endedAtMs >= PRESENT_RATE_WINDOW_MS) {
      this.recent.shift()
    }
    return gapMs - heldMs
  }

  /**
   * Pictures shown on time, per second, over the last seconds. A held picture
   * was on time at every tick it was held for, so that time counts as pictures
   * at the usual gap. Left out instead, one late picture weighed as much as a
   * second of a still screen.
   */
  presentFps(): number | undefined {
    const ownMs = this.recent.reduce((sum, gap) => sum + gap.ownMs, 0)
    const usualGapMs =
      percentile(
        this.recent.map((gap) => gap.ownMs),
        0.5
      ) ?? 0
    // No usual gap (every present came early): nothing to measure holds in.
    const heldMs = usualGapMs > 0 ? this.recent.reduce((sum, gap) => sum + gap.heldMs, 0) : 0
    const pictures = this.recent.length + (usualGapMs > 0 ? heldMs / usualGapMs : 0)
    const spanMs = ownMs + heldMs
    return spanMs > 0 ? (pictures * 1000) / spanMs : undefined
  }

  reset(): void {
    this.last = undefined
    this.recent = []
  }
}

export class NativePreviewPresentMetrics {
  private readonly ownGaps = new NativePreviewOwnGaps()
  private presentIntervalsMs: number[] = []
  private inputLatenciesMs: number[] = []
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
      recordLimited(this.inputLatenciesMs, inputToPresentLatencyMs)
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
    this.inputLatenciesMs = []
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
      inputToPresentLatencyP50Ms: percentile(this.inputLatenciesMs, 0.5),
      inputToPresentLatencyP95Ms: percentile(this.inputLatenciesMs, 0.95),
      inputToPresentLatencyP99Ms: percentile(this.inputLatenciesMs, 0.99)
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
