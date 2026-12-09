import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  assertFreshLiveAudioHold,
  heldLiveAudioUpdates,
  rnnoiseCaptureConfigPatch
} from './rnnoise-app-seed.mjs'

test('the GPUI seed writes the fields Electron seeds, for the take', () => {
  assert.deepEqual(
    rnnoiseCaptureConfigPatch({ mode: 'rnnoise', microphoneId: 'microphone:coreaudio:4294967295' }),
    {
      recordEnabled: true,
      streamEnabled: false,
      captions: { enabled: false },
      audio: {
        microphoneGainDb: 0,
        microphoneMuted: false,
        microphoneNoiseSuppression: 'rnnoise',
        systemAudioEnabled: false
      },
      sources: { testPattern: true, microphoneId: 'microphone:coreaudio:4294967295' }
    }
  )
  // The attach take starts with no microphone.
  assert.equal(
    rnnoiseCaptureConfigPatch({ mode: 'off', microphoneId: null }).sources.microphoneId,
    null
  )
  assert.equal(
    rnnoiseCaptureConfigPatch({ mode: 'off', microphoneId: null }).audio.microphoneNoiseSuppression,
    'off'
  )
})

test('the GPUI seed refuses an unknown mode or microphone', () => {
  assert.throws(() => rnnoiseCaptureConfigPatch({ mode: 'on', microphoneId: null }), /Unknown/)
  assert.throws(() => rnnoiseCaptureConfigPatch({ mode: 'off', microphoneId: '' }), /microphone/)
  assert.throws(() => rnnoiseCaptureConfigPatch({ mode: 'off' }), /microphone/)
})

test('a fresh hold is on and has kept nothing', () => {
  const fresh = { held: true, blockedUpdates: [] }
  assert.equal(assertFreshLiveAudioHold(fresh), fresh)
  assert.throws(() => assertFreshLiveAudioHold({ held: false, blockedUpdates: [] }), /did not hold/)
  assert.throws(() => assertFreshLiveAudioHold(undefined), /did not hold/)
  assert.throws(
    () => assertFreshLiveAudioHold({ held: true, blockedUpdates: [{ method: 'x' }] }),
    /already kept/
  )
})

test('the take reads what the hold kept, and only while it still holds', () => {
  const kept = [{ method: 'audio.processing.update', params: { sessionId: 's1' } }]
  assert.deepEqual(heldLiveAudioUpdates({ held: true, blockedUpdates: kept }), kept)
  assert.deepEqual(heldLiveAudioUpdates({ held: true, blockedUpdates: [] }), [])
  assert.throws(() => heldLiveAudioUpdates({ held: false, blockedUpdates: [] }), /did not last/)
  assert.throws(() => heldLiveAudioUpdates({ held: true }), /did not last/)
})
