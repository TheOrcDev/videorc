// `smoke:rnnoise`'s per-take seed on the GPUI app (smoke-rnnoise-app.mjs).
// Electron's smoke seeds `videorc.captureConfig` through `eval-js`, reloads
// the renderer and patches its WebSocket so no `audio.processing.update`
// leaves it. The GPUI app has no renderer: the Studio smoke handler takes the
// same seed (`studio-capture-configure`, read live, no reload) and holds the
// Studio's live audio sync (`studio-live-audio-hold`), which would otherwise
// send a session the smoke started on the backend the capture config's audio
// and repair a broken startup setting before the first encoded samples.

const NOISE_SUPPRESSION_MODES = new Set(['off', 'rnnoise'])

/**
 * The capture config patch the GPUI Studio merges in for one take: the
 * fields Electron's seed writes, with the take's starting noise
 * suppression and microphone (`null` for the take that attaches it later).
 */
export function rnnoiseCaptureConfigPatch({ mode, microphoneId }) {
  if (!NOISE_SUPPRESSION_MODES.has(mode)) throw new Error(`Unknown noise suppression: ${mode}`)
  if (microphoneId !== null && (typeof microphoneId !== 'string' || !microphoneId))
    throw new Error('The take needs a microphone id or null.')
  return {
    recordEnabled: true,
    streamEnabled: false,
    captions: { enabled: false },
    audio: {
      microphoneGainDb: 0,
      microphoneMuted: false,
      microphoneNoiseSuppression: mode,
      systemAudioEnabled: false
    },
    sources: { testPattern: true, microphoneId }
  }
}

/** `studio-live-audio-hold {held: true}`'s answer: a fresh hold, nothing kept yet. */
export function assertFreshLiveAudioHold(answer) {
  if (answer?.held !== true || !Array.isArray(answer.blockedUpdates))
    throw new Error(`The Studio did not hold its live audio sync: ${JSON.stringify(answer)}`)
  if (answer.blockedUpdates.length !== 0)
    throw new Error(`A fresh live audio hold already kept updates: ${JSON.stringify(answer)}`)
  return answer
}

/**
 * The updates the hold kept during a take (Electron's
 * `blockedRendererUpdates`). The hold must still be on: an app that
 * restarted or released it mid-take could have sent one.
 */
export function heldLiveAudioUpdates(answer) {
  if (answer?.held !== true || !Array.isArray(answer.blockedUpdates))
    throw new Error(`The Studio's live audio hold did not last the take: ${JSON.stringify(answer)}`)
  return answer.blockedUpdates
}
