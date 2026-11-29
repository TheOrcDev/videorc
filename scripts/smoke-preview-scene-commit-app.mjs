#!/usr/bin/env node
// Preview scene commit smoke: scene edits must advance through backend-owned
// revisions, even after the compositor has a high wallclock/session revision.

import { request as httpRequest } from 'node:http'
import { mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { launchDevApp } from './lib/app-launcher.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 120000)
const gpuiApp = process.env.VIDEORC_APP === 'gpui'
const settleMs = Number(process.env.VIDEORC_PREVIEW_SCENE_COMMIT_SETTLE_MS ?? 800)
const outputDirectory = join(tmpdir(), `videorc-preview-scene-commit-${Date.now()}`)
mkdirSync(outputDirectory, { recursive: true })

const launched = await launchDevApp({
  requiredMarkers: ['backend-ready', 'preview-motion-ready'],
  timeoutMs,
  env: {
    VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
    VIDEORC_SMOKE_PRINT_BACKEND_READY: '1',
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    VIDEORC_SMOKE_PREVIEW_MOTION: '1',
    VIDEORC_NATIVE_PREVIEW_SURFACE: '1'
  }
})

let ws
try {
  const backend = launched.connections['backend-ready']
  const smoke = launched.connections['preview-motion-ready']
  ws = await connectBackend(backend, timeoutMs)

  await smokeCommand(smoke, 'open-tab', {
    tab: 'studio',
    waitFor: '[data-videorc-preview-card]'
  })
  await smokeCommand(smoke, 'preview-window-open')
  await waitForSurfaceLive(smoke)
  await smokeCommand(smoke, 'enable-synthetic-source', { settleMs })
  // Isolated smoke profiles persist no camera; screen-camera needs one selected.
  await smokeCommand(smoke, 'select-camera-device', { settleMs })
  await smokeCommand(smoke, 'select-layout-preset', { preset: 'screen-camera', settleMs })
  await sleep(settleMs)

  const beforeScene = await request(ws, timeoutMs, 'scene.get')
  const beforeCompositor = await request(ws, timeoutMs, 'compositor.status')
  const highRevision = Math.max(Number(beforeCompositor.sceneRevision ?? 0), Date.now() + 1_000_000)
  const layout = beforeCompositor.sceneLayout ?? defaultLayout()

  const highStatus = await smokeCommand(smoke, 'backend-debug-rpc', {
    method: 'compositor.scene.update',
    params: {
      revision: highRevision,
      scene: beforeScene,
      layout,
      activeScreen: null
    },
    timeoutMs
  })
  if (highStatus.sceneRevision !== highRevision) {
    throw new Error(
      `High revision setup failed: expected ${highRevision}, got ${highStatus.sceneRevision}.`
    )
  }

  await smokeCommand(smoke, 'select-camera-shape', { shape: 'circle', settleMs })
  const shapeCompositor = await waitForCompositorCameraShape(ws, 'circle', highRevision)
  const shapeSurface = await waitForSurfaceCameraShape(
    smoke,
    'circle',
    shapeCompositor.sceneRevision
  )
  assertCameraShapeCommit({ compositor: shapeCompositor, surface: shapeSurface, highRevision })

  let marginValue = 18
  const marginInputResult = gpuiApp
    ? await setGpuiMargin(smoke, marginValue)
    : await setElectronMargin(smoke, marginValue)
  if (marginInputResult?.ok === false) {
    throw new Error(`Margin input was not available: ${JSON.stringify(marginInputResult)}`)
  }
  // GPUI's slider lands on the step nearest the press.
  if (gpuiApp && typeof marginInputResult?.value === 'number') marginValue = marginInputResult.value
  if (gpuiApp) console.log(`Margin set to ${marginInputResult.value} by ${marginInputResult.via}.`)
  const marginCompositor = await waitForCompositorCameraMargin(
    ws,
    marginValue,
    shapeCompositor.sceneRevision
  )
  const marginSurface = await waitForSurfaceRevision(smoke, marginCompositor.sceneRevision)
  const marginScene = await request(ws, timeoutMs, 'scene.get')
  assertCameraMarginCommit({
    compositor: marginCompositor,
    surface: marginSurface,
    scene: marginScene,
    margin: marginValue
  })

  const shapedScene = await request(ws, timeoutMs, 'scene.get')
  const source =
    shapedScene.sources.find((candidate) => candidate.visible) ?? shapedScene.sources[0]
  if (!source) {
    throw new Error(`Scene has no source to mutate: ${JSON.stringify(shapedScene)}`)
  }

  const nextX = Math.min(0.82, Math.max(0.02, Number(source.transform?.x ?? 0) + 0.03))
  const commit = await request(ws, timeoutMs, 'scene.source.transform.update', {
    sourceId: source.id,
    transform: { x: nextX }
  })
  if (typeof commit.sceneRevision !== 'number') {
    throw new Error(
      `Scene transform returned an uncommitted response instead of SceneCommitStatus: ${JSON.stringify(
        commit
      )}`
    )
  }
  if (commit.sceneRevision <= highRevision) {
    throw new Error(
      `Scene transform committed revision ${commit.sceneRevision}, expected > ${highRevision}.`
    )
  }

  const compositor = await waitForCompositorRevision(ws, commit.sceneRevision)
  const surface = await waitForSurfaceRevision(smoke, commit.sceneRevision)
  const scene = await request(ws, timeoutMs, 'scene.get')
  assertCommitResult({ commit, compositor, surface, scene, sourceId: source.id, nextX })

  console.log(
    `Preview scene commit smoke OK - stale revision ${highRevision} advanced through camera shape ${shapeCompositor.sceneRevision}, margin ${marginCompositor.sceneRevision}, and transform ${commit.sceneRevision}, surface ${surface.sceneRevision}.`
  )
} finally {
  try {
    ws?.close()
  } catch {
    // Best-effort cleanup.
  }
  await launched.stop()
}

/** Electron: the Layout tab's Margin number field, through the page. */
async function setElectronMargin(smoke, marginValue) {
  await smokeCommand(smoke, 'open-layout-tab')
  return smokeCommand(smoke, 'eval-js', {
    code: `
      const camera = document.querySelector('[data-videorc-stage-source="source:camera"]')
      camera?.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1 }))
      camera?.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerId: 1 }))
      camera?.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))

      const input = document.querySelector('input[aria-label="Margin value"]')
      if (!input) return { ok: false, reason: 'margin input missing' }

      input.focus()
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
      setter?.call(input, '${marginValue}')
      input.dispatchEvent(new Event('input', { bubbles: true }))
      input.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'Enter',
        code: 'Enter',
        bubbles: true,
        cancelable: true
      }))
      input.blur()
      await sleep(${settleMs})
      return { ok: true, value: input.value }
    `
  })
}

/**
 * GPUI: the Scene page's Margin is a slider (0–96, step 1) whose node takes
 * no focus from a pointer click, so the press lands on its track at the
 * wanted fraction (the 16 px thumb travels the track less its width). A
 * pointer press rounds to a step near the wanted one: the answer is the
 * margin the compositor committed. With a slider that focuses on a press
 * (kit #2350) the keys set it exactly instead.
 */
async function setGpuiMargin(smoke, wanted) {
  const ui = createUiDriver(smoke, { app: 'gpui' })
  const margin = { role: 'slider', name: 'Margin' }
  await ui.openTab('layout', { waitFor: margin })
  // Scroll the slider into view by wheeling over a node in its own column
  // (the inspector scrolls apart from the lead column; the window's centre
  // may be over the other one). "In view" is inside the window's own height
  // (below the toolbar, above the status bar), so a tall window that already
  // shows the slider does not ask for a scroll its page cannot give (a 1080 px
  // window laid the slider at y 816, outside the old fixed 96..520 band, and
  // the page had nothing to scroll).
  const windowBounds = (await smokeCommand(smoke, 'main-window-id')).bounds
  const bottom = windowBounds?.height ? windowBounds.height - 40 : 520
  const inView = (bounds) => bounds && bounds.y >= 96 && bounds.y + bounds.height <= bottom
  let node = await ui.waitFor(margin)
  for (let turn = 0; turn < 16 && node.bounds && !inView(node.bounds); turn += 1) {
    const anchor = columnAnchor(await ui.tree(), node.bounds, bottom)
    if (!anchor) break
    await ui.scroll(anchor, { dy: node.bounds.y < 96 ? -200 : 200 })
    await sleep(200)
    node = await ui.waitFor(margin)
  }
  if (!inView(node.bounds)) {
    return {
      ok: false,
      reason: `the Margin slider stayed out of view: ${JSON.stringify(node.bounds)}`
    }
  }
  const bounds = node.bounds
  if (!bounds) return { ok: false, reason: 'the Margin slider has no bounds' }
  const thumb = 16
  const before = (await request(ws, timeoutMs, 'compositor.status')).sceneLayout?.cameraMargin
  // The keyboard path: a press on the thumb where it stands focuses the
  // slider (kit #2350) without moving it, then Home and one arrow at a time
  // land on the value exactly. A build whose slider takes no focus from a
  // press falls back to pressing the track at the wanted fraction.
  if (typeof before === 'number') {
    await ui.clickAt(
      bounds.x + thumb / 2 + (bounds.width - thumb) * (before / 96),
      bounds.y + bounds.height / 2
    )
    await sleep(200)
    if ((await ui.waitFor(margin)).focused) {
      await ui.press('Home')
      let value = before
      const deadline = Date.now() + timeoutMs
      while (Date.now() < deadline) {
        value = (await request(ws, timeoutMs, 'compositor.status')).sceneLayout?.cameraMargin
        if (value === wanted) return { ok: true, value, via: 'keys' }
        await ui.press(typeof value === 'number' && value > wanted ? 'ArrowLeft' : 'ArrowRight')
        await sleep(120)
      }
      return { ok: false, reason: `the Margin slider's keys left it at ${value}, wanted ${wanted}` }
    }
  }
  await ui.clickAt(
    bounds.x + thumb / 2 + (bounds.width - thumb) * (wanted / 96),
    bounds.y + bounds.height / 2
  )
  let value = before
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    value = (await request(ws, timeoutMs, 'compositor.status')).sceneLayout?.cameraMargin
    if (typeof value === 'number' && value !== before) break
    await sleep(100)
  }
  if (typeof value !== 'number' || value === before || Math.abs(value - wanted) > 4) {
    return {
      ok: false,
      reason: `the Margin slider committed ${value} (was ${before}), wanted about ${wanted}`
    }
  }
  return { ok: true, value, via: 'press' }
}

/** A labelled node in view in the same column as `target`, as a driver
 * selector, to wheel over. */
function columnAnchor(tree, target, bottom = 520) {
  let found = null
  const walk = (node) => {
    if (found || !node) return
    const b = node.bounds
    if (
      b &&
      node.label &&
      node.role &&
      Math.abs(b.x - target.x) < 48 &&
      b.y >= 96 &&
      b.y + b.height <= bottom
    ) {
      found = { role: node.role, name: node.label }
      return
    }
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree)
  return found
}

/**
 * The preview surface's scene. GPUI's preview presents the compositor's own
 * frames and keeps no revision of its own (`preview-surface-scene-state`
 * answers null), so its revision is the frame the compositor rendered, its
 * shapes the compositor's sources, and its status the surface's.
 */
async function surfaceSceneState(smoke) {
  const state = await smokeCommand(smoke, 'preview-surface-scene-state')
  if (!gpuiApp) return state
  const [compositor, surfaceStatus] = await Promise.all([
    request(ws, timeoutMs, 'compositor.status'),
    smokeCommand(smoke, 'native-preview-surface-status')
  ])
  return {
    ...state,
    sceneRevision: compositor.frameSceneRevision ?? compositor.sceneRevision ?? null,
    sourceShapes: Object.fromEntries(
      (compositor.sceneSources ?? []).map((source) => [source.id, source.shape ?? null])
    ),
    surfaceStatus
  }
}

async function waitForSurfaceLive(smoke) {
  let last = null
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    last = await smokeCommand(smoke, 'native-preview-surface-status')
    if (last.state === 'live' && last.bounds?.width > 0 && last.bounds?.height > 0) {
      return last
    }
    await sleep(100)
  }
  throw new Error(
    `Timed out waiting for live preview surface. Last status: ${JSON.stringify(last)}`
  )
}

async function waitForCompositorRevision(connection, revision) {
  let last = null
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    last = await request(connection, timeoutMs, 'compositor.status')
    if (last.sceneRevision === revision && last.frameSceneRevision === revision) {
      return last
    }
    await sleep(100)
  }
  throw new Error(
    `Timed out waiting for compositor rendered revision ${revision}. Last status: ${JSON.stringify(
      last
    )}`
  )
}

async function waitForCompositorCameraShape(connection, shape, minRevision) {
  let last = null
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    last = await request(connection, timeoutMs, 'compositor.status')
    const camera = last.sceneSources?.find((source) => source.kind === 'camera')
    if (
      last.sceneRevision > minRevision &&
      last.frameSceneRevision === last.sceneRevision &&
      last.sceneLayout?.cameraShape === shape &&
      camera?.shape === shape
    ) {
      return last
    }
    await sleep(100)
  }
  throw new Error(
    `Timed out waiting for compositor camera shape ${shape} after revision ${minRevision}. Last status: ${JSON.stringify(
      last
    )}`
  )
}

async function waitForCompositorCameraMargin(connection, margin, minRevision) {
  let last = null
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    last = await request(connection, timeoutMs, 'compositor.status')
    const camera = last.sceneSources?.find((source) => source.kind === 'camera')
    if (
      last.sceneRevision > minRevision &&
      last.frameSceneRevision === last.sceneRevision &&
      last.sceneLayout?.cameraMargin === margin &&
      camera
    ) {
      return last
    }
    await sleep(100)
  }
  throw new Error(
    `Timed out waiting for compositor camera margin ${margin} after revision ${minRevision}. Last status: ${JSON.stringify(
      last
    )}`
  )
}

async function waitForSurfaceRevision(smoke, revision) {
  let last = null
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    last = await surfaceSceneState(smoke)
    if (last.sceneRevision === revision) {
      return last
    }
    await sleep(100)
  }
  throw new Error(
    `Timed out waiting for detached preview surface revision ${revision}. Last state: ${JSON.stringify(
      last
    )}`
  )
}

async function waitForSurfaceCameraShape(smoke, shape, revision) {
  let last = null
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    last = await surfaceSceneState(smoke)
    if (last.sceneRevision === revision && last.cameraShape === shape) {
      return last
    }
    await sleep(100)
  }
  throw new Error(
    `Timed out waiting for detached preview surface camera shape ${shape} at revision ${revision}. Last state: ${JSON.stringify(
      last
    )}`
  )
}

function assertCameraMarginCommit({ compositor, surface, scene, margin }) {
  if (compositor.sceneLayout?.cameraMargin !== margin) {
    throw new Error(
      `Compositor layout did not commit margin ${margin}: ${JSON.stringify(compositor)}`
    )
  }
  if (surface.sceneRevision !== compositor.sceneRevision) {
    throw new Error(
      `Preview surface revision ${surface.sceneRevision} did not match margin commit ${compositor.sceneRevision}.`
    )
  }
  if (surface.surfaceStatus?.state !== 'live') {
    throw new Error(`Preview surface is not live after margin commit: ${JSON.stringify(surface)}`)
  }

  const camera = scene.sources.find((source) => source.kind === 'camera')
  if (!camera) {
    throw new Error(`Committed scene lost camera source: ${JSON.stringify(scene)}`)
  }
  const output =
    scene.outputs?.find((candidate) => candidate.kind === 'recording') ?? scene.outputs?.[0]
  if (!output?.width || !output?.height) {
    throw new Error(`Committed scene has no recording output dimensions: ${JSON.stringify(scene)}`)
  }

  const rightMargin = 1 - (Number(camera.transform?.x ?? 0) + Number(camera.transform?.width ?? 0))
  const bottomMargin =
    1 - (Number(camera.transform?.y ?? 0) + Number(camera.transform?.height ?? 0))
  const scale = Math.min(output.width / 1280, output.height / 720)
  const scaledMargin = Math.max(1, Math.round(margin * scale))
  const expectedRightMargin = scaledMargin / output.width
  const expectedBottomMargin = scaledMargin / output.height
  if (Math.abs(rightMargin - expectedRightMargin) > 0.0001) {
    throw new Error(
      `Committed camera right margin ${rightMargin}, expected ${expectedRightMargin}: ${JSON.stringify(camera.transform)}`
    )
  }
  if (Math.abs(bottomMargin - expectedBottomMargin) > 0.0001) {
    throw new Error(
      `Committed camera bottom margin ${bottomMargin}, expected ${expectedBottomMargin}: ${JSON.stringify(camera.transform)}`
    )
  }
}

function assertCameraShapeCommit({ compositor, surface, highRevision }) {
  if (compositor.sceneRevision <= highRevision) {
    throw new Error(
      `Camera shape commit revision ${compositor.sceneRevision} did not advance past ${highRevision}.`
    )
  }
  if (compositor.sceneLayout?.cameraShape !== 'circle') {
    throw new Error(`Compositor layout did not commit circle: ${JSON.stringify(compositor)}`)
  }
  const camera = compositor.sceneSources?.find((source) => source.kind === 'camera')
  if (camera?.shape !== 'circle') {
    throw new Error(`Compositor camera source stayed ${camera?.shape}: ${JSON.stringify(camera)}`)
  }
  if (surface.cameraShape !== 'circle' || surface.sourceShapes?.['source:camera'] !== 'circle') {
    throw new Error(
      `Preview surface camera shape did not commit circle: ${JSON.stringify(surface)}`
    )
  }
}

function assertCommitResult({ commit, compositor, surface, scene, sourceId, nextX }) {
  if (compositor.sceneRevision !== commit.sceneRevision) {
    throw new Error(
      `Compositor revision ${compositor.sceneRevision} did not match commit ${commit.sceneRevision}.`
    )
  }
  if (compositor.frameSceneRevision !== commit.sceneRevision) {
    throw new Error(
      `Compositor frame revision ${compositor.frameSceneRevision} did not render commit ${commit.sceneRevision}.`
    )
  }
  if (surface.sceneRevision !== commit.sceneRevision) {
    throw new Error(
      `Preview surface revision ${surface.sceneRevision} did not match commit ${commit.sceneRevision}.`
    )
  }
  const source = scene.sources.find((candidate) => candidate.id === sourceId)
  if (!source) {
    throw new Error(`Committed scene lost source ${sourceId}: ${JSON.stringify(scene)}`)
  }
  if (Math.abs(Number(source.transform?.x ?? 0) - nextX) > 0.0001) {
    throw new Error(
      `Committed scene source ${sourceId} x=${source.transform?.x}, expected ${nextX}.`
    )
  }
  if (!surface.visibleSourceIds?.includes(sourceId)) {
    throw new Error(
      `Preview surface visible sources ${surface.visibleSourceIds?.join(', ') ?? '(none)'} did not include ${sourceId}.`
    )
  }
  if (surface.surfaceStatus?.state !== 'live') {
    throw new Error(`Preview surface is not live: ${JSON.stringify(surface.surfaceStatus)}`)
  }
}

function smokeCommand(smoke, command, params = {}) {
  const body = JSON.stringify({ command, params })
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        hostname: smoke.host,
        port: smoke.port,
        path: '/command',
        method: 'POST',
        headers: {
          'content-type': 'application/json',
          'content-length': Buffer.byteLength(body),
          authorization: `Bearer ${smoke.capability}`
        },
        timeout: timeoutMs
      },
      (res) => {
        let data = ''
        res.setEncoding('utf8')
        res.on('data', (chunk) => {
          data += chunk
        })
        res.on('end', () => {
          try {
            const payload = JSON.parse(data)
            if (res.statusCode !== 200 || payload.error) {
              reject(
                new Error(
                  `Smoke command ${command} failed (${res.statusCode}): ${payload.error ?? data}`
                )
              )
              return
            }
            resolve(payload.result ?? payload)
          } catch (error) {
            reject(error)
          }
        })
      }
    )
    req.on('error', reject)
    req.write(body)
    req.end()
  })
}

function defaultLayout() {
  return {
    layoutPreset: 'screen-camera',
    cameraTransformMode: 'preset',
    cameraTransform: null,
    cameraCorner: 'bottom-right',
    cameraSize: 'medium',
    cameraShape: 'rectangle',
    cameraMargin: 32,
    cameraFit: 'fill',
    cameraMirror: false,
    cameraZoom: 100,
    cameraOffsetX: 0,
    cameraOffsetY: 0,
    sideBySideSplit: '70-30',
    sideBySideCameraSide: 'right'
  }
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
