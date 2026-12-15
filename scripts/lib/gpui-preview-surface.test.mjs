import test from 'node:test'
import assert from 'node:assert/strict'

import {
  boundsMismatch,
  resolveDockedSampleMs,
  retryRebuiltSurface,
  sampleSustainedPresentation
} from '../gpui-preview-surface.mjs'

test('resolveDockedSampleMs defaults to 1000ms, honors endurance window, and rejects invalid values', () => {
  assert.equal(resolveDockedSampleMs(undefined), 1000)
  assert.equal(resolveDockedSampleMs(''), 1000)
  assert.equal(resolveDockedSampleMs('600000'), 600000)
  assert.equal(resolveDockedSampleMs('500'), 1000)
  assert.throws(() => resolveDockedSampleMs('0'), /Invalid VIDEORC_PREVIEW_SURFACE_SAMPLE_MS/)
  assert.throws(() => resolveDockedSampleMs('abc'), /Invalid VIDEORC_PREVIEW_SURFACE_SAMPLE_MS/)
})

test('sampleSustainedPresentation verifies every endurance interval and catches mid-run stalls', async () => {
  const validSurface = {
    bounds: { width: 1200, height: 675 },
    lastBounds: { width: 1200, height: 675, visible: true }
  }
  assert.equal(boundsMismatch(validSurface), null)

  let clock = 0
  let frame = 100
  const result = await sampleSustainedPresentation({
    where: 'docked',
    durationMs: 30000,
    pollIntervalMs: 10000,
    readSurface: async () => validSurface,
    readBackendStatus: async () => {
      const current = { state: 'live', presentedFrameId: frame, droppedFrames: 0, compositorFrameLag: 1 }
      frame += 300
      return current
    },
    wait: async (ms) => {
      clock += ms
    },
    now: () => clock
  })
  assert.equal(result.intervals, 3)
  assert.equal(result.elapsedMs, 30000)
  assert.equal(result.advanced, 900)

  // A mid-run stall (same presentedFrameId across one interval) must fail immediately.
  let stallClock = 0
  const frames = [10, 40, 40, 80]
  let idx = 0
  await assert.rejects(
    () =>
      sampleSustainedPresentation({
        where: 'docked',
        durationMs: 30000,
        pollIntervalMs: 10000,
        readSurface: async () => validSurface,
        readBackendStatus: async () => ({ state: 'live', presentedFrameId: frames[idx++] }),
        wait: async (ms) => {
          stallClock += ms
        },
        now: () => stallClock
      }),
    /presented nothing during interval 2/
  )

  // Surface leaving live mid-run must fail.
  let dropClock = 0
  const states = ['live', 'reconnecting']
  let sIdx = 0
  await assert.rejects(
    () =>
      sampleSustainedPresentation({
        where: 'docked',
        durationMs: 20000,
        pollIntervalMs: 10000,
        readSurface: async () => validSurface,
        readBackendStatus: async () => ({ state: states[sIdx++], presentedFrameId: sIdx * 100 }),
        wait: async (ms) => {
          dropClock += ms
        },
        now: () => dropClock
      }),
    /surface is reconnecting/
  )
})

test('retryRebuiltSurface waits for the surface Retry created, not the stale one', () => {
  // Plan 262 C7 night 2 (X11): right after preview-retry the Preview still read
  // presenting while the backend's surface was mid-rebuild.
  const before = { state: 'live', startedAt: '2026-12-15T08:30:33.123+00:00' }
  assert.equal(retryRebuiltSurface(before, before), false)
  assert.equal(retryRebuiltSurface(before, { state: 'stopped' }), false)
  assert.equal(retryRebuiltSurface(before, { state: 'live' }), false)
  assert.equal(retryRebuiltSurface(before, null), false)
  assert.equal(
    retryRebuiltSurface(before, { state: 'starting', startedAt: '2026-12-15T08:30:34.400+00:00' }),
    false
  )
  assert.equal(
    retryRebuiltSurface(before, { state: 'live', startedAt: '2026-12-15T08:30:34.400+00:00' }),
    true
  )
  assert.equal(
    retryRebuiltSurface(null, { state: 'live', startedAt: '2026-12-15T08:30:34.400+00:00' }),
    true
  )
})
