import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import {
  CAPTURE_WORKER_MICROPHONE_PATH,
  DIRECTSHOW_MICROPHONE_PATH,
  assertLiveAudioUpdate,
  evaluateAudioBusEvidence,
  evaluateAudioOutputShape,
  evaluateLiveAudioEvidence,
  evaluateRapidBurst,
  evaluateStopRaceUpdate,
  liveAudioEvidenceWindows,
  parseCaptureMediaClock,
  parseFfmpegMaxVolume,
  projectWallTimeToMediaSeconds,
  rendererLaunchSyncSettled,
  selectWindowsDshowCamera,
  selectWindowsDshowMicrophone,
  windowsMicrophonePath
} from './windows-live-audio-gates.mjs'

describe('selectWindowsDshowMicrophone', () => {
  const devices = [
    {
      id: 'microphone:windows-dshow:6d69632d31',
      name: 'Mic 1',
      kind: 'microphone',
      status: 'available'
    },
    {
      id: 'microphone:windows-dshow:6d69632d32',
      name: 'Mic 2',
      kind: 'microphone',
      status: 'available'
    }
  ]

  it('selects an explicitly requested available DirectShow microphone', () => {
    assert.equal(
      selectWindowsDshowMicrophone(devices, 'microphone:windows-dshow:6d69632d32')?.name,
      'Mic 2'
    )
  })

  it('falls back to the first available DirectShow microphone', () => {
    assert.equal(selectWindowsDshowMicrophone(devices)?.name, 'Mic 1')
  })

  it('rejects an explicit unavailable or non-DirectShow microphone', () => {
    assert.throws(
      () => selectWindowsDshowMicrophone(devices, 'microphone:coreaudio:42'),
      /was not available as a Windows DirectShow microphone/
    )
  })
})

describe('selectWindowsDshowCamera', () => {
  const devices = [
    {
      id: 'camera:windows-dshow:63616d2d31',
      name: 'Camera 1',
      kind: 'camera',
      status: 'available'
    },
    {
      id: 'camera:windows-dshow:63616d2d32',
      name: 'Camera 2',
      kind: 'camera',
      status: 'available'
    },
    {
      id: 'camera:windows-dshow:5553422043616d657261~0123456789abcdef',
      name: 'USB Camera (2) · USB port 3a11c902',
      kind: 'camera',
      status: 'available'
    }
  ]

  it('selects an explicit camera or the first available DirectShow camera', () => {
    assert.equal(
      selectWindowsDshowCamera(devices, 'camera:windows-dshow:63616d2d32')?.name,
      'Camera 2'
    )
    assert.equal(
      selectWindowsDshowCamera(
        devices,
        'camera:windows-dshow:5553422043616d657261~0123456789abcdef'
      )?.name,
      'USB Camera (2) · USB port 3a11c902'
    )
    assert.equal(selectWindowsDshowCamera(devices)?.name, 'Camera 1')
  })

  it('rejects an explicit unavailable or non-DirectShow camera', () => {
    assert.throws(
      () => selectWindowsDshowCamera(devices, 'camera:avfoundation-native:42'),
      /was not available as a Windows DirectShow camera/
    )
  })
})

describe('assertLiveAudioUpdate', () => {
  it('accepts only the requested applied state for the active session', () => {
    assert.doesNotThrow(() =>
      assertLiveAudioUpdate(
        {
          applied: true,
          sessionId: 'session-1',
          microphoneGainDb: 6,
          microphoneMuted: false
        },
        { sessionId: 'session-1', microphoneGainDb: 6, microphoneMuted: false }
      )
    )
    assert.throws(
      () =>
        assertLiveAudioUpdate(
          {
            applied: false,
            sessionId: 'session-1',
            microphoneGainDb: 6,
            microphoneMuted: false,
            reasonCode: 'live-audio-control-state-unknown'
          },
          { sessionId: 'session-1', microphoneGainDb: 6, microphoneMuted: false }
        ),
      /was not applied/
    )
  })
})

describe('liveAudioEvidenceWindows', () => {
  it('places analysis after acknowledged filter application and before the next command', () => {
    assert.deepEqual(
      liveAudioEvidenceWindows({
        gainAckSeconds: 12,
        muteAckSeconds: 17,
        unmuteAckSeconds: 22,
        stopSeconds: 27
      }),
      {
        baseline: { startSeconds: 7.5, durationSeconds: 1 },
        gained: { startSeconds: 13, durationSeconds: 1 },
        muted: { startSeconds: 18, durationSeconds: 1 },
        restored: { startSeconds: 23, durationSeconds: 1 }
      }
    )
  })

  it('rejects command timings that leave no stable artifact window', () => {
    assert.throws(
      () =>
        liveAudioEvidenceWindows({
          gainAckSeconds: 2,
          muteAckSeconds: 2.5,
          unmuteAckSeconds: 3,
          stopSeconds: 3.5
        }),
      /stable audio evidence window/
    )
  })
})

describe('evaluateLiveAudioEvidence', () => {
  it('passes a six-decibel gain, digital mute, and restored baseline', () => {
    assert.deepEqual(
      evaluateLiveAudioEvidence({
        baselineDb: -24,
        gainedDb: -18.1,
        mutedDb: Number.NEGATIVE_INFINITY,
        restoredDb: -24.2
      }),
      []
    )
  })

  it('reports weak gain, audible mute, and failed restoration independently', () => {
    const failures = evaluateLiveAudioEvidence({
      baselineDb: -24,
      gainedDb: -22,
      mutedDb: -35,
      restoredDb: -18
    })
    assert.equal(failures.length, 3)
    assert.match(failures.join('\n'), /gain delta/)
    assert.match(failures.join('\n'), /mute window/)
    assert.match(failures.join('\n'), /restored window/)
  })
})

describe('parseFfmpegMaxVolume', () => {
  it('parses finite and silent volumedetect output', () => {
    assert.equal(parseFfmpegMaxVolume('[Parsed_volumedetect] max_volume: -18.4 dB'), -18.4)
    assert.equal(
      parseFfmpegMaxVolume('[Parsed_volumedetect] max_volume: -inf dB'),
      Number.NEGATIVE_INFINITY
    )
  })

  it('rejects output without max_volume evidence', () => {
    assert.throws(() => parseFfmpegMaxVolume('no audio'), /did not report max_volume/)
  })
})

describe('capture media clock', () => {
  it('projects wall-clock acknowledgements onto final media PTS', () => {
    const clock = parseCaptureMediaClock('mediaSeconds=2.500', 10_000)
    assert.deepEqual(clock, { mediaSeconds: 2.5, receivedAtMs: 10_000 })
    assert.equal(projectWallTimeToMediaSeconds(clock, 13_250), 5.75)
  })

  it('rejects missing or invalid clock evidence', () => {
    assert.throws(() => parseCaptureMediaClock('progress=continue', 10_000), /was invalid/)
    assert.throws(
      () => projectWallTimeToMediaSeconds({ mediaSeconds: 0, receivedAtMs: 0 }, 10_000),
      /finite timestamps/
    )
  })
})

describe('windowsMicrophonePath', () => {
  const shape = { code: 'windows-directshow-audio-shape' }

  it('reads the DirectShow path from its shape log', () => {
    assert.equal(
      windowsMicrophonePath({ sessionLogs: [shape], statsSamples: [] }),
      DIRECTSHOW_MICROPHONE_PATH
    )
  })

  it('reads the capture-worker path from an audio-bus frame count', () => {
    assert.equal(
      windowsMicrophonePath({
        sessionLogs: [{ code: 'capture-media-clock-ready' }],
        statsSamples: [{ micCapturedFrames: 0 }, { micCapturedFrames: 4_800 }]
      }),
      CAPTURE_WORKER_MICROPHONE_PATH
    )
  })

  it('answers null until either arrives, and refuses both at once', () => {
    assert.equal(windowsMicrophonePath({ sessionLogs: [], statsSamples: [] }), null)
    assert.equal(windowsMicrophonePath({ statsSamples: [{ micCapturedFrames: null }] }), null)
    assert.throws(
      () =>
        windowsMicrophonePath({ sessionLogs: [shape], statsSamples: [{ micCapturedFrames: 1 }] }),
      /one microphone path/
    )
  })
})

describe('rendererLaunchSyncSettled', () => {
  const telemetry = (requestedCount, settledCount, sessionId = null) => ({
    requestedCount,
    settledCount,
    lastSettled: sessionId ? { requested: { sessionId }, applied: true } : null
  })
  const ring = { state: 'recording', sessionId: 'ring-1' }

  it('is settled at once when nothing runs and nothing is in flight', () => {
    const idle = { recording: { state: 'idle', sessionId: null }, telemetry: telemetry(0, 0) }
    assert.equal(rendererLaunchSyncSettled(idle), true)
  })

  it('waits for the update a running Clips ring is owed', () => {
    // The ring is up, and its one update has not been sent yet (#2963).
    assert.equal(rendererLaunchSyncSettled({ recording: ring, telemetry: telemetry(0, 0) }), false)
    // Still starting: the update is sent once it runs.
    const starting = { state: 'starting', sessionId: 'ring-1' }
    assert.equal(
      rendererLaunchSyncSettled({ recording: starting, telemetry: telemetry(0, 0) }),
      false
    )
    // Starting, and the backend has not given it an id yet.
    assert.equal(
      rendererLaunchSyncSettled({ recording: { state: 'starting' }, telemetry: telemetry(0, 0) }),
      false
    )
    // Sent, not answered.
    assert.equal(rendererLaunchSyncSettled({ recording: ring, telemetry: telemetry(1, 0) }), false)
    // Answered for an earlier ring, not for this one.
    assert.equal(
      rendererLaunchSyncSettled({ recording: ring, telemetry: telemetry(1, 1, 'ring-0') }),
      false
    )
    assert.equal(
      rendererLaunchSyncSettled({ recording: ring, telemetry: telemetry(1, 1, 'ring-1') }),
      true
    )
  })

  it('owes nothing to a session that is stopping or failed', () => {
    for (const state of ['stopping', 'failed', 'idle']) {
      const recording = { state, sessionId: 'ring-1' }
      assert.equal(rendererLaunchSyncSettled({ recording, telemetry: telemetry(0, 0) }), true)
    }
  })

  it('is not settled without telemetry', () => {
    assert.equal(rendererLaunchSyncSettled({ recording: ring }), false)
    assert.equal(rendererLaunchSyncSettled(null), false)
  })
})

describe('evaluateRapidBurst', () => {
  it('keeps the DirectShow bound: one in flight plus the newest', () => {
    const path = DIRECTSHOW_MICROPHONE_PATH
    assert.deepEqual(evaluateRapidBurst({ path, requestDelta: 1, settledDelta: 1 }), [])
    assert.deepEqual(evaluateRapidBurst({ path, requestDelta: 2, settledDelta: 2 }), [])
    assert.match(evaluateRapidBurst({ path, requestDelta: 4, settledDelta: 4 })[0], /sent 4/)
    assert.match(evaluateRapidBurst({ path, requestDelta: 0, settledDelta: 0 })[0], /sent 0/)
  })

  it('lets the audio bus answer every write, and no more', () => {
    const path = CAPTURE_WORKER_MICROPHONE_PATH
    assert.deepEqual(evaluateRapidBurst({ path, requestDelta: 4, settledDelta: 4 }), [])
    assert.deepEqual(evaluateRapidBurst({ path, requestDelta: 2, settledDelta: 2 }), [])
    assert.match(evaluateRapidBurst({ path, requestDelta: 5, settledDelta: 5 })[0], /at most one/)
    assert.match(evaluateRapidBurst({ path, requestDelta: 0, settledDelta: 0 })[0], /sent 0/)
  })

  it('fails an audio-bus burst with an unanswered RPC', () => {
    const failures = evaluateRapidBurst({
      path: CAPTURE_WORKER_MICROPHONE_PATH,
      requestDelta: 4,
      settledDelta: 3
    })
    assert.equal(failures.length, 1)
    assert.match(failures[0], /heard back 3/)
  })
})

describe('evaluateAudioBusEvidence', () => {
  // One reading a second, each seen once, with a healthy coverage reading.
  const samples = (framesPerSecond, seconds, extra = {}) =>
    Array.from({ length: seconds + 1 }, (_, index) => ({
      receivedAtMs: 1_000_000 + index * 1_000,
      micCapturedFrames: 9_600 + index * framesPerSecond,
      micDroppedFrames: 0,
      micCaptureCoverage: 0.99,
      ...extra
    }))

  it('passes a counter that rises at 48 kHz', () => {
    const { failures, evidence } = evaluateAudioBusEvidence(samples(48_000, 20))
    assert.deepEqual(failures, [])
    assert.equal(evidence.samples, 21)
    assert.equal(evidence.spanSeconds, 20)
    assert.equal(evidence.framesPerSecond, 48_000)
    assert.equal(evidence.startSeconds, 0)
    assert.equal(evidence.staleSeconds, 0)
    assert.equal(evidence.lowestCoverage, 0.99)
  })

  it('fails too little evidence without judging the rate', () => {
    assert.match(evaluateAudioBusEvidence([]).failures[0], /0 frame counts/)
    assert.match(evaluateAudioBusEvidence(samples(48_000, 3)).failures[0], /need at least 5s/)
    assert.equal(evaluateAudioBusEvidence(samples(48_000, 3)).failures.length, 1)
  })

  it('fails a stalled or slow bus', () => {
    assert.match(evaluateAudioBusEvidence(samples(0, 20)).failures[0], /did not rise/)
    assert.match(evaluateAudioBusEvidence(samples(40_000, 20)).failures[0], /40000 frames\/s/)
    assert.deepEqual(evaluateAudioBusEvidence(samples(46_000, 20)).failures, [])
  })

  // One reading a second, repeated by the stats events in between (#2963).
  // The bus reads zero until `startAt` and stops rising after `stopAfter`.
  const repeated = (seconds, { repeats = 6, startAt = 0, stopAfter = seconds } = {}) =>
    Array.from({ length: seconds * repeats + 1 }, (_, index) => {
      const second = Math.min(Math.floor(index / repeats), stopAfter)
      return {
        receivedAtMs: 1_000_000 + Math.round((index * 1_000) / repeats),
        micCapturedFrames: Math.max(0, second - startAt) * 48_000,
        micDroppedFrames: 0,
        micCaptureCoverage: 0.99
      }
    })

  it('measures the rate between readings, not their repeats', () => {
    // The last reading is five repeats old at the end: counted to the end, a
    // three-second session would read 2 s of frames over 2.8 s.
    const short = repeated(3).slice(0, -1)
    const { failures, evidence } = evaluateAudioBusEvidence(short, { minSpanSeconds: 0.5 })
    assert.deepEqual(failures, [])
    assert.equal(evidence.readings, 2)
    assert.equal(evidence.framesPerSecond, 48_000)
    assert.ok(evidence.staleSeconds > 0.8)
  })

  it('fails a bus that stops part way, however good its rate was', () => {
    const { failures, evidence } = evaluateAudioBusEvidence(repeated(20, { stopAfter: 12 }))
    assert.equal(evidence.framesPerSecond, 48_000)
    assert.match(failures[0], /did not rise for the last 8\.0s/)
  })

  it('holds the last reading against Stop, not against the last report', () => {
    // Healthy readings for six seconds, then no report at all until Stop.
    const early = samples(48_000, 6)
    assert.deepEqual(evaluateAudioBusEvidence(early, { endAtMs: 1_006_500 }).failures, [])
    const { failures, evidence } = evaluateAudioBusEvidence(early, { endAtMs: 1_020_000 })
    assert.equal(evidence.staleSeconds, 14)
    assert.match(failures[0], /did not rise for the last 14\.0s/)
  })

  it('fails a bus that reads zero for most of the session', () => {
    const lastSecond = evaluateAudioBusEvidence(repeated(20, { startAt: 18 }))
    assert.match(lastSecond.failures[0], /rose for only 1\.0s/)
    assert.match(lastSecond.failures[1], /did not start capturing for the first 19\.0s/)
    const lateStart = evaluateAudioBusEvidence(repeated(20, { startAt: 12 }))
    assert.equal(lateStart.evidence.framesPerSecond, 48_000)
    assert.deepEqual(lateStart.failures.length, 1)
    assert.match(lateStart.failures[0], /did not start capturing for the first 13\.0s/)
  })

  it('fails a counter that goes backwards, whatever the overall rate', () => {
    const reset = samples(48_000, 20)
    reset[1].micCapturedFrames = reset[2].micCapturedFrames + 24_000
    const { failures, evidence } = evaluateAudioBusEvidence(reset)
    assert.equal(evidence.framesPerSecond, 48_000)
    assert.match(failures[0], /went backwards, to 105600/)
    assert.equal(evidence.backwardsAtSeconds, 2)
    assert.equal(evaluateAudioBusEvidence(samples(48_000, 20)).evidence.backwardsAtSeconds, null)
  })

  it('does not judge a rate between two readings in the same millisecond', () => {
    const together = [
      { receivedAtMs: 1_000_000, micCapturedFrames: 48_000, micCaptureCoverage: 0.99 },
      { receivedAtMs: 1_000_000, micCapturedFrames: 96_000, micCaptureCoverage: 0.99 }
    ]
    const { failures, evidence } = evaluateAudioBusEvidence(together, { minSpanSeconds: 0 })
    assert.equal(evidence.framesPerSecond, null)
    assert.equal(failures.length, 1)
    assert.match(failures[0], /rose for only 0\.0s/)
  })

  it('fails a coverage reading under the gap line', () => {
    const gapped = samples(48_000, 20)
    gapped[15].micCaptureCoverage = 0.82
    const { failures, evidence } = evaluateAudioBusEvidence(gapped)
    assert.equal(evidence.lowestCoverage, 0.82)
    assert.match(failures[0], /coverage fell to 0\.82/)
  })

  it('needs a coverage reading unless the session is shorter than the warm-up', () => {
    const unread = samples(48_000, 20, { micCaptureCoverage: null })
    assert.match(evaluateAudioBusEvidence(unread).failures[0], /no microphone capture coverage/)
    assert.deepEqual(evaluateAudioBusEvidence(unread, { requireCoverage: false }).failures, [])
  })
})

describe('evaluateAudioOutputShape', () => {
  it('holds the output track to 48 kHz stereo', () => {
    assert.deepEqual(evaluateAudioOutputShape([{ sampleRate: 48_000, channels: 2 }]), [])
    assert.match(evaluateAudioOutputShape([{ sampleRate: 44_100, channels: 2 }])[0], /44100 Hz/)
    assert.match(evaluateAudioOutputShape([{ sampleRate: 48_000, channels: 1 }])[0], /1 channels/)
    assert.match(evaluateAudioOutputShape([])[0], /unknown Hz/)
  })
})

describe('evaluateStopRaceUpdate', () => {
  const requested = { sessionId: 'session-1', microphoneGainDb: -6, microphoneMuted: false }

  it('accepts an update that landed before Stop took the session', () => {
    assert.deepEqual(evaluateStopRaceUpdate({ ...requested, applied: true }, requested), [])
  })

  it('accepts a refusal because the session is ending or gone', () => {
    for (const reasonCode of ['session-ended', 'no-active-session']) {
      assert.deepEqual(
        evaluateStopRaceUpdate({ ...requested, applied: false, reasonCode }, requested),
        []
      )
    }
  })

  it('fails any other answer, and an applied update with the wrong values', () => {
    assert.match(
      evaluateStopRaceUpdate(
        { ...requested, applied: false, reasonCode: 'live-audio-control-unavailable' },
        requested
      )[0],
      /neither applied nor refused/
    )
    assert.match(evaluateStopRaceUpdate(null, requested)[0], /neither applied nor refused/)
    assert.match(
      evaluateStopRaceUpdate({ ...requested, microphoneGainDb: 0, applied: true }, requested)[0],
      /was not applied as requested/
    )
  })
})
