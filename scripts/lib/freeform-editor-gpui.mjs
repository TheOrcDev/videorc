/**
 * GPUI path for `smoke:freeform-editor` (plan 260 C5): clicks and drags on the
 * Scene stage through `ui-click` / `ui-drag` absolute window points (gap 1
 * bounds + this PR's drag). DOM/`__freeformSmoke` observation stays Electron.
 */
import assert from 'node:assert/strict'
import { requestSmokeCommand } from './smoke-command-client.mjs'
import { createUiDriver } from './ui-driver.mjs'
import { request } from '../smoke-recording-session.mjs'

/** Matches `apps/videorc/.../stage/mod.rs` `GUTTER`. */
export const STAGE_GUTTER_PX = 28
const BASE_SOURCE_ID = 'source:test-pattern'

/**
 * Authoritative GPUI gesture gate: the backend scene moved (or stayed when
 * cancelled/noop), without DOM frame / pointer-capture evidence.
 */
export function evaluateFreeformGestureGpui(gesture) {
  const failures = []
  if (!gesture.cancelled && !gesture.noop) {
    if (!gesture.revisionAdvanced) failures.push('backend scene revision did not advance')
    if (!validBox(gesture.acceptedRect) || !validBox(gesture.beforeRect)) {
      failures.push('invalid before/after geometry')
    } else if (rectError(gesture.acceptedRect, gesture.beforeRect) < 0.5) {
      failures.push('accepted geometry did not move')
    }
  } else if (gesture.revisionAdvanced) {
    failures.push('cancelled/noop gesture advanced the scene revision')
  }
  return { ok: failures.length === 0, failures: [...new Set(failures)] }
}

function validBox(box) {
  return (
    box &&
    Number.isFinite(box.x) &&
    Number.isFinite(box.y) &&
    Number.isFinite(box.width) &&
    Number.isFinite(box.height) &&
    box.width > 0 &&
    box.height > 0
  )
}

function rectError(a, b) {
  return Math.max(
    Math.abs(a.x - b.x),
    Math.abs(a.y - b.y),
    Math.abs(a.width - b.width),
    Math.abs(a.height - b.height)
  )
}

function sourceWindowBox(canvas, transform) {
  return {
    x: canvas.x + transform.x * canvas.width,
    y: canvas.y + transform.y * canvas.height,
    width: transform.width * canvas.width,
    height: transform.height * canvas.height
  }
}

function centre(box) {
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 }
}

/** Matches `crates/videorc-app-core/src/editor/stage.rs` `stage_handle_offset`. */
export function stageHandleOffset(box) {
  return box.width < 24 || box.height < 24 ? 12 : 0
}

export function seHandle(box) {
  const offset = stageHandleOffset(box)
  return { x: box.x + box.width + offset, y: box.y + box.height + offset }
}

/** CDP mouse modifier bit → ui-driver modifiers list. */
function uiModifiers(bits) {
  const out = []
  if (bits & 1) out.push('alt')
  if (bits & 2) out.push('control')
  if (bits & 8) out.push('meta')
  return out
}

/**
 * Runs the GPUI freeform proof into `report`. Throws on hard failure; soft
 * gate failures append to `report.failures`.
 */
export async function runGpuiFreeformEditor({
  launched,
  report,
  outputDirectory,
  timeoutMs,
  connectBackend
}) {
  const smoke = launched.connections['preview-motion-ready']
  const command = (name, params = {}) => requestSmokeCommand(smoke, name, params, { timeoutMs })
  const ui = createUiDriver(smoke)
  const backend = await connectBackend(launched.connections['backend-ready'], timeoutMs)
  const setScene = async (scene) => {
    await command('studio-scene-layout', {
      patch: {
        arrangementMode: 'freeform',
        sourceTransformOverrides: Object.fromEntries(
          scene.sources.map((source) => [source.id, source.transform])
        )
      }
    })
  }

  await command('studio-replay-buffer', { armed: false }).catch(() => undefined)
  await command('enable-synthetic-source', { settleMs: 200 })
  await command('select-camera-device', { settleMs: 200 })
  await ui.openTab('layout', { waitFor: { id: 'scene-stage' } })

  await command('select-layout-preset', { preset: 'screen-only', settleMs: 200 })
  await ensureFreeform(command, ui)

  const stage = await ui.waitFor({ id: 'scene-stage' })
  const stageBounds = stage.bounds
  assert.ok(stageBounds, 'scene-stage has no bounds (gap 1 patch missing from smoke binary)')
  // The canvas itself: GPUI names its box (`scene-canvas-box`, the handles'
  // gutter outside it); the stage card around it also holds the toolbar's
  // lines and footer. It is measured again after each orientation change.
  // A build without the node falls back to the stage less the gutter.
  const readCanvas = async () => {
    const box = await ui.waitFor({ id: 'scene-canvas-box' }, { timeoutMs: 3000 }).catch(() => null)
    if (box?.bounds) return { ...box.bounds }
    const around = (await ui.waitFor({ id: 'scene-stage' })).bounds
    return {
      x: around.x + STAGE_GUTTER_PX,
      y: around.y + STAGE_GUTTER_PX,
      width: around.width - STAGE_GUTTER_PX * 2,
      height: around.height - STAGE_GUTTER_PX * 2
    }
  }
  const measureCanvas = async (expectedOrientation) => {
    // The last measurement, so a failure says whether the canvas was the wrong
    // shape, taller than the viewport, or never scrolled.
    let last = null
    for (let attempt = 0; attempt < 8; attempt++) {
      const box = await readCanvas()
      last = { box }
      if (expectedOrientation === 'portrait' && !(box.height > box.width)) {
        await sleep(150)
        continue
      }
      if (expectedOrientation === 'landscape' && !(box.width > box.height)) {
        await sleep(150)
        continue
      }
      const bounds = (await command('main-window-id')).bounds
      const viewport = bounds && { y: 40, height: bounds.height - 80 }
      assert.ok(viewport, 'Scene viewport has no bounds')
      last.viewport = viewport
      last.window = bounds
      if (box.y >= viewport.y + 20 && box.y + box.height <= viewport.y + viewport.height - 20) {
        return box
      }
      await ui.scroll(undefined, {
        dy: box.y + box.height / 2 - (viewport.y + viewport.height / 2)
      })
      await sleep(150)
    }
    throw new Error(
      `Freeform canvas did not scroll fully into the Scene viewport (${expectedOrientation}; last ${JSON.stringify(last)})`
    )
  }
  let canvas = await measureCanvas('landscape')
  assert.ok(canvas.width > 40 && canvas.height > 40, `canvas too small: ${JSON.stringify(canvas)}`)

  report.display = { width: stageBounds.width, height: stageBounds.height, dpr: 1, app: 'gpui' }
  report.refreshIntervalMs = null
  report.gpui = { canvas, stage: stageBounds, path: 'ui-drag' }

  const seedTransform = { x: 0.3, y: 0.3, width: 0.3, height: 0.3 }
  await patchSourceTransform(backend, timeoutMs, BASE_SOURCE_ID, seedTransform, setScene)
  await waitStageRect(command, BASE_SOURCE_ID, seedTransform)

  // Select the test-pattern source by clicking its centre.
  {
    const scene = await request(backend, timeoutMs, 'scene.get')
    const source = scene.sources.find((candidate) => candidate.id === BASE_SOURCE_ID)
    assert.ok(source, `Missing ${BASE_SOURCE_ID}`)
    const box = sourceWindowBox(canvas, source.transform)
    await ui.clickAt(centre(box).x, centre(box).y)
    await sleep(150)
  }

  for (const orientation of ['landscape', 'portrait']) {
    console.log(`Freeform (GPUI): ${orientation} pointer matrix`)
    await command('select-layout-preset', {
      preset: orientation === 'landscape' ? 'screen-only' : 'vertical-screen-only',
      settleMs: 200
    })
    await ensureFreeform(command, ui)
    await patchSourceTransform(backend, timeoutMs, BASE_SOURCE_ID, seedTransform, setScene)
    await waitStageRect(command, BASE_SOURCE_ID, seedTransform)
    canvas = await measureCanvas(orientation)
    const dragReadyMs = await waitDragReady(command, BASE_SOURCE_ID)
    console.log(`Freeform (GPUI): ${orientation} stage took drags after ${dragReadyMs} ms`)
    report.gpui[orientation] = {
      canvas,
      working: (await command('studio-scenes-state')).working
    }

    for (let index = 0; index < 4; index++) {
      await gpuiGesture({
        command,
        ui,
        backend,
        timeoutMs,
        canvas,
        report,
        orientation,
        kind: 'move',
        index,
        delayMs: index % 2 ? 50 : 250
      })
      await gpuiGesture({
        command,
        ui,
        backend,
        timeoutMs,
        canvas,
        report,
        orientation,
        kind: 'resize',
        index,
        delayMs: index % 2 ? 250 : 50
      })
    }
    await gpuiGesture({
      command,
      ui,
      backend,
      timeoutMs,
      canvas,
      report,
      orientation,
      kind: 'move',
      index: 0,
      delayMs: 250,
      cancellation: 'escape'
    })
    await gpuiGesture({
      command,
      ui,
      backend,
      timeoutMs,
      canvas,
      report,
      orientation,
      kind: 'move',
      index: 1,
      delayMs: 250,
      noop: true
    })
    await gpuiGesture({
      command,
      ui,
      backend,
      timeoutMs,
      canvas,
      report,
      orientation,
      kind: 'move',
      index: 1,
      delayMs: 250,
      modifiers: 8
    })
  }

  // select-camera-shape (shared with preview-scene-commit).
  await command('select-layout-preset', { preset: 'screen-camera', settleMs: 200 })
  await command('select-camera-shape', { shape: 'circle', settleMs: 200 })
  const afterCircle = await request(backend, timeoutMs, 'compositor.status')
  const circleShape =
    afterCircle?.sceneLayout?.cameraShape ?? afterCircle?.layout?.cameraShape ?? null
  if (circleShape !== 'circle') {
    report.failures.push(`select-camera-shape circle → ${JSON.stringify(circleShape)}`)
  }
  await command('select-camera-shape', { shape: 'rectangle', settleMs: 200 })

  report.screenshots.push({
    note: 'GPUI freeform skips CDP visualMatrix; shape via select-camera-shape'
  })

  if (report.failures.length) throw new Error(report.failures.join('\n'))
  console.log(
    `Freeform editor smoke OK (GPUI): ${report.gestures.length} ui-drag gestures; evidence ${outputDirectory}`
  )
}

async function patchSourceTransform(backend, timeoutMs, sourceId, transform, setScene) {
  const scene = await request(backend, timeoutMs, 'scene.get')
  const sources = scene.sources.map((source) =>
    source.id === sourceId
      ? { ...source, transform: { ...source.transform, ...transform } }
      : source
  )
  await setScene({ ...scene, sources })
}

/**
 * Freeform on, and still on, before any gesture. `select-layout-preset`
 * lands its preset asynchronously, and a preset that lands after the Freeform
 * click turns freeform off again: the first drag then meets a fixed layout and
 * moves nothing ("backend scene revision did not advance"). So the click is
 * checked against the stage's own state, and made again when a late preset
 * undid it (the per-orientation click used to fail unseen: the toggle was
 * scrolled out of the window and its error was swallowed). Returns how many
 * clicks it took.
 */
async function ensureFreeform(command, ui, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs
  let clicks = 0
  for (;;) {
    if ((await command('scene-stage-state'))?.freeform === true) {
      // Still on a moment later: no preset landed behind the click.
      await sleep(300)
      if ((await command('scene-stage-state'))?.freeform === true) return clicks
      // A late preset turned it off again: fall through to the deadline and click.
    }
    if (Date.now() > deadline) {
      throw new Error(`Freeform never stayed on after ${clicks} click(s) on scene-layout-freeform`)
    }
    // The canvas measurement scrolls the page down to the canvas, past the
    // Freeform toggle: back to the top for the click (measureCanvas scrolls
    // down again).
    await ui.scroll(undefined, { dy: -4000 }).catch(() => undefined)
    await sleep(150)
    await ui.click({ id: 'scene-layout-freeform' })
    clicks += 1
    await sleep(400)
  }
}

/**
 * After a transform written straight to the backend (`patchSourceTransform`):
 * wait until the app's own stage shows it. A gesture aimed at the patched
 * rect before the stage takes it in presses beside the source on the stale
 * stage and moves nothing.
 */
async function waitStageRect(command, sourceId, transform, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs
  const near = (a, b) => Math.abs(a - b) < 0.001
  let rect = null
  while (Date.now() < deadline) {
    const stage = await command('scene-stage-state')
    rect = stage?.entries?.find((entry) => entry.id === sourceId)?.rect ?? null
    if (
      stage?.phase === 'idle' &&
      rect &&
      ['x', 'y', 'width', 'height'].every((key) => near(rect[key], transform[key]))
    ) {
      return
    }
    await sleep(50)
  }
  throw new Error(
    `The stage never showed ${sourceId} at ${JSON.stringify(transform)} (last ${JSON.stringify(rect)})`
  )
}

/**
 * The stage takes a drag: the selected source shows its handles. The stage
 * refuses drags while a layout or scene switch is still pending (and the
 * selected source then has no handles), and a layout preset's switch can
 * still be pending a second after `select-layout-preset` answers; a gesture
 * made then moves nothing. Returns how long it took.
 */
async function waitDragReady(command, sourceId, { budgetMs = 5000 } = {}) {
  const started = Date.now()
  let stage = null
  while (Date.now() - started < budgetMs) {
    stage = await command('scene-stage-state')
    if (stage?.selected === sourceId && stage?.handles?.length > 0) {
      // And still a moment later: the pending switch can flip back once.
      await sleep(300)
      stage = await command('scene-stage-state')
      if (stage?.selected === sourceId && stage?.handles?.length > 0) return Date.now() - started
    }
    await sleep(50)
  }
  throw new Error(
    `The stage never took a drag on ${sourceId} (selected ${stage?.selected}, handles ${JSON.stringify(stage?.handles)})`
  )
}

async function waitStageReady(command, timeoutMs = 3000) {
  if (!command) return
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const stageState = await command('scene-stage-state')
    const entry = stageState?.entries?.find((candidate) => candidate.id === BASE_SOURCE_ID)
    if (stageState?.phase === 'idle' && (!entry || entry.editable === true)) return
    await sleep(50)
  }
}

async function gpuiGesture({
  command,
  ui,
  backend,
  timeoutMs,
  canvas,
  report,
  orientation,
  kind,
  index,
  delayMs,
  cancellation,
  noop = false,
  modifiers = 0
}) {
  await waitStageReady(command)
  const scene = await request(backend, timeoutMs, 'scene.get')
  const source = scene.sources.find((candidate) => candidate.id === BASE_SOURCE_ID)
  assert.ok(source, `Missing ${BASE_SOURCE_ID}`)
  const box = sourceWindowBox(canvas, source.transform)
  const origin = kind === 'resize' ? seHandle(box) : centre(box)
  const before = await request(backend, timeoutMs, 'compositor.status')
  const beforeRect = {
    x: canvas.x + source.transform.x * canvas.width,
    y: canvas.y + source.transform.y * canvas.height,
    width: source.transform.width * canvas.width,
    height: source.transform.height * canvas.height
  }

  if (cancellation === 'escape') {
    // Mid-gesture cancel needs a multi-step drag API; prove Escape on a
    // selected source does not commit a transform.
    await ui.clickAt(origin.x, origin.y)
    await ui.press('Escape')
  } else {
    const sign = index % 2 ? -1 : 1
    const points = (noop ? [0] : [2, 4, 6, 8]).map((amount) => ({
      x: origin.x + sign * amount,
      y: origin.y + (sign * amount) / 2
    }))
    const end = points.at(-1)
    await ui.drag(origin.x, origin.y, end.x, end.y, {
      steps: Math.max(1, points.length),
      modifiers: uiModifiers(modifiers)
    })
  }

  await sleep(delayMs + 200)
  // Wait for any in-flight StageEdits commit (including an already-spawned
  // commit_source_transform whose draft was invalidated by a trailing layout
  // flush) to land in backend `scene.get` + `compositor.status` before
  // evaluating. A genuinely dropped/missed gesture still times out and fails.
  const readAccepted = async () => {
    const [accepted, status] = await Promise.all([
      request(backend, timeoutMs, 'scene.get'),
      request(backend, timeoutMs, 'compositor.status')
    ])
    const transform = accepted.sources.find(
      (candidate) => candidate.id === BASE_SOURCE_ID
    )?.transform
    const acceptedRect = transform && {
      x: canvas.x + transform.x * canvas.width,
      y: canvas.y + transform.y * canvas.height,
      width: transform.width * canvas.width,
      height: transform.height * canvas.height
    }
    return { status, acceptedRect }
  }

  let { status, acceptedRect } = await readAccepted()
  if (!cancellation && !noop) {
    const settleDeadline = Date.now() + 2500
    while (
      Date.now() < settleDeadline &&
      !(
        status.sceneRevision > before.sceneRevision &&
        validBox(acceptedRect) &&
        rectError(acceptedRect, beforeRect) >= 0.5
      )
    ) {
      await sleep(50)
      ;({ status, acceptedRect } = await readAccepted())
    }
    await waitStageReady(command)
  }
  const data = {
    orientation,
    kind,
    index,
    delayMs,
    cancelled: Boolean(cancellation),
    noop,
    modifiers,
    beforeRect,
    acceptedRect,
    revisionAdvanced: status.sceneRevision > before.sceneRevision,
    revisionBefore: before.sceneRevision,
    revisionAfter: status.sceneRevision,
    canvas,
    app: 'gpui'
  }
  const gate = evaluateFreeformGestureGpui(data)
  report.gestures.push({ ...data, gate, ok: gate.ok })
  if (!gate.ok) {
    report.failures.push(`GPUI ${orientation} ${kind}#${index}: ${gate.failures.join('; ')}`)
  }
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
