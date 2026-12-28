export function selectWindowsDshowMicrophone(devices, preferredId) {
  const available = (devices ?? []).filter(
    (device) =>
      device?.kind === 'microphone' &&
      device?.status === 'available' &&
      /^microphone:windows-dshow:[0-9a-f]+$/i.test(device.id ?? '')
  )
  if (!preferredId) return available[0] ?? null
  const selected = available.find((device) => device.id === preferredId)
  if (!selected) {
    throw new Error(
      `Requested microphone ${preferredId} was not available as a Windows DirectShow microphone.`
    )
  }
  return selected
}

export function selectWindowsDshowCamera(devices, preferredId) {
  const available = (devices ?? []).filter(
    (device) =>
      device?.kind === 'camera' &&
      device?.status === 'available' &&
      /^camera:windows-dshow:[0-9a-f]+(?:~[0-9a-f]+)?$/i.test(device.id ?? '')
  )
  if (!preferredId) return available[0] ?? null
  const selected = available.find((device) => device.id === preferredId)
  if (!selected) {
    throw new Error(
      `Requested camera ${preferredId} was not available as a Windows DirectShow camera.`
    )
  }
  return selected
}

/** FFmpeg opens the microphone itself and takes live changes as filter commands. */
export const DIRECTSHOW_MICROPHONE_PATH = 'directshow'
/**
 * The capture worker (`ffmpeg-capture.exe`) feeds the session's audio bus
 * (#389). The backend takes this path whenever the worker sits beside
 * FFmpeg, as it does in a packaged app.
 */
export const CAPTURE_WORKER_MICROPHONE_PATH = 'capture-worker'

/** Health events that say the worker's microphone did not carry the session. */
export const CAPTURE_WORKER_FAILURE_CODES = [
  'microphone-capture-worker-fallback',
  'microphone-capture-worker-unavailable'
]

/**
 * Which way a session's microphone reached the output, from what the backend
 * said about that session: the DirectShow shape log, or a frame count from
 * the audio bus in `diagnostics.stats`. `null` until one of them arrives.
 */
export function windowsMicrophonePath({ sessionLogs = [], statsSamples = [] }) {
  const direct = sessionLogs.some((entry) => entry?.code === 'windows-directshow-audio-shape')
  const bus = statsSamples.some((sample) => sample?.micCapturedFrames > 0)
  if (direct && bus) {
    throw new Error(
      'The session reported both a direct DirectShow microphone and audio-bus frames; one session has one microphone path.'
    )
  }
  if (direct) return DIRECTSHOW_MICROPHONE_PATH
  return bus ? CAPTURE_WORKER_MICROPHONE_PATH : null
}

/**
 * Whether the renderer has finished the microphone sync it owes at launch.
 * A Clips ring that runs before the smoke starts anything is a session too,
 * and the renderer sends a session it did not start the microphone state
 * once (`liveAudioProcessingSessionSyncDecision`). Until that update has
 * settled, a baseline read of the renderer's counters is too early: the
 * update would land after it and be counted against the untouched start.
 */
export function rendererLaunchSyncSettled(state) {
  const telemetry = state?.telemetry
  if (!telemetry || telemetry.requestedCount !== telemetry.settledCount) return false
  const recording = state.recording
  // A session that is still starting counts, even before it has an id: its
  // update comes once it runs. One that is stopping or failed is owed none.
  if (!['starting', 'recording', 'streaming'].includes(recording?.state)) return true
  return (
    Boolean(recording.sessionId) &&
    telemetry.lastSettled?.requested?.sessionId === recording.sessionId
  )
}

/**
 * The rapid burst's RPC count. A DirectShow command takes about two seconds,
 * so four writes 20 ms apart must coalesce to the one in flight plus the
 * newest. The audio bus answers in a few milliseconds, so each write may
 * settle before the next: up to one RPC a write, each one answered.
 */
export function evaluateRapidBurst({ path, requestDelta, settledDelta, burstWrites = 4 }) {
  const failures = []
  if (path === DIRECTSHOW_MICROPHONE_PATH) {
    if (!(requestDelta >= 1 && requestDelta <= 2)) {
      failures.push(
        `sent ${requestDelta} live-audio RPCs; expected one in flight plus at most the newest pending state`
      )
    }
    return failures
  }
  if (!(requestDelta >= 1 && requestDelta <= burstWrites)) {
    failures.push(
      `sent ${requestDelta} live-audio RPCs for ${burstWrites} writes; expected at most one a write`
    )
  }
  if (settledDelta !== requestDelta) {
    failures.push(
      `sent ${requestDelta} live-audio RPCs but heard back ${settledDelta}; every RPC must be answered before the newest state counts as settled`
    )
  }
  return failures
}

/**
 * The audio bus's own evidence for one session: its captured-frame counter
 * must rise at the bus's sample rate from the session's start to `endAtMs`
 * (Stop), and the backend's coverage reading must stay above its gap line.
 *
 * The backend reads the counter once a second, and every `diagnostics.stats`
 * event in between repeats the last reading. So the rate is measured between
 * the first sightings of two readings (a repeat is up to a second stale, and
 * counting it would make a healthy bus look slow). A bus whose first reading
 * comes more than `maxStaleSeconds` after its first report, or whose last
 * one comes more than that before the end, did not capture the whole session.
 *
 * Coverage has a three-second warm-up in the backend: a session shorter
 * than that passes `requireCoverage: false`.
 */
export function evaluateAudioBusEvidence(
  samples,
  {
    sampleRate = 48_000,
    minSpanSeconds = 5,
    rateTolerance = 0.1,
    minCoverage = 0.9,
    maxStaleSeconds = 2.5,
    endAtMs = null,
    requireCoverage = true
  } = {}
) {
  const reported = (samples ?? []).filter(
    (sample) => Number.isFinite(sample?.micCapturedFrames) && Number.isFinite(sample?.receivedAtMs)
  )
  const reportedSeconds =
    reported.length >= 2 ? (reported.at(-1).receivedAtMs - reported[0].receivedAtMs) / 1_000 : 0
  // The first sighting of each reading; a zero is a bus that has not started.
  const counted = reported.filter(
    (sample, index) =>
      sample.micCapturedFrames > 0 &&
      (index === 0 || sample.micCapturedFrames !== reported[index - 1].micCapturedFrames)
  )
  const first = counted[0]
  const last = counted.at(-1)
  const spanSeconds = counted.length >= 2 ? (last.receivedAtMs - first.receivedAtMs) / 1_000 : 0
  const frames = counted.length >= 2 ? last.micCapturedFrames - first.micCapturedFrames : 0
  const endMs = endAtMs ?? reported.at(-1)?.receivedAtMs
  const backwards = reported.find(
    (sample, index) => index > 0 && sample.micCapturedFrames < reported[index - 1].micCapturedFrames
  )
  const coverages = reported
    .map((sample) => sample.micCaptureCoverage)
    .filter((coverage) => Number.isFinite(coverage))
  const evidence = {
    samples: reported.length,
    readings: counted.length,
    reportedSeconds,
    startSeconds: first ? (first.receivedAtMs - reported[0].receivedAtMs) / 1_000 : null,
    spanSeconds,
    capturedFrames: frames,
    framesPerSecond: spanSeconds > 0 ? frames / spanSeconds : null,
    staleSeconds: last ? (endMs - last.receivedAtMs) / 1_000 : null,
    // When the count first went backwards, from the first report; null if never.
    backwardsAtSeconds: backwards
      ? (backwards.receivedAtMs - reported[0].receivedAtMs) / 1_000
      : null,
    droppedFrames: reported.at(-1)?.micDroppedFrames ?? null,
    lowestCoverage: coverages.length > 0 ? Math.min(...coverages) : null
  }
  const failures = []
  if (reported.length < 2 || reportedSeconds < minSpanSeconds) {
    failures.push(
      `the audio bus reported ${reported.length} frame counts over ${reportedSeconds.toFixed(1)}s (need at least ${minSpanSeconds}s)`
    )
    return { failures, evidence }
  }
  if (backwards) {
    failures.push(
      `the audio bus's frame count went backwards, to ${backwards.micCapturedFrames}: a counter only rises`
    )
  }
  if (frames <= 0) {
    failures.push('the audio bus stopped capturing: its frame count did not rise')
    return { failures, evidence }
  }
  if (spanSeconds <= 0 || spanSeconds < minSpanSeconds) {
    failures.push(
      `the audio bus's frame count rose for only ${spanSeconds.toFixed(1)}s (need at least ${minSpanSeconds}s)`
    )
  }
  if (evidence.startSeconds > maxStaleSeconds) {
    failures.push(
      `the audio bus did not start capturing for the first ${evidence.startSeconds.toFixed(1)}s`
    )
  }
  if (evidence.staleSeconds > maxStaleSeconds) {
    failures.push(
      `the audio bus stopped capturing: its frame count did not rise for the last ${evidence.staleSeconds.toFixed(1)}s`
    )
  }
  if (
    evidence.framesPerSecond != null &&
    Math.abs(evidence.framesPerSecond - sampleRate) > sampleRate * rateTolerance
  ) {
    failures.push(
      `the audio bus captured ${evidence.framesPerSecond.toFixed(0)} frames/s, expected ${sampleRate} ± ${(rateTolerance * 100).toFixed(0)}%`
    )
  }
  if (evidence.lowestCoverage == null) {
    if (requireCoverage) {
      failures.push('the backend gave no microphone capture coverage reading for the session')
    }
  } else if (evidence.lowestCoverage < minCoverage) {
    failures.push(
      `microphone capture coverage fell to ${evidence.lowestCoverage.toFixed(2)} (need >= ${minCoverage})`
    )
  }
  return { failures, evidence }
}

/** The output's microphone track, as the DirectShow shape log promised it: 48 kHz stereo. */
export function evaluateAudioOutputShape(audioStreams) {
  const track = audioStreams?.[0]
  if (track?.sampleRate === 48_000 && track?.channels === 2) return []
  return [
    `audio track was ${track?.sampleRate ?? 'unknown'} Hz with ${track?.channels ?? 'unknown'} channels, expected 48000 Hz stereo`
  ]
}

/**
 * A microphone update sent while Stop is running, on the audio bus. The bus
 * applies an update at once, so there is no command in flight to interrupt:
 * the update either lands before Stop takes the session or is refused
 * because the session is ending or gone. Any other answer is a failure.
 */
export function evaluateStopRaceUpdate(update, requested) {
  if (update?.applied === true) {
    try {
      assertLiveAudioUpdate(update, requested)
      return []
    } catch (error) {
      return [error.message]
    }
  }
  if (
    update?.applied === false &&
    ['session-ended', 'no-active-session'].includes(update.reasonCode)
  ) {
    return []
  }
  return [
    `an update sent during Stop was neither applied nor refused as session-ended: ${JSON.stringify(update)}`
  ]
}

export function assertLiveAudioUpdate(result, expected) {
  const matches =
    result?.applied === true &&
    result.sessionId === expected.sessionId &&
    approximatelyEqual(result.microphoneGainDb, expected.microphoneGainDb) &&
    result.microphoneMuted === expected.microphoneMuted
  if (!matches) {
    throw new Error(
      `Live microphone update was not applied as requested: expected=${JSON.stringify(expected)} result=${JSON.stringify(result)}`
    )
  }
}

export function liveAudioEvidenceWindows({
  gainAckSeconds,
  muteAckSeconds,
  unmuteAckSeconds,
  stopSeconds,
  applicationSettleSeconds = 1,
  durationSeconds = 1
}) {
  const windows = {
    baseline: {
      startSeconds: Math.max(0.5, gainAckSeconds - 4.5),
      durationSeconds
    },
    gained: { startSeconds: gainAckSeconds + applicationSettleSeconds, durationSeconds },
    muted: { startSeconds: muteAckSeconds + applicationSettleSeconds, durationSeconds },
    restored: { startSeconds: unmuteAckSeconds + applicationSettleSeconds, durationSeconds }
  }
  const boundaries = [
    ['baseline', windows.baseline, gainAckSeconds],
    ['gained', windows.gained, muteAckSeconds],
    ['muted', windows.muted, unmuteAckSeconds],
    ['restored', windows.restored, stopSeconds]
  ]
  for (const [label, window, boundary] of boundaries) {
    if (
      !Number.isFinite(window.startSeconds) ||
      !Number.isFinite(boundary) ||
      window.startSeconds < 0 ||
      window.startSeconds + window.durationSeconds + 0.2 > boundary
    ) {
      throw new Error(`The ${label} command timing left no stable audio evidence window.`)
    }
  }
  return windows
}

export function evaluateLiveAudioEvidence({
  baselineDb,
  gainedDb,
  mutedDb,
  restoredDb,
  expectedGainDeltaDb = 6,
  gainToleranceDb = 1.5,
  restoreToleranceDb = 1.5,
  audibleFloorDb = -55,
  mutedCeilingDb = -70
}) {
  const failures = []
  if (!Number.isFinite(baselineDb) || baselineDb < audibleFloorDb) {
    failures.push(
      `baseline window was not audible enough for calibration: ${formatDb(baselineDb)} (need >= ${audibleFloorDb} dB)`
    )
  }
  const gainDelta = gainedDb - baselineDb
  if (!Number.isFinite(gainDelta) || Math.abs(gainDelta - expectedGainDeltaDb) > gainToleranceDb) {
    failures.push(
      `gain delta was ${formatDb(gainDelta)}, expected ${expectedGainDeltaDb.toFixed(1)} ± ${gainToleranceDb.toFixed(1)} dB`
    )
  }
  if (Number.isFinite(mutedDb) && mutedDb > mutedCeilingDb) {
    failures.push(
      `mute window remained audible at ${formatDb(mutedDb)} (need <= ${mutedCeilingDb} dB)`
    )
  }
  const restoreDelta = restoredDb - baselineDb
  if (!Number.isFinite(restoreDelta) || Math.abs(restoreDelta) > restoreToleranceDb) {
    failures.push(
      `restored window differed from baseline by ${formatDb(restoreDelta)} (need ± ${restoreToleranceDb.toFixed(1)} dB)`
    )
  }
  return failures
}

export function parseFfmpegMaxVolume(stderr) {
  const match = String(stderr).match(/max_volume:\s*(-?inf|-?\d+(?:\.\d+)?)\s*dB/i)
  if (!match)
    throw new Error(`FFmpeg volumedetect did not report max_volume: ${String(stderr).slice(-500)}`)
  return match[1].toLowerCase() === '-inf' ? Number.NEGATIVE_INFINITY : Number(match[1])
}

export function parseCaptureMediaClock(message, receivedAtMs) {
  const match = String(message).match(/(?:^|\s)mediaSeconds=(\d+(?:\.\d+)?)(?:\s|$)/)
  const mediaSeconds = match ? Number(match[1]) : Number.NaN
  if (
    !Number.isFinite(mediaSeconds) ||
    mediaSeconds < 0 ||
    !Number.isFinite(receivedAtMs) ||
    receivedAtMs <= 0
  ) {
    throw new Error(`Capture media clock evidence was invalid: ${String(message)}`)
  }
  return { mediaSeconds, receivedAtMs }
}

export function projectWallTimeToMediaSeconds(clock, wallTimeMs) {
  if (
    !Number.isFinite(clock?.mediaSeconds) ||
    !Number.isFinite(clock?.receivedAtMs) ||
    clock.receivedAtMs <= 0 ||
    !Number.isFinite(wallTimeMs)
  ) {
    throw new Error('Capture media clock projection requires finite timestamps.')
  }
  return clock.mediaSeconds + (wallTimeMs - clock.receivedAtMs) / 1_000
}

function approximatelyEqual(left, right) {
  return Number.isFinite(left) && Number.isFinite(right) && Math.abs(left - right) <= 0.001
}

function formatDb(value) {
  return `${Number.isFinite(value) ? value.toFixed(1) : '-inf'} dB`
}
