import type {
  CaptionStyleId,
  CaptionsStatus,
  CaptionsUpdate,
  OverlayItemLayout,
  OverlayRect
} from '@/lib/backend'
import type { CaptionBurnTarget } from '@/lib/capture'
import { overlayOrientationForCanvas } from './overlay-layout'

/** Lines kept for the captions strip / detached window. */
export const MAX_CAPTION_LINES = 50

/** What the Captions page's preview shows before a caption has arrived. */
export const CAPTION_PREVIEW_SAMPLE = 'Your words become clear, live captions.'

/** The longest side the backend draws a page sample at
 * (`overlay_raster::PAGE_SAMPLE_MAX_SIDE`, and `captions.preview.render`'s
 * contract). */
export const CAPTION_PREVIEW_MAX_SIDE = 4096

/** The canvas the Captions page's preview is drawn on (plan 260 S1.2e: by the
 * backend's cue-frame painter): 960 px wide at the video's aspect ratio, at
 * least 360 px tall. A narrow portrait video (360x1920 would be 960x5120)
 * shrinks to fit 4096 px tall at the same aspect ratio. */
export function captionPreviewCanvas(video: { width: number; height: number }): {
  width: number
  height: number
} {
  const width = 960
  const aspect = video.width / Math.max(1, video.height)
  const height = Math.max(360, Math.round(width / aspect))
  if (height <= CAPTION_PREVIEW_MAX_SIDE) return { width, height }
  return {
    width: Math.max(2, Math.round(CAPTION_PREVIEW_MAX_SIDE * aspect)),
    height: CAPTION_PREVIEW_MAX_SIDE
  }
}

/**
 * Append a caption update: streaming PARTIALS (and the final that settles
 * them) REPLACE the line with the same seq; older seqs are dropped
 * (chunked-retry duplicates); a new caption session resets the buffer.
 * Newest line last; capped to MAX_CAPTION_LINES.
 */
export function appendCaptionLine(
  lines: CaptionsUpdate[],
  update: CaptionsUpdate,
  max = MAX_CAPTION_LINES
): CaptionsUpdate[] {
  if (!update.text.trim()) {
    return lines
  }
  const last = lines.at(-1)
  if (last && last.sessionClientId !== update.sessionClientId) {
    return [update]
  }
  if (last && update.seq === last.seq) {
    // The utterance is still evolving (partial → partial → final).
    return [...lines.slice(0, -1), update]
  }
  if (last && update.seq < last.seq) {
    return lines
  }
  return [...lines, update].slice(-max)
}

/** The strip shows the tail of the transcript, most recent lines only. */
export function captionStripLines(lines: CaptionsUpdate[], count = 3): CaptionsUpdate[] {
  return lines.slice(-count)
}

/** Screen readers announce settled cues only; evolving partials remain visual. */
export function latestFinalCaptionText(lines: CaptionsUpdate[]): string | undefined {
  return [...lines].reverse().find((line) => line.kind !== 'partial')?.text
}

export function captionsStatusIsActive(status: CaptionsStatus): boolean {
  return ['starting', 'listening', 'reconnecting', 'degraded', 'live'].includes(status.state)
}

/** Guest captions: the backend's captions-only guest stream names its lines `guests-…`. */
export const GUEST_CAPTION_SESSION_PREFIX = 'guests-'

export function isGuestCaptionLine(line: CaptionsUpdate | undefined): boolean {
  return Boolean(line?.sessionClientId.startsWith(GUEST_CAPTION_SESSION_PREFIX))
}

/**
 * Whether the on-air caption bar runs. The host's provider session decides,
 * except in a talk show room: a muted host's session rests in `ready` while
 * the guests' stream keeps captioning, so a guest line keeps the bar. Off and
 * blocked never run it (the backend refuses those guest lines too).
 */
export function captionsBarRunning(input: {
  status: CaptionsStatus
  latest: CaptionsUpdate | undefined
  roomOpen: boolean
}): boolean {
  if (captionsStatusIsActive(input.status)) return true
  return input.roomOpen && input.status.state === 'ready' && isGuestCaptionLine(input.latest)
}

/**
 * Whether captions have something to listen to: a recording, a livestream or
 * a talk-show room. Never Clips' own buffer: captions send the microphone to
 * a service, and the Captions page promises that only for a take.
 */
export function captionsHaveATake(
  recording: { state: string; replayOnly?: boolean },
  roomOpen: boolean
): boolean {
  return roomOpen || (['recording', 'streaming'].includes(recording.state) && !recording.replayOnly)
}

/**
 * Reconciles persisted caption consent with backend-owned desired intent.
 * Starts are tracked by StudioProvider per toggle/capture/client scope so a
 * blocked provider cannot spin, while an explicit retry edge can try once. A
 * stop is wanted for as long as the backend still means to caption: a stop
 * that failed leaves the microphone going to the service. `captionsStopStep`
 * spaces the asking.
 */
export function decideCaptionsRuntimeIntent(input: {
  persistedEnabled: boolean
  suppressForSession: boolean
  captureActive: boolean
  status: CaptionsStatus
  startAttempted: boolean
}): 'start' | 'stop' | 'none' {
  const shouldEnable = input.persistedEnabled && !input.suppressForSession
  const backendHasIntent = input.status.state !== 'idle' || input.status.desiredEnabled === true

  if (!shouldEnable) {
    return backendHasIntent ? 'stop' : 'none'
  }
  if (captionsStatusIsActive(input.status)) {
    return 'none'
  }
  if (
    input.status.state === 'ready' &&
    input.status.desiredEnabled !== false &&
    !input.captureActive
  ) {
    return 'none'
  }
  return input.startAttempted ? 'none' : 'start'
}

/** How long between two `captions.stop` requests, and how long a stop may take
 * before the page says captions aren't off yet (the app core's `STOP_RETRY`). */
export const CAPTIONS_STOP_RETRY_MS = 1_000

/** When a stop was first wanted, and last asked for. */
export interface CaptionsStopRequests {
  sinceMs?: number
  askedMs?: number
}

export interface CaptionsStopStep {
  requests: CaptionsStopRequests
  /** Send `captions.stop` now. */
  ask: boolean
  /** The stop is overdue: the page says so while the microphone is heard. */
  overdue: boolean
  /** Step again after this long, even if nothing else changes. */
  againInMs: number | null
}

/**
 * `captions.stop`, asked again until the backend says captions are off. One
 * failed request used to be the last one: the page read Off while the
 * microphone kept going to the service. The app core's `StopRequests`.
 */
export function captionsStopStep(
  requests: CaptionsStopRequests,
  input: {
    /** `decideCaptionsRuntimeIntent` says stop. */
    wanted: boolean
    /** Connected, and no caption request is on its way. */
    canAsk: boolean
    nowMs: number
  }
): CaptionsStopStep {
  if (!input.wanted) return { requests: {}, ask: false, overdue: false, againInMs: null }
  const left = (fromMs: number): number =>
    Math.max(0, CAPTIONS_STOP_RETRY_MS - (input.nowMs - fromMs))
  const sinceMs = requests.sinceMs ?? input.nowMs
  const ask = input.canAsk && (requests.askedMs === undefined || left(requests.askedMs) === 0)
  const askedMs = ask ? input.nowMs : requests.askedMs
  // A new connection or an answer steps again on its own.
  const waits = [left(sinceMs), askedMs === undefined ? 0 : left(askedMs)].filter(
    (wait) => wait > 0
  )
  return {
    requests: { sinceMs, askedMs },
    ask,
    overdue: left(sinceMs) === 0,
    againInMs: waits.length > 0 ? Math.min(...waits) : null
  }
}

export function captionLineIdentity(line: CaptionsUpdate): string {
  return `${line.sessionClientId}:${line.seq}`
}

export interface CaptionOverlaySignature {
  styleId: CaptionStyleId
  styleRevision: number
  position: 'top' | 'bottom'
  textSize: 's' | 'm' | 'l'
  canvasWidth: number
  canvasHeight: number
  outputLeg: 'shared' | 'stream' | 'recording' | 'primary' | 'auxiliary'
}

export interface CaptionOverlayTargetPlan {
  target: 'primary' | 'auxiliary'
  outputLeg: 'recording' | 'stream'
  canvasWidth: number
  canvasHeight: number
  /** The captions rect for this canvas's orientation (plan 164); the bar is
   *  rasterized to its width and blitted inside it. */
  rect?: OverlayRect
}

/** Map user-facing outputs to the backend's session-stable compositor roles. */
export function captionOverlayTargetPlan(input: {
  burnTarget: CaptionBurnTarget
  recordEnabled: boolean
  streamEnabled: boolean
  recordingVideo: { width: number; height: number }
  streamVideo: { width: number; height: number }
  /** Portrait canvas of the armed dual-orientation vertical leg. */
  verticalLeg?: { width: number; height: number }
  /** The streamer's captions placement (plan 164); omitted keeps the legacy bar. */
  captionsLayout?: OverlayItemLayout
}): CaptionOverlayTargetPlan[] {
  return captionOverlayTargets(input).map((output) =>
    input.captionsLayout
      ? {
          ...output,
          rect: input.captionsLayout[
            overlayOrientationForCanvas(output.canvasWidth, output.canvasHeight)
          ]
        }
      : output
  )
}

function captionOverlayTargets(input: {
  burnTarget: CaptionBurnTarget
  recordEnabled: boolean
  streamEnabled: boolean
  recordingVideo: { width: number; height: number }
  streamVideo: { width: number; height: number }
  verticalLeg?: { width: number; height: number }
}): CaptionOverlayTargetPlan[] {
  const streamRequested =
    input.streamEnabled && (input.burnTarget === 'stream' || input.burnTarget === 'both')

  // Plan 077: the vertical leg owns the auxiliary output and horizontal
  // viewers share the primary (the recording's canvas), so each gets a bar.
  if (streamRequested && input.verticalLeg) {
    return [
      { target: 'primary', outputLeg: 'stream', ...canvas(input.recordingVideo) },
      { target: 'auxiliary', outputLeg: 'stream', ...canvas(input.verticalLeg) }
    ]
  }

  if (input.recordEnabled && input.streamEnabled) {
    // Recording captions are rendered later into a non-destructive copy. The
    // source recording remains clean, so the only live raster is the split
    // viewer-facing stream leg.
    return streamRequested
      ? [
          {
            target: 'auxiliary' as const,
            outputLeg: 'stream' as const,
            canvasWidth: input.streamVideo.width,
            canvasHeight: input.streamVideo.height
          }
        ]
      : []
  }
  if (streamRequested) {
    return [
      {
        target: 'primary',
        outputLeg: 'stream',
        // Stream-only sessions do not allocate the auxiliary stream canvas:
        // the primary compositor stays at the capture canvas and FFmpeg scales
        // that complete frame to the destination profile. Rasterize at the
        // actual compositor size so text scales with the video instead of
        // becoming a small 1080p island on a 4K primary.
        canvasWidth: input.recordingVideo.width,
        canvasHeight: input.recordingVideo.height
      }
    ]
  }
  return []
}

function canvas(video: { width: number; height: number }) {
  return { canvasWidth: video.width, canvasHeight: video.height }
}

/** Everything that can change pixels belongs in the key. */
export function captionOverlayKey(
  line: CaptionsUpdate,
  signature: CaptionOverlaySignature
): string {
  return [
    captionLineIdentity(line),
    line.text,
    signature.styleId,
    signature.styleRevision,
    signature.position,
    signature.textSize,
    `${signature.canvasWidth}x${signature.canvasHeight}`,
    signature.outputLeg
  ].join(':')
}

/** Readable dwell for a settled line: two seconds minimum, six maximum. */
export function captionDwellMs(text: string): number {
  return Math.min(6000, Math.max(2000, 1800 + text.trim().length * 45))
}

/**
 * Serial, bounded latest-wins work queue. At most one request is rendering and
 * one newest request is pending; intermediate partials are deliberately
 * coalesced, while a final/style update can never be stranded behind a busy ref.
 */
export class LatestWinsScheduler<T> {
  private running = false
  private pending: T | null = null
  private idleResolvers: Array<() => void> = []

  constructor(private readonly worker: (value: T) => Promise<void>) {}

  enqueue(value: T): void {
    this.pending = value
    if (!this.running) {
      void this.drain()
    }
  }

  clearPending(): void {
    this.pending = null
  }

  whenIdle(): Promise<void> {
    if (!this.running && this.pending === null) {
      return Promise.resolve()
    }
    return new Promise((resolve) => this.idleResolvers.push(resolve))
  }

  private async drain(): Promise<void> {
    this.running = true
    try {
      while (this.pending !== null) {
        const next = this.pending
        this.pending = null
        try {
          await this.worker(next)
        } catch {
          // One failed render/push must not strand the newest queued request.
        }
      }
    } finally {
      this.running = false
      const resolvers = this.idleResolvers.splice(0)
      resolvers.forEach((resolve) => resolve())
    }
  }
}

/**
 * Session boundary marker for the caption display state. Captions belong to
 * the video they were spoken in: at each capture-session start the buffer is
 * cleared AND this floor is recorded, so a transcript of PREVIOUS-video audio
 * that arrives late (chunk uploads finish after the boundary) can never show
 * up — or get burned — in the new video. The caption session and its
 * sessionClientId outlive recordings, so seq is the only usable watermark.
 */
export interface CaptionSessionFloor {
  sessionClientId: string
  seq: number
}

export function captionSessionFloor(lines: CaptionsUpdate[]): CaptionSessionFloor | null {
  const last = lines.at(-1)
  return last ? { sessionClientId: last.sessionClientId, seq: last.seq } : null
}

/** A line clears the floor when it starts a new caption session or advances
 * past the last seq seen before the current capture session began. */
export function captionLineAboveFloor(
  line: CaptionsUpdate,
  floor: CaptionSessionFloor | null
): boolean {
  if (!floor || line.sessionClientId !== floor.sessionClientId) {
    return true
  }
  return line.seq > floor.seq
}

/**
 * One decision for the burn-in overlay driver, pure so the two-consecutive-
 * sessions regression is unit-testable: 'clear' takes the bar down (burn off,
 * captions stopped, or no active session), 'push' rasterizes the latest line,
 * 'none' leaves the compositor untouched. A line at or below the session
 * floor is never pushed — re-pushing the previous video's last caption at the
 * next session start is exactly the carry-over bug (2026-07-04).
 */
export function decideOverlayPush(input: {
  burnIn: boolean
  captionsRunning: boolean
  sessionActive: boolean
  latest: CaptionsUpdate | undefined
  floor: CaptionSessionFloor | null
  pushedKey: string | null
  candidateKey?: string
  expiredLineId?: string | null
  /** Legacy caller compatibility; the latest-wins scheduler replaces this gate. */
  busy?: boolean
}): { action: 'push' | 'clear' | 'none'; key: string | null } {
  if (!input.burnIn || !input.captionsRunning || !input.sessionActive) {
    return { action: input.pushedKey !== null ? 'clear' : 'none', key: null }
  }
  if (
    !input.latest ||
    input.busy ||
    !captionLineAboveFloor(input.latest, input.floor) ||
    input.expiredLineId === captionLineIdentity(input.latest)
  ) {
    return { action: 'none', key: input.pushedKey }
  }
  // Streaming partials share a seq while the text evolves — key on both so
  // the live bar refreshes with every refinement.
  const key = input.candidateKey ?? `${input.latest.seq}:${input.latest.text}`
  if (input.pushedKey === key) {
    return { action: 'none', key }
  }
  return { action: 'push', key }
}
