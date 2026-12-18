// Plan 260 Phase 3 (L6): `smoke:preview-surface` on the GPUI app
// (VIDEORC_APP=gpui; scripts/smoke-preview-surface-app.mjs hands over here).
// Electron's promise: the native surface's lifecycle and placement are owned
// by its presenter. On GPUI the element is the presenter: what it tells the
// backend (the surface bounds it last sent) must match where its layer is,
// and the backend's own surface record must follow the lifecycle
// (docs/gpui/native-preview-probes.md).
//
// At each place (docked; after main-window resizes; floating, moved and
// sized; closed; reopened; after Retry):
// - presenting: the backend record (`preview.surface.status`) is live with
//   `presentedFrameId` advancing; the last-sent bounds are the slot's size
//   (within 1 point) and visible;
// - closed: the last-sent bounds say `visible: false` (or none are live) and
//   nothing presents.
// `droppedFrames` and `compositorFrameLag` are reported, not gated.

import { mkdtemp, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import {
  describePreview,
  enableTestPattern,
  launchGpuiApp,
  sleep,
  waitUntil
} from './lib/gpui-preview-probe.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 180000)
const presentBudgetMs = Number(process.env.VIDEORC_GPUI_PREVIEW_BUDGET_MS ?? 20000)
const DEFAULT_SAMPLE_MS = 1000
const ENDURANCE_POLL_INTERVAL_MS = 10000
const near = (a, b, limit = 1) =>
  typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) <= limit

/**
 * Resolves the docked sample window from `VIDEORC_PREVIEW_SURFACE_SAMPLE_MS`.
 * `smoke:preview-endurance` passes 600000 (10 minutes); `smoke:preview-surface`
 * leaves it unset and keeps the fast 1000 ms check.
 */
export function resolveDockedSampleMs(raw = process.env.VIDEORC_PREVIEW_SURFACE_SAMPLE_MS) {
  if (raw === undefined || raw === null || String(raw).trim() === '') return DEFAULT_SAMPLE_MS
  const parsed = Number(raw)
  if (!Number.isFinite(parsed) || parsed <= 0) {
    throw new Error(`Invalid VIDEORC_PREVIEW_SURFACE_SAMPLE_MS: ${raw}`)
  }
  return Math.max(DEFAULT_SAMPLE_MS, Math.round(parsed))
}

/**
 * Whether the backend's surface is one Retry built: live, and created after
 * `before` (a fresh `startedAt`; Retry destroys the surface and creates it
 * again). Retry only asks for the rebuild, which runs at the app's next
 * layout, so the Preview's own phase still reads `presenting` from the old
 * surface for a moment; accepting that let the check read the backend
 * mid-rebuild, `stopped` (plan 262 C7 night 2, X11). Pure.
 */
export function retryRebuiltSurface(before, after) {
  if (after?.state !== 'live') return false
  if (typeof after.startedAt !== 'string' || !after.startedAt) return false
  return after.startedAt !== before?.startedAt
}

/**
 * Samples preview presentation across `durationMs` in bounded intervals so an
 * endurance run proves continuous liveness rather than a single 1 s check.
 */
export async function sampleSustainedPresentation({
  where,
  durationMs,
  pollIntervalMs = ENDURANCE_POLL_INTERVAL_MS,
  readSurface,
  readBackendStatus,
  wait = sleep,
  now = () => Date.now(),
  onProgress
}) {
  const startedAt = now()
  const deadline = startedAt + durationMs
  const initial = await readBackendStatus()
  if (initial?.state !== 'live') {
    throw new Error(`${where}: the backend's surface is ${initial?.state}`)
  }
  const firstFrameId = initial?.presentedFrameId ?? 0
  let previousFrameId = firstFrameId
  let lastStatus = initial
  let lastSurface = null
  let intervals = 0
  let lastLogAt = startedAt

  while (true) {
    const remaining = deadline - now()
    if (remaining <= 0 && intervals > 0) break
    const stepMs = Math.max(1, Math.min(pollIntervalMs, Math.max(remaining, 1)))
    await wait(stepMs)
    intervals += 1
    const surface = await readSurface()
    const mismatch = boundsMismatch(surface)
    if (mismatch) throw new Error(`${where}: ${mismatch}`)
    const status = await readBackendStatus()
    if (status?.state !== 'live') {
      throw new Error(`${where}: the backend's surface is ${status?.state} after ${now() - startedAt} ms`)
    }
    const currentFrameId = status?.presentedFrameId ?? 0
    const delta = currentFrameId - previousFrameId
    if (!(delta > 0)) {
      throw new Error(
        `${where}: the backend's surface presented nothing during interval ${intervals} (${stepMs} ms)`
      )
    }
    previousFrameId = currentFrameId
    lastStatus = status
    lastSurface = surface
    const elapsedMs = now() - startedAt
    if (onProgress && durationMs >= 30000 && now() - lastLogAt >= 30000) {
      lastLogAt = now()
      onProgress({
        elapsedMs,
        durationMs,
        totalFrames: currentFrameId - firstFrameId,
        intervalFrames: delta,
        droppedFrames: status?.droppedFrames ?? 0,
        compositorFrameLag: status?.compositorFrameLag ?? 0
      })
    }
    if (now() >= deadline) break
  }

  return {
    surface: lastSurface,
    status: lastStatus,
    advanced: previousFrameId - firstFrameId,
    elapsedMs: now() - startedAt,
    intervals
  }
}

/** Why the last-sent bounds don't describe the slot, or null. Pure. */
export function boundsMismatch(surface) {
  const sent = surface?.lastBounds
  const slot = surface?.bounds
  if (!sent || !slot) return `no bounds yet (${JSON.stringify({ sent, slot })})`
  if (sent.visible === false) return 'the bounds sent say the preview is hidden'
  if (!near(sent.width, slot.width) || !near(sent.height, slot.height)) {
    return `the backend was told ${sent.width}x${sent.height} for a ${slot.width}x${slot.height} slot`
  }
  return null
}

const steps = []
function record(name, verdict, detail = {}) {
  steps.push({ name, verdict, ...detail })
  const words = detail.reason ?? detail.summary ?? ''
  console.log(`gpui-preview-surface: ${verdict} ${name}${words ? ` — ${words}` : ''}`)
}

export async function runGpuiPreviewSurface() {
  const stateDir = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
      (await mkdtemp(join(tmpdir(), 'videorc-gpui-preview-surface-')))
  )
  const { app, command } = await launchGpuiApp({
    stateDir,
    timeoutMs,
    verbose: process.env.VIDEORC_SMOKE_VERBOSE === '1'
  })
  const ws = await connectBackend(app.connections['backend-ready'], timeoutMs)
  const rpc = (method, params = {}) => request(ws, 15000, method, params)
  const state = () => command('preview-window-state')
  const presenting = (seen) => seen?.phase === 'presenting' && seen?.closed !== true

  /** The backend record live and advancing, and the sent bounds on the slot. */
  const placed = async (where, sampleMs = DEFAULT_SAMPLE_MS) => {
    const until = Date.now() + 3000
    let why
    let surface
    while (true) {
      surface = await command('native-preview-surface-status')
      why = boundsMismatch(surface)
      if (!why) break
      if (Date.now() > until) throw new Error(`${where}: ${why}`)
      await sleep(150)
    }
    const result = await sampleSustainedPresentation({
      where,
      durationMs: sampleMs,
      readSurface: () => command('native-preview-surface-status'),
      readBackendStatus: () => rpc('preview.surface.status'),
      onProgress: ({ elapsedMs, durationMs, totalFrames, droppedFrames, compositorFrameLag }) => {
        console.log(
          `gpui-preview-surface: ${where} ${(elapsedMs / 1000).toFixed(0)}s/${(durationMs / 1000).toFixed(0)}s — +${totalFrames} frames, dropped ${droppedFrames}, lag ${compositorFrameLag}`
        )
      }
    })
    const finalSurface = result.surface ?? surface
    const last = result.status
    const durationSuffix = sampleMs > DEFAULT_SAMPLE_MS ? ` over ${(result.elapsedMs / 1000).toFixed(1)}s` : ''
    return `${finalSurface.slot?.width ?? finalSurface.bounds.width}x${finalSurface.bounds.height}, +${result.advanced} frames${durationSuffix}, dropped ${last?.droppedFrames ?? '?'}, lag ${last?.compositorFrameLag ?? '?'}`
  }
  const step = async (name, run) => {
    try {
      const summary = (await run()) ?? {}
      if (summary.skip) record(name, 'SKIP', summary)
      else record(name, 'PASS', { summary })
    } catch (error) {
      record(name, 'FAIL', { reason: error?.message ?? String(error) })
    }
  }
  try {
    await enableTestPattern(command)
    await waitUntil('the preview never presented', state, presenting, {
      budgetMs: presentBudgetMs,
      label: describePreview
    })
    const dockedSampleMs = resolveDockedSampleMs()
    await step('docked', () => placed('docked', dockedSampleMs))
    await step('docked, after main-window resizes', async () => {
      const results = []
      for (const size of [
        { width: 1000, height: 700 },
        { width: 1440, height: 900 },
        { width: 1180, height: 780 }
      ]) {
        await command('resize-window', size)
        results.push(
          `${size.width}x${size.height}: ${await placed(`main ${size.width}x${size.height}`)}`
        )
      }
      return results.join('; ')
    })
    await step('floating, moved and sized', async () => {
      if ((await state())?.canFloat !== true) {
        return {
          skip: true,
          reason: 'the Preview window opens only on macOS with the native preview'
        }
      }
      await command('preview-window-open')
      await waitUntil(
        'the Preview window never presented',
        state,
        (seen) => seen?.floatingOpen && presenting(seen),
        {
          budgetMs: presentBudgetMs,
          label: describePreview
        }
      )
      const opened = await placed('floating')
      await command('preview-window-set-bounds', { x: 160, y: 140, width: 900, height: 420 })
      const sized = await placed('floating 900x420')
      await command('preview-window-close')
      await waitUntil(
        'the Preview never docked back',
        state,
        (seen) => seen?.mode === 'docked' && presenting(seen),
        {
          budgetMs: presentBudgetMs,
          label: describePreview
        }
      )
      return `opened ${opened}; 900x420 ${sized}`
    })
    await step('closed, then reopened', async () => {
      await command('preview-toggle-open')
      await waitUntil('⌘P never closed the Preview', state, (seen) => seen?.closed === true, {
        budgetMs: 5000,
        label: describePreview
      })
      await sleep(1000)
      const closed = await command('native-preview-surface-status')
      const first = closed?.presentedFrameId
      await sleep(800)
      const later = (await command('native-preview-surface-status'))?.presentedFrameId
      if (typeof first === 'number' && typeof later === 'number' && later !== first) {
        throw new Error(`a closed Preview still presented (${first} → ${later})`)
      }
      if (closed?.lastBounds && closed.lastBounds.visible !== false) {
        throw new Error(
          'the bounds the backend holds still say visible while the Preview is closed'
        )
      }
      await command('preview-toggle-open')
      await waitUntil('⌘P never reopened the Preview', state, presenting, {
        budgetMs: presentBudgetMs,
        label: describePreview
      })
      return `closed: nothing presented, bounds hidden; reopened ${await placed('reopened')}`
    })
    await step('after Retry', async () => {
      const before = await rpc('preview.surface.status')
      await command('preview-retry')
      await waitUntil(
        'Retry never rebuilt the surface and presented again',
        async () => ({
          preview: await state(),
          surface: await rpc('preview.surface.status').catch(() => null)
        }),
        ({ preview, surface }) => retryRebuiltSurface(before, surface) && presenting(preview),
        {
          budgetMs: presentBudgetMs,
          label: ({ preview, surface }) =>
            `${describePreview(preview)}; surface ${surface?.state} since ${surface?.startedAt}`
        }
      )
      return placed('after Retry')
    })
  } finally {
    ws.close()
    await app.stop()
    await writeFile(
      join(stateDir, 'gpui-preview-surface.json'),
      JSON.stringify({ platform: process.platform, steps }, null, 2)
    )
  }
  const failed = steps.filter((each) => each.verdict === 'FAIL')
  console.log(`gpui-preview-surface: ${failed.length ? `FAIL (${failed.length})` : 'PASS'}`)
  return failed.length ? 1 : 0
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runGpuiPreviewSurface().then(
    (code) => {
      process.exitCode = code
    },
    (error) => {
      console.error(error?.stack ?? String(error))
      process.exitCode = 1
    }
  )
}
