#!/usr/bin/env node
// Named scenes must run through the production StudioProvider actions and survive
// a renderer restart. Media evidence stays in the isolated smoke directory.
//
// On the GPUI app (VIDEORC_APP=gpui, C8) every step runs without eval-js, as
// smoke:smart-scenes' port does: the scene state from studio-scenes-state and
// studio-state, the actions through the Studio smoke commands (save, apply,
// apply with an explicit visual, edit, configure, layout, background, Camera
// Off), the Sources page's real Refresh button and the inspector's real
// "Visible in scene" switch through the UI driver, and a real app relaunch on
// the same profile where Electron reloads its renderer. A step GPUI can't do
// is a KNOWN GAP with its parity line: the run goes on to prove the rest and
// then FAILS naming every gap, never a PASS.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { launchDevApp, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import {
  evaluateVisibilityArtifacts,
  parseVisibilityFrames
} from './lib/scene-presets-visibility-artifact.mjs'
import { scenePresetStateReadCode } from './lib/scene-presets-smoke-state.mjs'
import { analyzeRecording, writeReports } from './lib/recording-analyzer.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 120000)
const outputDirectory =
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-scene-presets-${Date.now()}`)
mkdirSync(outputDirectory, { recursive: true })
const gpuiApp = smokeAppIsGpui()
// The same state dir every launch, so a GPUI relaunch reopens the same profile.
const launch = () =>
  launchDevApp({
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    timeoutMs,
    env: {
      VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_SMOKE_PRINT_BACKEND_READY: '1',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_PREVIEW_MOTION: '1',
      VIDEORC_NATIVE_PREVIEW_SURFACE: '1'
    }
  })
let launched = await launch()
let smoke = launched.connections['preview-motion-ready']
let ws
/** Steps the GPUI app can't run, each with its parity line: the run FAILS on them. */
const knownGaps = []
const knownGap = (line, what) => {
  knownGaps.push(`${line}: ${what}`)
  console.warn(`[scene-presets] KNOWN GAP ${line}: ${what}`)
}
const evaluate = async (code) => {
  const response = await requestSmokeCommand(smoke, 'eval-js', { code }, { timeoutMs })
  return response?.result ?? response
}
/** A GPUI command; one refused with "The scene is changing." (a switch still
 * landing) is sent again until it lands, as smoke:smart-scenes' port does. */
const command = async (name, params = {}) => {
  const until = Date.now() + timeoutMs
  for (;;) {
    try {
      return await requestSmokeCommand(smoke, name, params, { timeoutMs })
    } catch (error) {
      if (!/The scene is changing/.test(error?.message ?? '') || Date.now() > until) throw error
      await new Promise((resolve) => setTimeout(resolve, 250))
    }
  }
}
/** `__videorcSmokeScenePresets.state()`'s fields, from the GPUI Studio. */
const gpuiState = async () => {
  const [scenes, studio] = await Promise.all([
    command('studio-scenes-state'),
    command('studio-state')
  ])
  return {
    canSave:
      scenes.loaded === true &&
      !scenes.readOnly &&
      !scenes.pendingSceneId &&
      !scenes.pendingLayout &&
      scenes.transactionPending !== true,
    // No list until the library has loaded, as Electron's hook has none then.
    scenes: scenes.loaded === true ? (scenes.scenes ?? []) : null,
    activeId: scenes.onStreamId ?? null,
    pendingId: scenes.pendingSceneId ?? null,
    pendingLayout: scenes.pendingLayout ?? null,
    modified: scenes.modified,
    visual: scenes.workingVisual,
    recording: studio.status?.state ?? null,
    // No background slot library on GPUI (KNOWN GAP P588/P1294).
    backgroundSlots: null,
    diagnostics: { wsStatus: studio.connection?.state, phase: studio.phase }
  }
}
const state = () => (gpuiApp ? gpuiState() : evaluate(scenePresetStateReadCode))
/** `apply(id, visual?)`: true once on stream, false when refused. */
const applyScene = async (id, visual) => {
  if (!gpuiApp) {
    const args = [id, visual].filter((value) => value !== undefined).map((v) => JSON.stringify(v))
    return evaluate(`return await window.__videorcSmokeScenePresets.apply(${args.join(', ')})`)
  }
  if (visual) return (await command('studio-scene-apply', { id, visual })).applied === true
  try {
    await command('studio-scene-apply', { id })
    return true
  } catch (error) {
    console.log(`[scene-presets] studio-scene-apply ${id}: ${error?.message ?? error}`)
    return false
  }
}
const sceneLayout = (patch) =>
  gpuiApp
    ? command('studio-scene-layout', { patch })
    : evaluate(`window.__videorcSmokeScenePresets.layout(${JSON.stringify(patch)}); return true`)
/** `background(slotId)`: Electron's slots hold the bundled pictures by
 * number (bg-01 holds builtin-bg-01); null takes it off. */
const sceneBackground = (slotId) =>
  gpuiApp
    ? command('studio-scene-background', {
        background: slotId === null ? null : { assetId: `builtin-${slotId}` }
      })
    : evaluate(
        `window.__videorcSmokeScenePresets.background(${JSON.stringify(slotId)}); return true`
      )
/** Electron reloads its renderer; GPUI has none, so the app itself restarts
 * on the same profile: the state must come back from what it saved. */
const restartRenderer = async () => {
  if (!gpuiApp) {
    await evaluate(`window.location.reload(); return true`).catch(() => {})
    return
  }
  ws?.close()
  await launched.stop()
  launched = await launch()
  smoke = launched.connections['preview-motion-ready']
  ws = await connectBackend(launched.connections['backend-ready'], timeoutMs)
}
const waitFor = async (predicate, description) => {
  const until = Date.now() + timeoutMs
  console.log(`[scene-presets] Waiting for ${description}`)
  let lastState = null
  let lastError = null
  while (Date.now() < until) {
    try {
      lastState = await state()
      lastError = null
    } catch (error) {
      if (!/not ready|destroyed|navigation|context/i.test(String(error))) throw error
      lastError = String(error)
    }
    if (lastState && predicate(lastState)) return lastState
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(
    `Timed out: ${description}; last error: ${lastError}; last state: ${JSON.stringify(lastState)}`
  )
}
// Save is off while a scene commit is in flight, and on Linux the Clips ring
// re-arms (and commits) after a source change, so a save can land in that
// window: wait for Save like a user would and name each refusal. save()
// writes the library and returns at once; the list reaches the smoke state on
// a later render, so one read can miss it or show the old entry (ogre,
// 2026-11-06).
const saveScene = async (name, updateId) => {
  const args = [name, updateId]
    .filter((value) => value !== undefined)
    .map((value) => JSON.stringify(value))
  const before = (await state()).scenes.find((scene) => scene.id === updateId)?.updatedAt
  const started = Date.now()
  for (;;) {
    if (gpuiApp) {
      const params = updateId === undefined ? { name } : { name, updateId }
      const answer = await command('studio-scene-save', params).catch((error) => ({ error }))
      if (!answer.error) {
        // Electron's save marks the saved scene as the one on stream. The
        // GPUI command applies it, which a switch still landing can refuse:
        // apply it again, and fail if it never goes on.
        if (answer.applied !== true && !(await applyScene(answer.id)))
          throw new Error(`Saved ${name} never went on stream: ${JSON.stringify(answer)}`)
        await waitFor(
          (now) => now.activeId === answer.id && !now.pendingId && !now.pendingLayout,
          `${name} on stream after its save`
        )
        break
      }
      const current = await state()
      if (current.canSave)
        throw new Error(`Save refused with Save on: ${name}: ${answer.error.message}`)
      console.log(`[scene-presets] ${name}: Save was off, waiting: ${answer.error.message}`)
      if (Date.now() - started > timeoutMs) throw new Error(`Save stayed off: ${name}`)
      await waitFor((now) => now.canSave, `Save on for ${name}`)
      continue
    }
    const attempt = await evaluate(`
      const hook = window.__videorcSmokeScenePresets;
      const current = hook.state();
      const saved = hook.save(${args.join(', ')});
      const d = current.diagnostics ?? {};
      return { saved, canSave: current.canSave, pendingId: current.pendingId,
        pendingLayout: current.pendingLayout, replay: d.replay?.state ?? null,
        replayStartInFlight: d.replay?.startInFlight ?? null,
        visualTransactionPending: d.visualTransactionPending ?? null,
        sourceDeviceSwitchPending: d.sourceDeviceSwitchPending ?? null,
        layoutIntentAwaitingProof: d.layoutIntentAwaitingProof ?? null,
        sceneGesturePending: d.sceneGesturePending ?? null,
        confirmedSceneRevision: d.confirmedSceneRevision ?? null,
        backendSceneRevision: d.backendSceneRevision ?? null };
    `)
    if (attempt.saved === true) break
    if (attempt.canSave && attempt.layoutIntentAwaitingProof === null) {
      throw new Error(`Save refused with Save on: ${name}: ${JSON.stringify(attempt)}`)
    }
    console.log(`[scene-presets] ${name}: Save was off, waiting: ${JSON.stringify(attempt)}`)
    if (Date.now() - started > timeoutMs) throw new Error(`Save stayed off: ${name}`)
    await waitFor((current) => current.canSave, `Save on for ${name}`)
  }
  const saved = (current) =>
    current.scenes.find(
      (scene) =>
        scene.name === name &&
        (updateId === undefined || scene.id === updateId) &&
        scene.updatedAt !== before
    )
  const scene = saved(await waitFor((current) => Boolean(saved(current)), `saved scene ${name}`))
  console.log(`[scene-presets] ${name} listed ${Date.now() - started} ms after save`)
  return scene
}
const assertCameraOff = (current, description) => {
  assert.equal(current.visual.sources.cameraOff, true, `${description}: Camera Off intent missing`)
  assert.equal(current.visual.sources.cameraId, undefined, `${description}: camera reactivated`)
}
const chooseCameraOff = async () => {
  if (gpuiApp) {
    const id = (await state()).activeId
    await command('select-camera-device', { off: true })
    await applyScene(id)
  } else
    await evaluate(`
    const id = window.__videorcSmokeScenePresets.state().activeId;
    await window.__videorcSmokeScenePresets.pickCameraOff();
    return await window.__videorcSmokeScenePresets.apply(id);
  `)
  return waitFor(
    (current) =>
      current.canSave &&
      current.visual.sources.cameraOff === true &&
      !current.visual.sources.cameraId,
    'confirmed Camera Off'
  )
}
/** The Sources page's Refresh button, as a person presses it. */
const gpuiRefreshDevices = async () => {
  await command('open-tab', { tab: 'sources' })
  await command('ui-click', { id: 'sources-refresh' })
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 100))
    const found = await command('ui-find', { id: 'sources-refresh' }).catch(() => null)
    const node = found?.node ?? found?.nodes?.[0] ?? found
    if (node && node.disabled !== true && node.enabled !== false) return true
  }
  throw new Error('Device refresh did not finish.')
}
const refreshDevices = () =>
  gpuiApp
    ? gpuiRefreshDevices()
    : evaluate(`
  await openTab('sources');
  // Scoped to the Sources page: Destinations → Upcoming has its own Refresh,
  // which stays mounted (and may be throttled) once that page was visited.
  const sourcesPage = () => document.querySelector('[data-videorc-sources-page]') ?? document;
  const findRefresh = () =>
    [...sourcesPage().querySelectorAll('button')].find((entry) => entry.textContent?.trim() === 'Refresh');
  // The Sources page is lazy and an earlier refresh may still be running
  // (ogre, 2026-10-12): wait for an enabled button instead of failing at once.
  const readyBy = Date.now() + ${timeoutMs};
  let button = findRefresh();
  while ((!button || button.disabled) && Date.now() < readyBy) {
    await sleep(25);
    button = findRefresh();
  }
  if (!button || button.disabled) throw new Error('Device refresh unavailable.');
  button.click();
  // A frame, or 100 ms when none comes: a window that isn't painting (screen
  // off, hidden) never runs requestAnimationFrame, and this whole eval hung
  // for its 120 s timeout (ogre, DPMS off, 2026-10-13).
  await new Promise((resolve) => { requestAnimationFrame(() => resolve()); setTimeout(resolve, 100); });
  const deadline = Date.now() + ${timeoutMs};
  while (Date.now() < deadline) {
    const refreshed = [...sourcesPage().querySelectorAll('button')].find((entry) => entry.textContent?.trim() === 'Refresh');
    if (refreshed && !refreshed.disabled) return true;
    await sleep(25);
  }
  throw new Error('Device refresh did not finish.');
`)
try {
  ws = await connectBackend(launched.connections['backend-ready'], timeoutMs)
  // The Studio renders once the scene library's reader has loaded (its own
  // chunk), so the actions arrive a moment after the backend connects.
  const fresh = await waitFor(
    (current) => Array.isArray(current?.scenes),
    'renderer scene-preset actions ready'
  )
  assert.equal(fresh.scenes.length, 4, 'a fresh profile has four default scenes')
  await requestSmokeCommand(smoke, 'enable-synthetic-source', { settleMs: 500 }, { timeoutMs })
  // The fixture belongs to the scene now: the transient synthetic toggle
  // leaves a display id behind, which a saved scene correctly restores.
  if (gpuiApp) {
    const scenes = await command('studio-scenes-state')
    const scene = scenes.library.find((entry) => entry.id === scenes.onStreamId)
    scene.shows = { kind: 'test-pattern' }
    assert.equal((await command('studio-scene-edit', { scene })).edited, true)
  } else
    assert.equal(
      await evaluate(`
    const library = JSON.parse(window.__videorcUiSettings?.getItem('videorc.scenes.v2'));
    const scene = library.scenes.find((entry) => entry.id === library.onStreamId);
    scene.shows = {kind: 'test-pattern'};
    return await window.__videorcSmokeScenePresets.edit(scene);
  `),
      true
    )
  await (gpuiApp
    ? command('select-camera-device', { settleMs: 500 })
    : requestSmokeCommand(smoke, 'select-camera-device', { settleMs: 500 }, { timeoutMs }))
  if (gpuiApp) {
    await command('studio-capture-configure', {
      config: { video: { preset: 'custom', width: 640, height: 360, fps: 30, bitrateKbps: 2000 } }
    })
    await sceneLayout({ layoutPreset: 'screen-only', cameraZoom: 125 })
  } else
    await evaluate(
      `window.__videorcSmokeScenePresets.configure({video: {preset: 'custom', width: 640, height: 360, fps: 30, bitrateKbps: 2000}}); window.__videorcSmokeScenePresets.layout({layoutPreset: 'screen-only', cameraZoom: 125}); return true`
    )
  await waitFor(
    (current) => current.canSave && current.visual.layout.layoutPreset === 'screen-only',
    'initial scene'
  )
  await sceneBackground('bg-01')
  await waitFor(
    (current) => current.canSave && current.visual.background?.assetId === 'builtin-bg-01',
    'first background'
  )
  assertCameraOff(await chooseCameraOff(), 'before saving A')
  const first = await saveScene('Smoke A')
  assert.equal(first.visual.sources.cameraOff, true)
  await (gpuiApp
    ? command('select-camera-device', { settleMs: 500 })
    : requestSmokeCommand(smoke, 'select-camera-device', { settleMs: 500 }, { timeoutMs }))
  await waitFor(
    (current) =>
      current.canSave &&
      current.visual.sources.cameraOff === false &&
      Boolean(current.visual.sources.cameraId),
    'Camera On before saving B'
  )
  let second = await saveScene('Smoke B')
  // Plan 231 D11: edits stay in B; a layout no longer leaves a scene.
  // D9 keeps the shared camera; D11 saves framing and background edits in B.
  await sceneLayout({ layoutPreset: 'screen-only', cameraZoom: 175 })
  await waitFor(
    (current) =>
      current.canSave && current.activeId === second.id && current.visual.layout.cameraZoom === 175,
    'second framing'
  )
  // Apply the background after the layout settles to exercise independent user edits.
  await sceneBackground('bg-02')
  await waitFor(
    (current) => current.canSave && current.visual.background?.assetId === 'builtin-bg-02',
    'second background'
  )
  second = await saveScene('Smoke B', second.id)
  assert.equal(second.visual.sources.cameraOff, false)
  assert.deepEqual(
    (await state()).scenes.find((scene) => scene.id === first.id)?.visual,
    { ...first.visual, sources: second.visual.sources },
    "B's edits left Smoke A as it was saved"
  )
  assert.equal(await applyScene(first.id), true)
  await waitFor(
    (current) => current.canSave && current.activeId === first.id,
    'scene A keeps the shared Camera On'
  )
  await refreshDevices()
  const sharedOn = await state()
  assert.equal(sharedOn.visual.sources.cameraOff, false, 'D9 keeps the selected camera on')
  assert.equal(sharedOn.visual.sources.cameraId, second.visual.sources.cameraId)
  assert.equal(await applyScene(second.id), true)
  const restoredOn = await waitFor(
    (current) => current.canSave && current.activeId === second.id,
    'scene B keeps the shared Camera On'
  )
  assert.equal(restoredOn.visual.sources.cameraOff, false)
  assert.equal(restoredOn.visual.sources.cameraId, second.visual.sources.cameraId)
  assert.equal(restoredOn.modified, false)
  // D9: Camera Off applies to every scene, including A.
  first.visual.sources = { ...(await chooseCameraOff()).visual.sources }
  // Update B with explicit Off so both encoded backgrounds also exercise Off
  // through the live apply and final stop, without changing audio ownership.
  assertCameraOff(await chooseCameraOff(), 'before updating B')
  second = await saveScene('Smoke B', second.id)
  assert.equal(second.visual.sources.cameraOff, true)
  try {
    await requestSmokeCommand(
      smoke,
      'open-tab',
      gpuiApp ? { tab: 'studio' } : { tab: 'studio', waitFor: '[data-videorc-preview-card]' },
      { timeoutMs }
    )
    for (let pass = 0; pass < 2 && gpuiApp; pass++) {
      const theme = pass === 0 ? 'dark' : 'light'
      await command('ui-appearance', { theme })
      const capture = await command('capture-page', { name: `scene-presets-${theme}` })
      console.log(`Scene library UI evidence: ${capture.file}`)
    }
    if (gpuiApp) await command('ui-appearance', { theme: null })
    for (let pass = 0; pass < 2 && !gpuiApp; pass++) {
      const theme = await evaluate(
        `await waitFor('button[aria-label="Actions for Smoke A"]'); const card = [...document.querySelectorAll('button')].find((entry) => entry.textContent?.includes('Smoke A')); card?.scrollIntoView({block: 'center'}); await new Promise((resolve) => { requestAnimationFrame(() => resolve()); setTimeout(resolve, 100); }); return document.documentElement.classList.contains('dark') ? 'dark' : 'light'`
      )
      const capture = await requestSmokeCommand(
        smoke,
        'capture-page',
        { name: `scene-presets-${theme}` },
        { timeoutMs }
      )
      console.log(`Scene library UI evidence: ${capture.file}`)
      await evaluate(
        `document.querySelector('button[aria-label="Toggle color theme"]')?.click(); await sleep(200); return true`
      )
    }
  } catch (error) {
    console.warn(`UI capture unavailable: ${error.message}`)
  }

  assert.equal(first.visual.layout.layoutPreset, second.visual.layout.layoutPreset)
  await applyScene(first.id)
  await waitFor(
    (current) => current.canSave && current.activeId === first.id,
    'apply first saved scene'
  )
  assert.deepEqual((await state()).visual, first.visual)
  const bad = {
    ...second.visual,
    sources: {
      ...second.visual.sources,
      testPattern: false,
      screenId: undefined,
      windowId: 'window-that-does-not-exist'
    }
  }
  assert.equal(await applyScene(second.id, bad), false)
  assert.equal((await state()).activeId, first.id)
  // Plan 210 D3: an edit made while a saved scene is on saves into it, so
  // the checkpoint is never "modified" and the library carries the edit.
  await sceneLayout({ cameraZoom: 145 })
  await waitFor(
    (current) =>
      current.canSave &&
      !current.modified &&
      current.visual.layout.cameraZoom === 145 &&
      current.scenes.find((scene) => scene.id === first.id)?.visual.layout.cameraZoom === 145,
    'auto-saved working checkpoint'
  )
  if (gpuiApp)
    knownGap(
      'P588/P1294 (#2681)',
      "GPUI has no background slot library (the ten bundled pictures are a fixed set), so removeBackground('bg-03') and backgroundSlots can't be checked"
    )
  else {
    await evaluate(`window.__videorcSmokeScenePresets.removeBackground('bg-03'); return true`)
    await waitFor(
      (current) =>
        current.backgroundSlots.some((slot) => slot.id === 'bg-03' && slot.assetId === null),
      'background removal'
    )
  }
  await restartRenderer()
  await waitFor(
    (current) =>
      current.canSave && current.activeId === first.id && current.visual.layout.cameraZoom === 145,
    'renderer restart checkpoint'
  )
  const beforeRecording = await state()
  writeFileSync(
    join(outputDirectory, 'before-recording.json'),
    JSON.stringify(beforeRecording, null, 2)
  )
  assertCameraOff(beforeRecording, 'working checkpoint after renderer restart')
  if (!gpuiApp)
    assert.equal(beforeRecording.backgroundSlots.find((slot) => slot.id === 'bg-03').assetId, null)
  const directory = await requestSmokeCommand(
    smoke,
    'authorize-smoke-resource',
    { path: outputDirectory, kind: 'output-directory' },
    { timeoutMs }
  )
  const started = await request(ws, timeoutMs, 'session.start', {
    sources: beforeRecording.visual.sources,
    layout: beforeRecording.visual.layout,
    background: {
      ...beforeRecording.visual.background,
      managedAssetPath: 'videorc-asset://background/code-demo.webp'
    },
    output: {
      recordEnabled: true,
      streamEnabled: false,
      outputDirectoryCapability: directory.capabilityId,
      video: { preset: 'custom', width: 640, height: 360, fps: 30, bitrateKbps: 2000 },
      rtmp: { preset: 'custom', serverUrl: '', streamKey: '' }
    }
  })
  await waitFor(
    (current) => ['recording', 'streaming'].includes(current.recording),
    'live provider state'
  )
  await applyScene(first.id)
  await waitFor((current) => current.activeId === first.id && !current.pendingId, 'live A')
  await new Promise((resolve) => setTimeout(resolve, 1700))
  await applyScene(second.id)
  await waitFor((current) => current.activeId === second.id && !current.pendingId, 'live B')
  assertCameraOff(await state(), 'live saved B')
  assert.equal((await request(ws, timeoutMs, 'recording.status')).sessionId, started.sessionId)
  await new Promise((resolve) => setTimeout(resolve, 1700))
  const stopped = await request(ws, timeoutMs, 'session.stop')
  await waitFor((current) => current.recording === 'idle', 'finished session')
  await refreshDevices()
  assertCameraOff(await state(), 'finished session after device refresh')
  const path = await resolveFinalRecordingPath({ started, stopped, timeoutMs })
  const quality = await analyzeRecording(path, {
    ffmpegPath: 'ffmpeg',
    ffprobePath: 'ffprobe',
    intendedFps: 30,
    expectAudio: false,
    gates: { requireMotion: false, avSyncTargetMs: Infinity, avSyncHardFailMs: Infinity }
  })
  const reports = writeReports(quality)
  assert.equal(quality.verdict.pass, true, JSON.stringify(quality.verdict.failures))
  // Sample the background ring, outside the inset synthetic source. Its pixels
  // must change with the two saved assets in the finished encoded artifact.
  const frame = (at) =>
    execFileSync('ffmpeg', [
      '-v',
      'error',
      '-ss',
      String(at),
      '-i',
      path,
      '-frames:v',
      '1',
      '-vf',
      'crop=32:32:0:0,scale=1:1',
      '-f',
      'rawvideo',
      '-pix_fmt',
      'rgb24',
      'pipe:1'
    ])
  const a = frame(0.8),
    b = frame(quality.metrics.durationSeconds - 0.6)
  assert.ok(
    a.reduce((sum, channel, index) => sum + Math.abs(channel - b[index]), 0) > 8,
    `Saved background pixels did not change: ${a} / ${b}`
  )
  // The camera control uses the existing real-device selection contract, not
  // a synthetic source relabeled as camera. A denied/unavailable/dark camera
  // must block acceptance; the visible artifact proves foreground pixels exist.
  await (gpuiApp
    ? command('select-camera-device', { settleMs: 500 })
    : requestSmokeCommand(smoke, 'select-camera-device', { settleMs: 500 }, { timeoutMs }))
  await sceneLayout({
    layoutPreset: 'camera-only',
    cameraZoom: 100,
    sourceVisibility: { camera: true, capture: true }
  })
  await waitFor(
    (current) =>
      current.canSave &&
      current.visual.layout.layoutPreset === 'camera-only' &&
      current.visual.sources.cameraId &&
      current.visual.layout.sourceVisibility.camera,
    'visible camera-only control'
  )
  await sceneBackground(null)
  await waitFor(
    (current) => current.canSave && current.visual.background === null,
    'camera-only without background asset'
  )
  const selectedCameraId = (await state()).visual.sources.cameraId
  const visibleCamera = await saveScene('Visible camera control')
  const setCameraVisible = async (visible) => {
    const scene = await request(ws, timeoutMs, 'scene.get')
    const camera = scene.sources.find((source) => source.kind === 'camera')
    assert.ok(camera, 'Camera source is unavailable for the visibility control')
    if (gpuiApp) {
      // The inspector's real switch: the camera selected on the Scene page's
      // stage, then "Visible in scene" pressed when it isn't as wanted.
      await command('open-tab', { tab: 'layout' })
      await command('scene-stage-select', { id: camera.id })
      await command('main-window-focus')
      // The switch itself, by its id: its row carries the same label.
      const found = await command('ui-find', { id: 'scene-source-visible-switch' })
      if (found?.element?.enabled === false)
        throw new Error('Camera visibility control unavailable')
      if (found?.element?.checked !== visible)
        await command('ui-click', { id: 'scene-source-visible-switch' })
    } else {
      await requestSmokeCommand(smoke, 'open-layout-tab', {}, { timeoutMs })
      await evaluate(`
      const select = [...document.querySelectorAll('button')].find((button) => button.getAttribute('aria-label') === ${JSON.stringify('Select ')} + ${JSON.stringify(camera.name)});
      if (!select || select.disabled) throw new Error('Camera inspector selection unavailable');
      select.click();
      // The id is on the Switch's hidden checkbox input (Base UI).
      const toggle = await waitFor(${JSON.stringify('[id="source-visible-' + camera.id + '"]')});
      if (toggle.disabled) throw new Error('Camera visibility control unavailable');
      if (toggle.checked !== ${visible}) toggle.click();
      return true;
    `)
    }
    const confirmed = await waitFor(
      (current) => current.canSave && current.visual.layout.sourceVisibility.camera === visible,
      `camera visibility ${visible}`
    )
    assert.equal(
      confirmed.visual.sources.cameraId,
      selectedCameraId,
      'Visibility cleared selected camera identity'
    )
    assert.equal(confirmed.visual.sources.cameraOff, false, 'Visibility became Camera Off')
    return confirmed
  }
  // Plan 210 D3: hiding the camera saves into the scene on stream.
  const autoSavedHidden = await setCameraVisible(false)
  assert.equal(autoSavedHidden.modified, false)
  assert.equal(
    autoSavedHidden.scenes.find((scene) => scene.id === visibleCamera.id).visual.layout
      .sourceVisibility.camera,
    false
  )
  const hiddenCamera = await saveScene('Hidden camera', visibleCamera.id)
  assert.equal(hiddenCamera.visual.layout.sourceVisibility.camera, false)
  await sceneLayout({ cameraZoom: 110 })
  await waitFor(
    (current) =>
      current.canSave &&
      !current.modified &&
      current.visual.layout.cameraZoom === 110 &&
      !current.visual.layout.sourceVisibility.camera &&
      current.scenes.find((scene) => scene.id === visibleCamera.id)?.visual.layout.cameraZoom ===
        110,
    'hidden camera framing saved into the scene'
  )
  const hiddenCopy = await saveScene('Hidden camera copy')
  // D11: make a separate scene before showing the camera, keeping both hidden copies.
  const shownControl = await saveScene('Shown camera control')
  await waitFor(
    (current) => current.canSave && current.activeId === shownControl.id && !current.pendingLayout,
    'a separate scene for the visibility edit'
  )
  const shown = await setCameraVisible(true)
  assert.equal(shown.modified, false)
  for (const id of [hiddenCopy.id, hiddenCamera.id])
    assert.equal(
      shown.scenes.find((scene) => scene.id === id).visual.layout.sourceVisibility.camera,
      false
    )
  assert.equal(await applyScene(hiddenCamera.id), true)
  await waitFor(
    (current) =>
      current.canSave &&
      !current.modified &&
      current.activeId === hiddenCamera.id &&
      !current.visual.layout.sourceVisibility.camera,
    'saved hidden camera after show'
  )
  await restartRenderer()
  const hiddenRestart = await waitFor(
    (current) =>
      current.canSave &&
      !current.modified &&
      current.activeId === hiddenCamera.id &&
      !current.visual.layout.sourceVisibility.camera,
    'hidden camera checkpoint after renderer restart'
  )
  assert.equal(hiddenRestart.visual.sources.cameraId, selectedCameraId)
  assert.equal(hiddenRestart.visual.sources.cameraOff, false)

  // Preview smoke mode (VIDEORC_SMOKE_PREVIEW_MOTION, needed for the command
  // server) makes the renderer stop the preview camera whenever its camera
  // effect runs, which an apply triggers. On Linux a recording needs live
  // camera preview frames to start, so the stop ~0.8 s after an apply
  // refused the take ("the camera preview source(s) produced no frames";
  // ogre 2026-10-13). Let the apply settle, then make sure the camera is live
  // with fresh frames before starting.
  const ensureCameraPreviewLive = async (visual) => {
    await new Promise((resolve) => setTimeout(resolve, 1500))
    const deadline = Date.now() + timeoutMs
    let status = null
    while (Date.now() < deadline) {
      status = await request(ws, timeoutMs, 'preview.camera.status')
      if (status.state === 'live' && status.framesCaptured > 0 && (status.frameAgeMs ?? 0) < 1000)
        return status
      if (status.state !== 'starting') {
        await request(ws, timeoutMs, 'preview.camera.start', {
          sources: visual.sources,
          layout: visual.layout,
          video: { preset: 'custom', width: 640, height: 360, fps: 30, bitrateKbps: 2000 }
        })
      }
      await new Promise((resolve) => setTimeout(resolve, 250))
    }
    throw new Error(`Camera preview never went live before recording: ${JSON.stringify(status)}`)
  }
  const recordCameraVisibility = async (visual, liveTargetId) => {
    await ensureCameraPreviewLive(visual)
    const recordingDirectory = await requestSmokeCommand(
      smoke,
      'authorize-smoke-resource',
      { path: outputDirectory, kind: 'output-directory' },
      { timeoutMs }
    )
    const recording = await request(ws, timeoutMs, 'session.start', {
      sources: visual.sources,
      layout: visual.layout,
      background: null,
      output: {
        recordEnabled: true,
        streamEnabled: false,
        outputDirectoryCapability: recordingDirectory.capabilityId,
        video: { preset: 'custom', width: 640, height: 360, fps: 30, bitrateKbps: 2000 },
        rtmp: { preset: 'custom', serverUrl: '', streamKey: '' }
      }
    })
    let finished
    try {
      await waitFor(
        (current) => current.recording === 'recording',
        'confirmed visibility recording start'
      )
      const scene = await request(ws, timeoutMs, 'scene.get')
      assert.equal(scene.background ?? null, null)
      assert.equal(scene.sources.length, 1, 'Camera-only artifact has another foreground source')
      assert.equal(scene.sources[0].kind, 'camera')
      assert.equal(scene.sources[0].visible, visual.layout.sourceVisibility.camera)
      // This duration is the encoded workload after confirmed start, not a
      // readiness delay. Hidden analysis includes every frame from file start.
      await new Promise((resolve) => setTimeout(resolve, 1700))
      if (liveTargetId) {
        assert.equal(await applyScene(liveTargetId), true)
        await waitFor(
          (current) =>
            current.recording === 'recording' &&
            current.activeId === liveTargetId &&
            !current.pendingId &&
            !current.pendingLayout &&
            !current.visual.layout.sourceVisibility.camera,
          'confirmed atomic hidden live apply'
        )
        const rebuilt = await request(ws, timeoutMs, 'scene.get')
        assert.ok(
          rebuilt.sources.every((source) => !source.visible),
          'Live rebuild revealed hidden camera'
        )
        await new Promise((resolve) => setTimeout(resolve, 1700))
      }
    } finally {
      finished = await request(ws, timeoutMs, 'session.stop')
      await waitFor((current) => current.recording === 'idle', 'finished visibility recording')
    }
    const file = await resolveFinalRecordingPath({
      started: recording,
      stopped: finished,
      timeoutMs
    })
    const analysis = await analyzeRecording(file, {
      ffmpegPath: 'ffmpeg',
      ffprobePath: 'ffprobe',
      intendedFps: 30,
      expectAudio: false,
      gates: { requireMotion: false, avSyncTargetMs: Infinity, avSyncHardFailMs: Infinity }
    })
    writeReports(analysis)
    assert.equal(analysis.verdict.pass, true, JSON.stringify(analysis.verdict.failures))
    const metadata = execFileSync(
      'ffmpeg',
      [
        '-v',
        'error',
        '-i',
        file,
        '-an',
        '-vf',
        'signalstats,metadata=mode=print:file=-',
        '-f',
        'null',
        '-'
      ],
      { encoding: 'utf8', timeout: timeoutMs, maxBuffer: 32 * 1024 * 1024 }
    )
    return { frames: parseVisibilityFrames(metadata), count: analysis.metrics.observedFrames }
  }
  // The original visible snapshot was updated to Hidden. Restore its captured
  // visual as an explicit apply target for the independent positive control.
  assert.equal(await applyScene(hiddenCamera.id, visibleCamera.visual), true)
  await waitFor(
    (current) => current.canSave && current.visual.layout.sourceVisibility.camera,
    'visible artifact control apply'
  )
  const visibleArtifact = await recordCameraVisibility(visibleCamera.visual)
  assert.equal(await applyScene(hiddenCamera.id), true)
  await waitFor(
    (current) => current.canSave && !current.visual.layout.sourceVisibility.camera,
    'hidden artifact start intent'
  )
  const hiddenArtifact = await recordCameraVisibility(hiddenCamera.visual, hiddenCopy.id)
  const visibility = evaluateVisibilityArtifacts({
    visibleFrames: visibleArtifact.frames,
    visibleCount: visibleArtifact.count,
    hiddenFrames: hiddenArtifact.frames,
    hiddenCount: hiddenArtifact.count
  })
  writeFileSync(
    join(outputDirectory, 'scene-visibility-artifact.json'),
    JSON.stringify(
      {
        fixture: 'selected real camera; camera-only; no background asset',
        hiddenBoundary:
          'atomic hidden session.start and confirmed hidden live apply; all decoded frames',
        ...visibility
      },
      null,
      2
    )
  )
  assert.equal(visibility.pass, true, visibility.failures.join('; '))
  if (knownGaps.length) {
    // Every other step passed; the GPUI app still lacks these.
    throw new Error(
      `Scene presets smoke FAIL on the KNOWN GAPS (every other step passed): ${knownGaps.join('; ')}`
    )
  }
  console.log(
    `Scene presets smoke PASS: atomic apply, Camera Off/On round trips, exact source refusal, working restart, live switching, encoded background pixels and every-frame hidden-camera artifacts. ${reports.mdPath}`
  )
} finally {
  ws?.close()
  await launched.stop()
}
