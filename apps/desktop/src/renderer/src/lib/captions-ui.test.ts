import { describe, expect, it } from 'vitest'

import type { CaptionsUpdate } from '@/lib/backend'
import {
  appendCaptionLine,
  CAPTION_PREVIEW_MAX_SIDE,
  captionPreviewCanvas,
  captionDwellMs,
  captionLineAboveFloor,
  captionOverlayKey,
  captionOverlayTargetPlan,
  captionSessionFloor,
  captionStripLines,
  captionsHaveATake,
  captionsBarRunning,
  captionsStopStep,
  CAPTIONS_STOP_RETRY_MS,
  captionsStatusIsActive,
  decideCaptionsRuntimeIntent,
  decideOverlayPush,
  LatestWinsScheduler,
  latestFinalCaptionText
} from './captions-ui'

const update = (seq: number, overrides: Partial<CaptionsUpdate> = {}): CaptionsUpdate => ({
  sessionClientId: 'captions-session-a',
  seq,
  text: `line ${seq}`,
  chunkSeconds: 3,
  ...overrides
})

describe('captionPreviewCanvas', () => {
  it('draws 960 wide at the video aspect, at least 360 tall', () => {
    expect(captionPreviewCanvas({ width: 1920, height: 1080 })).toEqual({ width: 960, height: 540 })
    expect(captionPreviewCanvas({ width: 1080, height: 1920 })).toEqual({
      width: 960,
      height: 1707
    })
    expect(captionPreviewCanvas({ width: 3840, height: 640 })).toEqual({ width: 960, height: 360 })
  })

  // capture.ts allows a custom portrait 360..2160 wide and 640..3840 tall, so
  // 360x1920 is valid: 960 wide would be 5120 tall, past the backend's 4096.
  it('fits a narrow portrait video inside the backend limit at the same aspect', () => {
    expect(CAPTION_PREVIEW_MAX_SIDE).toBe(4096)
    expect(captionPreviewCanvas({ width: 360, height: 1920 })).toEqual({ width: 768, height: 4096 })
    expect(captionPreviewCanvas({ width: 360, height: 3840 })).toEqual({ width: 384, height: 4096 })
    for (const width of [360, 400, 720, 1080, 2160]) {
      for (const height of [640, 1280, 1920, 2560, 3840]) {
        const canvas = captionPreviewCanvas({ width, height })
        expect(canvas.width).toBeLessThanOrEqual(CAPTION_PREVIEW_MAX_SIDE)
        expect(canvas.height).toBeLessThanOrEqual(CAPTION_PREVIEW_MAX_SIDE)
        expect(Number.isInteger(canvas.width) && Number.isInteger(canvas.height)).toBe(true)
      }
    }
  })
})

describe('appendCaptionLine', () => {
  it('appends in order, replaces same-seq updates, drops older seqs', () => {
    let lines: CaptionsUpdate[] = []
    lines = appendCaptionLine(lines, update(1))
    lines = appendCaptionLine(lines, update(2, { kind: 'partial', text: 'hel' }))
    // Streaming: the same utterance refines partial → partial → final.
    lines = appendCaptionLine(lines, update(2, { kind: 'partial', text: 'hello there' }))
    lines = appendCaptionLine(lines, update(2, { kind: 'final', text: 'Hello there.' }))
    lines = appendCaptionLine(lines, update(1))
    expect(lines.map((line) => line.seq)).toEqual([1, 2])
    expect(lines.at(-1)?.text).toBe('Hello there.')
    expect(lines.at(-1)?.kind).toBe('final')
  })

  it('resets the buffer when a new caption session starts', () => {
    let lines = [update(5)]
    lines = appendCaptionLine(lines, update(1, { sessionClientId: 'captions-session-b' }))
    expect(lines).toHaveLength(1)
    expect(lines[0]?.sessionClientId).toBe('captions-session-b')
  })

  it('ignores empty text and caps the buffer', () => {
    let lines: CaptionsUpdate[] = []
    lines = appendCaptionLine(lines, update(1, { text: '   ' }))
    expect(lines).toHaveLength(0)
    for (let seq = 1; seq <= 60; seq += 1) {
      lines = appendCaptionLine(lines, update(seq), 50)
    }
    expect(lines).toHaveLength(50)
    expect(lines.at(0)?.seq).toBe(11)
    expect(lines.at(-1)?.seq).toBe(60)
  })
})

describe('captionStripLines', () => {
  it('returns only the most recent lines', () => {
    const lines = [update(1), update(2), update(3), update(4)]
    expect(captionStripLines(lines, 2).map((line) => line.seq)).toEqual([3, 4])
  })

  it('selects settled text for aria-live and ignores the latest partial', () => {
    const lines = [
      update(1, { kind: 'final', text: 'Settled.' }),
      update(2, { kind: 'partial', text: 'Still changing' })
    ]
    expect(latestFinalCaptionText(lines)).toBe('Settled.')
    expect(latestFinalCaptionText([lines[1]!])).toBeUndefined()
  })
})

describe('caption runtime helpers', () => {
  it('recognizes both the new state machine and the rolling Alpha live state', () => {
    expect(captionsStatusIsActive({ state: 'starting' })).toBe(true)
    expect(captionsStatusIsActive({ state: 'listening' })).toBe(true)
    expect(captionsStatusIsActive({ state: 'reconnecting' })).toBe(true)
    expect(captionsStatusIsActive({ state: 'degraded' })).toBe(true)
    expect(captionsStatusIsActive({ state: 'live' })).toBe(true)
    expect(captionsStatusIsActive({ state: 'ready' })).toBe(false)
  })

  // Guest captions: a muted host's session rests in `ready` while the guests'
  // captions-only stream keeps captioning the talk show.
  it('keeps the on-air bar for guest lines in a room, never when captions are off or blocked', () => {
    const guest = update(1, { sessionClientId: 'guests-abc' })
    const host = update(1, { sessionClientId: 'captions-abc' })
    expect(captionsBarRunning({ status: { state: 'live' }, latest: host, roomOpen: false })).toBe(
      true
    )
    expect(captionsBarRunning({ status: { state: 'ready' }, latest: guest, roomOpen: true })).toBe(
      true
    )
    expect(captionsBarRunning({ status: { state: 'ready' }, latest: host, roomOpen: true })).toBe(
      false
    )
    expect(captionsBarRunning({ status: { state: 'ready' }, latest: guest, roomOpen: false })).toBe(
      false
    )
    for (const state of ['idle', 'blocked'] as const)
      expect(captionsBarRunning({ status: { state }, latest: guest, roomOpen: true })).toBe(false)
  })

  it('bounds caption dwell between two and six seconds', () => {
    expect(captionDwellMs('Hi')).toBe(2000)
    expect(captionDwellMs('x'.repeat(500))).toBe(6000)
  })

  it('counts a recording, a livestream or a room, never Clips alone', () => {
    expect(captionsHaveATake({ state: 'recording' }, false)).toBe(true)
    expect(captionsHaveATake({ state: 'streaming' }, false)).toBe(true)
    expect(captionsHaveATake({ state: 'idle' }, false)).toBe(false)
    expect(captionsHaveATake({ state: 'recording', replayOnly: true }, false)).toBe(false)
    expect(captionsHaveATake({ state: 'recording', replayOnly: true }, true)).toBe(true)
  })

  it('serializes persisted idle enable into backend Ready intent', () => {
    expect(
      decideCaptionsRuntimeIntent({
        persistedEnabled: true,
        suppressForSession: false,
        captureActive: false,
        status: { state: 'idle', desiredEnabled: false },
        startAttempted: false
      })
    ).toBe('start')
    expect(
      decideCaptionsRuntimeIntent({
        persistedEnabled: true,
        suppressForSession: false,
        captureActive: false,
        status: { state: 'ready', desiredEnabled: true },
        startAttempted: true
      })
    ).toBe('none')
  })

  it.each(['ready', 'blocked', 'error'] as const)(
    'serializes idle disable from %s into backend Idle intent',
    (state) => {
      expect(
        decideCaptionsRuntimeIntent({
          persistedEnabled: false,
          suppressForSession: false,
          captureActive: false,
          status: { state, desiredEnabled: true },
          startAttempted: false
        })
      ).toBe('stop')
    }
  )

  it('starts Ready captions at the next capture and does not spin failed attempts', () => {
    expect(
      decideCaptionsRuntimeIntent({
        persistedEnabled: true,
        suppressForSession: false,
        captureActive: true,
        status: { state: 'ready', desiredEnabled: true },
        startAttempted: false
      })
    ).toBe('start')
    expect(
      decideCaptionsRuntimeIntent({
        persistedEnabled: true,
        suppressForSession: false,
        captureActive: true,
        status: { state: 'blocked', desiredEnabled: true },
        startAttempted: true
      })
    ).toBe('none')
  })
})

describe('captionsStopStep', () => {
  it('asks at once, then once a second until captions are off', () => {
    let step = captionsStopStep({}, { wanted: true, canAsk: true, nowMs: 0 })
    expect(step).toMatchObject({ ask: true, overdue: false, againInMs: CAPTIONS_STOP_RETRY_MS })
    // Its answer (a failure) and other news within the second ask nothing.
    step = captionsStopStep(step.requests, { wanted: true, canAsk: true, nowMs: 20 })
    expect(step).toMatchObject({ ask: false, overdue: false, againInMs: 980 })
    for (let second = 1; second <= 60; second += 1) {
      step = captionsStopStep(step.requests, { wanted: true, canAsk: true, nowMs: second * 1000 })
      expect(step).toMatchObject({ ask: true, overdue: true })
    }
    step = captionsStopStep(step.requests, { wanted: false, canAsk: true, nowMs: 60_100 })
    expect(step).toEqual({ requests: {}, ask: false, overdue: false, againInMs: null })
  })

  it('is overdue while a stop has no answer, and asks nothing twice', () => {
    const asked = captionsStopStep({}, { wanted: true, canAsk: true, nowMs: 0 })
    const waiting = captionsStopStep(asked.requests, { wanted: true, canAsk: false, nowMs: 1000 })
    expect(waiting).toMatchObject({ ask: false, overdue: true, againInMs: null })
    expect(
      captionsStopStep(waiting.requests, { wanted: true, canAsk: true, nowMs: 30_000 }).ask
    ).toBe(true)
  })
})

describe('caption session floor', () => {
  it('captures the newest line identity and gates lines at or below it', () => {
    const floor = captionSessionFloor([update(3), update(7)])
    expect(floor).toEqual({ sessionClientId: 'captions-session-a', seq: 7 })
    // Late transcript of PREVIOUS-video audio (same caption session, in-flight
    // seq assigned before the boundary) must be rejected.
    expect(captionLineAboveFloor(update(7), floor)).toBe(false)
    expect(captionLineAboveFloor(update(8), floor)).toBe(true)
    // A restarted caption session is always fresh.
    expect(captionLineAboveFloor(update(1, { sessionClientId: 'captions-session-b' }), floor)).toBe(
      true
    )
  })

  it('is null (gates nothing) for an empty buffer', () => {
    expect(captionSessionFloor([])).toBeNull()
    expect(captionLineAboveFloor(update(1), null)).toBe(true)
  })
})

describe('decideOverlayPush', () => {
  const base = {
    burnIn: true,
    captionsRunning: true,
    sessionActive: true,
    latest: update(8),
    floor: { sessionClientId: 'captions-session-a', seq: 5 },
    pushedKey: null,
    busy: false
  }

  it('pushes a fresh line once, then goes quiet until the text evolves', () => {
    const first = decideOverlayPush(base)
    expect(first.action).toBe('push')
    expect(decideOverlayPush({ ...base, pushedKey: first.key }).action).toBe('none')
    expect(
      decideOverlayPush({
        ...base,
        pushedKey: first.key,
        latest: update(8, { text: 'line 8 refined' })
      }).action
    ).toBe('push')
  })

  it('repushes the same text when style, revision, dimensions, or placement changes', () => {
    const firstKey = captionOverlayKey(update(8), {
      styleId: 'glass',
      styleRevision: 1,
      position: 'bottom',
      textSize: 'm',
      canvasWidth: 1920,
      canvasHeight: 1080,
      outputLeg: 'stream'
    })
    const nextKey = captionOverlayKey(update(8), {
      styleId: 'classic',
      styleRevision: 2,
      position: 'top',
      textSize: 'l',
      canvasWidth: 3840,
      canvasHeight: 2160,
      outputLeg: 'recording'
    })
    expect(decideOverlayPush({ ...base, candidateKey: firstKey, pushedKey: firstKey }).action).toBe(
      'none'
    )
    expect(decideOverlayPush({ ...base, candidateKey: nextKey, pushedKey: firstKey }).action).toBe(
      'push'
    )
  })

  it('does not repush a final that has expired during silence', () => {
    expect(
      decideOverlayPush({
        ...base,
        expiredLineId: `${base.latest.sessionClientId}:${base.latest.seq}`
      }).action
    ).toBe('none')
  })

  it('REGRESSION (carry-over bug): never re-pushes the previous video at the next session start', () => {
    // Video 1 ends: overlay cleared, pushedKey null — but the previous
    // video's last line is still the newest buffer entry. Video 2 starts with
    // the floor recorded at the boundary: that line must NOT be pushed.
    const decision = decideOverlayPush({
      ...base,
      latest: update(5),
      floor: { sessionClientId: 'captions-session-a', seq: 5 },
      pushedKey: null
    })
    expect(decision.action).toBe('none')
  })

  it('clears the bar (once) when burn-in, captions, or the session stops', () => {
    expect(decideOverlayPush({ ...base, sessionActive: false, pushedKey: '5:x' }).action).toBe(
      'clear'
    )
    expect(decideOverlayPush({ ...base, burnIn: false, pushedKey: null }).action).toBe('none')
    expect(decideOverlayPush({ ...base, captionsRunning: false, pushedKey: '5:x' }).action).toBe(
      'clear'
    )
  })

  it('stays quiet while a rasterize round-trip is in flight or there is no line', () => {
    expect(decideOverlayPush({ ...base, busy: true }).action).toBe('none')
    expect(decideOverlayPush({ ...base, latest: undefined }).action).toBe('none')
  })
})

describe('captionOverlayTargetPlan', () => {
  const base = {
    recordingVideo: { width: 3840, height: 2160 },
    streamVideo: { width: 1920, height: 1080 }
  }

  it('attaches the captions rect for each canvas orientation (plan 164)', () => {
    const captionsLayout = {
      horizontal: { x: 0.1, y: 0.7, w: 0.8, h: 0.2 },
      vertical: { x: 0.2, y: 0.6, w: 0.6, h: 0.1 },
      showOnStream: true,
      showInRecording: false
    }
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'stream',
        recordEnabled: true,
        streamEnabled: true,
        verticalLeg: { width: 1080, height: 1920 },
        captionsLayout
      })
    ).toEqual([
      {
        target: 'primary',
        outputLeg: 'stream',
        canvasWidth: 3840,
        canvasHeight: 2160,
        rect: captionsLayout.horizontal
      },
      {
        target: 'auxiliary',
        outputLeg: 'stream',
        canvasWidth: 1080,
        canvasHeight: 1920,
        rect: captionsLayout.vertical
      }
    ])
    // Without a layout the legacy plan is unchanged: no rect key at all.
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'stream',
        recordEnabled: false,
        streamEnabled: true
      })
    ).toEqual([{ target: 'primary', outputLeg: 'stream', canvasWidth: 3840, canvasHeight: 2160 }])
  })

  it('rasterizes both legs beside a vertical destination (plan 077)', () => {
    const verticalLeg = { width: 1080, height: 1920 }
    const bothLegs = [
      { target: 'primary', outputLeg: 'stream', canvasWidth: 3840, canvasHeight: 2160 },
      { target: 'auxiliary', outputLeg: 'stream', canvasWidth: 1080, canvasHeight: 1920 }
    ]
    for (const recordEnabled of [true, false]) {
      for (const burnTarget of ['stream', 'both'] as const) {
        expect(
          captionOverlayTargetPlan({
            ...base,
            burnTarget,
            recordEnabled,
            streamEnabled: true,
            verticalLeg
          })
        ).toEqual(bothLegs)
      }
    }
    // Recording-only captions never burn a live leg.
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'recording',
        recordEnabled: true,
        streamEnabled: true,
        verticalLeg
      })
    ).toEqual([])
  })

  it('keeps the 4K source recording clean and maps only the 1080p stream auxiliary', () => {
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'both',
        recordEnabled: true,
        streamEnabled: true
      })
    ).toEqual([
      {
        target: 'auxiliary',
        outputLeg: 'stream',
        canvasWidth: 1920,
        canvasHeight: 1080
      }
    ])
  })

  it('uses primary for the only enabled output and ignores mismatched routing', () => {
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'recording',
        recordEnabled: true,
        streamEnabled: false
      })
    ).toEqual([])
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'stream',
        recordEnabled: true,
        streamEnabled: false
      })
    ).toEqual([])
    expect(
      captionOverlayTargetPlan({
        ...base,
        burnTarget: 'stream',
        recordEnabled: false,
        streamEnabled: true
      })
    ).toEqual([
      {
        target: 'primary',
        outputLeg: 'stream',
        canvasWidth: 3840,
        canvasHeight: 2160
      }
    ])
  })

  it('rasterizes a stream-only overlay at the real primary compositor canvas', () => {
    expect(
      captionOverlayTargetPlan({
        burnTarget: 'stream',
        recordEnabled: false,
        streamEnabled: true,
        recordingVideo: { width: 3840, height: 2160 },
        streamVideo: { width: 1920, height: 1080 }
      })
    ).toEqual([
      {
        target: 'primary',
        outputLeg: 'stream',
        canvasWidth: 3840,
        canvasHeight: 2160
      }
    ])
  })

  it('keeps only the live stream role when split outputs have matching dimensions', () => {
    expect(
      captionOverlayTargetPlan({
        burnTarget: 'both',
        recordEnabled: true,
        streamEnabled: true,
        recordingVideo: { width: 1920, height: 1080 },
        streamVideo: { width: 1920, height: 1080 }
      }).map((entry) => entry.target)
    ).toEqual(['auxiliary'])
  })

  it('keys current and stale style revisions independently for every role', () => {
    const line = update(9, { kind: 'final', text: 'Settled caption.' })
    const targets = captionOverlayTargetPlan({
      ...base,
      burnTarget: 'both',
      recordEnabled: true,
      streamEnabled: true
    })
    const keys = (styleRevision: number) =>
      targets.map((target) =>
        captionOverlayKey(line, {
          styleId: 'glass',
          styleRevision,
          position: 'bottom',
          textSize: 'm',
          canvasWidth: target.canvasWidth,
          canvasHeight: target.canvasHeight,
          outputLeg: target.target
        })
      )

    expect(keys(4)).not.toEqual(keys(5))
    expect(new Set(keys(5)).size).toBe(1)
  })
})

describe('LatestWinsScheduler', () => {
  it('runs the in-flight request and then only the newest queued request', async () => {
    const seen: string[] = []
    let releaseFirst: (() => void) | undefined
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve
    })
    const scheduler = new LatestWinsScheduler<string>(async (value) => {
      seen.push(value)
      if (value === 'partial-1') await firstGate
    })

    scheduler.enqueue('partial-1')
    scheduler.enqueue('partial-2')
    scheduler.enqueue('final')
    releaseFirst?.()
    await scheduler.whenIdle()

    expect(seen).toEqual(['partial-1', 'final'])
  })

  it('continues with the latest request after a worker failure', async () => {
    const seen: string[] = []
    const scheduler = new LatestWinsScheduler<string>(async (value) => {
      seen.push(value)
      if (value === 'bad') throw new Error('render failed')
    })
    scheduler.enqueue('bad')
    scheduler.enqueue('final')
    await scheduler.whenIdle()
    expect(seen.at(-1)).toBe('final')
  })

  it('keeps primary and auxiliary in one atomic latest-wins work item', async () => {
    type Work = { label: string; outputs: Array<'primary' | 'auxiliary'> }
    const seen: string[] = []
    let releaseFirst: (() => void) | undefined
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve
    })
    const scheduler = new LatestWinsScheduler<Work>(async (work) => {
      for (const output of work.outputs) {
        seen.push(`${work.label}-${output}`)
        if (work.label === 'partial' && output === 'primary') await firstGate
      }
    })

    scheduler.enqueue({ label: 'partial', outputs: ['primary', 'auxiliary'] })
    scheduler.enqueue({ label: 'final', outputs: ['primary', 'auxiliary'] })
    releaseFirst?.()
    await scheduler.whenIdle()

    expect(seen).toEqual([
      'partial-primary',
      'partial-auxiliary',
      'final-primary',
      'final-auxiliary'
    ])
  })
})
