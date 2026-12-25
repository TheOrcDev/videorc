import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'

import {
  explainMissingPictures,
  finalBridgeCountersFromEvents,
  missingPicturesLine,
  parseFinalBridgeCounters,
  readFinalBridgeCounters
} from './recording-final-counters.mjs'

const line = ({ skips = 7, gapMs = 2016, oldest = '528ms', leg = '' } = {}) =>
  'Frame accounting: duration 6.0s @ target 60.0 fps (~360 frames); ' +
  'bridge input: 220 (132 fresh, 88 repeat, 0 synthetic) at 17.8 fps; ' +
  `submitted${leg}: 220 (mf 0), coalesced-dropped 1, encoder-dropped 2; ` +
  `output pressure: depth 0 (high-water 16), oldest n/a (high-water ${oldest}), ` +
  `last progress n/a, pressure 9 / recoveries 1 / pre-encode skips ${skips} / ` +
  `schedule gaps ${gapMs}ms, stages encode 0 + fifo 0, encoded-AU drops 3; ` +
  `encoded output${leg}: 220 frames (225010 bytes, 4 errors); ` +
  'encoderBridgeLifecycle liveOuter=0 liveFifo=0 liveResources=0 detached=0 teardownDurationMs=12'

const accounting = (message, sessionId = 'take-1') => ({
  code: 'recording-frame-accounting',
  sessionId,
  message
})

describe('final encoder counters of a take', () => {
  it('reads every counter from the accounting line', () => {
    assert.deepEqual(parseFinalBridgeCounters(line()), {
      separateLegs: false,
      encoderBridgeOutputQueueHighWaterFrames: 16,
      encoderBridgeOutputQueueOldestFrameAgeHighWaterMs: 528,
      encoderBridgeOutputQueueCapacityPressureEvents: 9,
      encoderBridgeOutputPressureRecoveryEvents: 1,
      encoderBridgeOutputPreEncodeSkippedFrames: 7,
      encoderBridgeScheduleSkippedMs: 2016,
      encoderBridgeEncodedAccessUnitDroppedFrames: 3,
      encoderBridgeOutputQueueDroppedFrames: 1,
      encoderBridgeDroppedFrames: 2,
      encoderBridgeEncodedOutputFrames: 220,
      encoderBridgeEncodedOutputErrors: 4
    })
  })

  it('keeps an unmeasured age apart from zero', () => {
    const counters = parseFinalBridgeCounters(line({ oldest: 'n/a' }))
    assert.equal(counters.encoderBridgeOutputQueueOldestFrameAgeHighWaterMs, null)
  })

  it("never passes the recording's own counts off as both encoders' totals", () => {
    const counters = parseFinalBridgeCounters(line({ leg: ' (recording leg)' }))
    assert.equal(counters.separateLegs, true)
    assert.equal(counters.encoderBridgeOutputPreEncodeSkippedFrames, 7)
    assert.equal('encoderBridgeEncodedOutputFrames' in counters, false)
    assert.equal('encoderBridgeDroppedFrames' in counters, false)
    assert.equal(
      explainMissingPictures({
        metrics: { expectedFrames: 355, observedFrames: 220 },
        counters,
        fps: 60
      }),
      null
    )
  })

  it('never reads a changed line as zeros', () => {
    assert.equal(parseFinalBridgeCounters(line().replace(' / schedule gaps 2016ms', '')), null)
    assert.equal(parseFinalBridgeCounters(undefined), null)
  })

  // The Rust test pins the whole line, so the two can't drift apart.
  it('reads the line the backend writes', () => {
    const source = readFileSync(
      new URL('../../crates/videorc-backend/src/diagnostics.rs', import.meta.url),
      'utf8'
    )
    const pinned = source.match(/"(Frame accounting: duration 6\.7s[\s\S]*?)"\n/)?.[1]
    assert.ok(pinned, 'the backend test no longer pins the accounting line')
    const counters = parseFinalBridgeCounters(pinned.replace(/\\\n\s*/g, ''))
    assert.equal(counters?.encoderBridgeOutputPreEncodeSkippedFrames, 7)
    assert.equal(counters?.encoderBridgeScheduleSkippedMs, 2016)
    assert.equal(counters?.encoderBridgeEncodedOutputFrames, 119)
  })

  it("takes the stopped take's line, not another session's", () => {
    const events = [accounting(line({ skips: 1 }), 'ring-2'), accounting(line({ skips: 5 }))]
    assert.equal(
      finalBridgeCountersFromEvents(events, 'take-1').encoderBridgeOutputPreEncodeSkippedFrames,
      5
    )
    assert.equal(finalBridgeCountersFromEvents(events, 'take-9'), null)
    const unnamed = { ...accounting(line()), sessionId: undefined }
    assert.equal(finalBridgeCountersFromEvents([unnamed], 'take-1'), null)
  })

  it('waits for the line, and fails when it never comes', async () => {
    let clock = 0
    let asked = 0
    const wait = {
      sessionId: 'take-1',
      now: () => clock,
      sleep: async (ms) => {
        clock += ms
      }
    }
    const counters = await readFinalBridgeCounters({
      ...wait,
      listHealthEvents: async () => ({ events: ++asked < 3 ? [] : [accounting(line())] })
    })
    assert.equal(counters.encoderBridgeScheduleSkippedMs, 2016)
    assert.equal(asked, 3)

    await assert.rejects(
      readFinalBridgeCounters({ ...wait, listHealthEvents: async () => ({ events: [] }) }),
      /no readable recording-frame-accounting line after Stop/
    )
    await assert.rejects(readFinalBridgeCounters({ ...wait, sessionId: undefined }), /session id/)
  })
})

describe("where a file's missing pictures went", () => {
  const loss = (skips, gapMs, observedFrames = 220) =>
    explainMissingPictures({
      metrics: { expectedFrames: 355, observedFrames },
      counters: {
        encoderBridgeOutputPreEncodeSkippedFrames: skips,
        encoderBridgeScheduleSkippedMs: gapMs
      },
      fps: 60
    })

  it('splits them into skips, stall gaps and what no counter names', () => {
    assert.deepEqual(loss(4, 2016), {
      expected: 355,
      observed: 220,
      missing: 135,
      skipped: 4,
      stallGapMs: 2016,
      stallGapPictures: 121,
      notCounted: 10
    })
    assert.equal(explainMissingPictures({ metrics: {}, counters: {}, fps: 60 }), null)
  })

  it('prints a line only when something was lost or counted', () => {
    assert.equal(
      missingPicturesLine('1080p60', loss(4, 2016)),
      '[matrix:1080p60] pictures: 220 of 355, 135 missing; counted after Stop: ' +
        '4 skipped while the encoder was full, 121 in stall gaps (2016 ms); not counted: 10'
    )
    assert.equal(missingPicturesLine('1080p60', loss(0, 0, 354)), null)
    assert.equal(missingPicturesLine('1080p60', null), null)
  })
})
