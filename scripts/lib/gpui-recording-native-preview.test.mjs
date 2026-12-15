import test from 'node:test'
import assert from 'node:assert/strict'

import { sceneCatchUp } from '../gpui-recording-native-preview.mjs'

test('sceneCatchUp measures each compositor revision against the preview', () => {
  const compositor = [
    { at: 1000, frameSceneRevision: 10 },
    { at: 1250, frameSceneRevision: 10 },
    { at: 1500, frameSceneRevision: 11 },
    { at: 1750, frameSceneRevision: 12 }
  ]
  const preview = [
    { at: 1000, scene: 10 },
    { at: 1600, scene: 11 },
    { at: 1700, scene: 11 }
  ]
  assert.deepEqual(sceneCatchUp(compositor, preview), [
    { revision: 10, lagMs: 0 },
    { revision: 11, lagMs: 100 },
    { revision: 12, lagMs: null }
  ])
})

test('sceneCatchUp leaves out a revision first rendered after the take asked Stop', () => {
  // Plan 262 C7 night 2 (Wayland): Stop was asked at 22.230, the take ended
  // at 22.435, and the Clips replay buffer re-armed and committed revision
  // ...442606 at 22.606; the compositor sampler caught it on its last pass,
  // the preview sampler never had the chance.
  const stopAt = 1797324442230
  const compositor = [
    { at: 1797324439035, frameSceneRevision: 1797324439035 },
    { at: 1797324442100, frameSceneRevision: 1797324439035 },
    { at: 1797324442620, frameSceneRevision: 1797324442606 }
  ]
  const preview = [
    { at: 1797324439083, scene: 1797324439035 },
    { at: 1797324442580, scene: 1797324439035 }
  ]
  assert.deepEqual(sceneCatchUp(compositor, preview), [
    { revision: 1797324439035, lagMs: 48 },
    { revision: 1797324442606, lagMs: null }
  ])
  assert.deepEqual(sceneCatchUp(compositor, preview, { until: stopAt }), [
    { revision: 1797324439035, lagMs: 48 }
  ])
})

test('sceneCatchUp still fails a revision rendered before Stop that the preview never showed', () => {
  const compositor = [
    { at: 1000, frameSceneRevision: 10 },
    { at: 1900, frameSceneRevision: 11 }
  ]
  const preview = [
    { at: 1000, scene: 10 },
    { at: 2400, scene: 10 }
  ]
  assert.deepEqual(sceneCatchUp(compositor, preview, { until: 2000 }), [
    { revision: 10, lagMs: 0 },
    { revision: 11, lagMs: null }
  ])
})
