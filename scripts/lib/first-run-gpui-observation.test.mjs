import assert from 'node:assert/strict'
import { test } from 'node:test'
import { evaluateFirstRunSmokeStep } from './first-run-smoke-gate.mjs'
import {
  GPUI_FIRST_RUN_OBSERVATION_SKIPS,
  assertNoActiveGuard,
  buildNoDeviceStartsObservation,
  createFirstRunGuard,
  evaluateGpuiLaunchQuietPassive,
  frAndUiTreeAgree,
  gpuiFirstRunObservation,
  gpuiNotificationTexts,
  gpuiToneFacts
} from './first-run-gpui-observation.mjs'

const record = JSON.stringify({
  version: 2,
  status: 'in-progress',
  step: 'permissions',
  goal: null,
  updatedAt: '2026-11-28T09:54:13.092Z'
})
const dark = { theme: 'dark', increaseContrast: false, inverse: false, shaderDim: 0.3, brightness: 1 }
const light = { ...dark, theme: 'light', inverse: true, shaderDim: 0, brightness: 1 }
const rows = ['screen-recording', 'system-audio', 'microphone', 'camera'].map((id) => ({
  id,
  state: 'granted',
  required: id !== 'camera',
  checking: false
}))
const cleanNotifications = () => ({ hook: true, bellCount: 0, toasts: [], entries: [] })
const fr = (over = {}) => ({
  open: true,
  openedEver: true,
  workspaceBeforeSetup: false,
  mode: 'first-run',
  step: 'permissions',
  position: 1,
  count: 5,
  goal: null,
  primary: 'Continue',
  backdrop: {
    look: 'polished',
    mode: 'moving',
    reason: null,
    presentedFrames: 100,
    mountToMovingMs: 279
  },
  tone: dark,
  look: { layoutPreset: null, liveBackground: null },
  rowsReady: true,
  rows,
  layoutOptions: [],
  record,
  ...over
})

test('the fresh permissions card passes the shared gate with real runtime readings', () => {
  const o = gpuiFirstRunObservation(
    fr(),
    { recordRaw: record },
    { notifications: cleanNotifications(), ui: { sidebarVisible: false, primaryCount: 1 } }
  )
  const result = evaluateFirstRunSmokeStep('fresh', o)
  assert.deepEqual(result.failures, [])
  assert.equal(evaluateFirstRunSmokeStep('moving', o).pass, true)
})

test('missing or failing look, workspaceBeforeSetup, primaryCount, or sidebar fails the gate', () => {
  const openWithoutTree = gpuiFirstRunObservation(
    fr(),
    { recordRaw: record },
    { notifications: cleanNotifications() }
  )
  assert.equal(openWithoutTree.primaryCount, null)
  assert.equal(openWithoutTree.sidebar, null)
  assert.equal(evaluateFirstRunSmokeStep('fresh', openWithoutTree).pass, false)

  const sidebarLeakedWhileOpen = gpuiFirstRunObservation(
    fr(),
    { recordRaw: record },
    { notifications: cleanNotifications(), ui: { sidebarVisible: true, primaryCount: 1 } }
  )
  assert.equal(evaluateFirstRunSmokeStep('fresh', sidebarLeakedWhileOpen).pass, false)

  const workspaceFlashedBeforeSetup = gpuiFirstRunObservation(
    fr({ workspaceBeforeSetup: true }),
    { recordRaw: record },
    { notifications: cleanNotifications(), ui: { sidebarVisible: false, primaryCount: 1 } }
  )
  assert.equal(evaluateFirstRunSmokeStep('fresh', workspaceFlashedBeforeSetup).pass, false)

  const missingLookId = gpuiFirstRunObservation(
    fr({ backdrop: { mode: 'moving', reason: null, presentedFrames: 100, mountToMovingMs: 200 } }),
    { recordRaw: record },
    { notifications: cleanNotifications(), ui: { sidebarVisible: false, primaryCount: 1 } }
  )
  assert.equal(missingLookId.look, null)
  assert.equal(evaluateFirstRunSmokeStep('moving', missingLookId).pass, false)

  const closedWithoutSidebar = gpuiFirstRunObservation(
    fr({
      open: false,
      step: null,
      position: null,
      count: null,
      primary: null,
      backdrop: { mode: 'starting', reason: null, presentedFrames: null, mountToMovingMs: null }
    }),
    { recordRaw: JSON.stringify({ ...JSON.parse(record), status: 'done', step: 'destinations' }) },
    { notifications: cleanNotifications(), ui: { sidebarVisible: false } }
  )
  assert.equal(closedWithoutSidebar.sidebar, false)
  assert.equal(
    evaluateFirstRunSmokeStep('finish', { ...closedWithoutSidebar, pressedPrimary: 'Open Studio' })
      .pass,
    false
  )
})

test('a backdrop that is still under reduced motion has no canvas', () => {
  const o = gpuiFirstRunObservation(
    fr({ backdrop: { mode: 'still', reason: 'reduced-motion', presentedFrames: null } }),
    { recordRaw: record },
    { notifications: cleanNotifications(), ui: { primaryCount: 1 } }
  )
  assert.equal(o.canvasCount, 0)
  assert.equal(evaluateFirstRunSmokeStep('reduced-motion', o).pass, true)
})

test('the tone facts are the CSS the gate expects, dark and light, with more contrast', () => {
  assert.deepEqual(gpuiToneFacts(dark).pictureFilter, 'none')
  assert.match(gpuiToneFacts(dark).posterFilter, /^brightness\(0\.\d+\)$/)
  assert.equal(gpuiToneFacts(light).pictureFilter, 'invert(1)')
  assert.equal(
    gpuiToneFacts({ ...light, increaseContrast: true, brightness: 0.85 }).pictureFilter,
    'invert(1) brightness(0.85)'
  )
  for (const tone of [dark, light, { ...light, increaseContrast: true, brightness: 0.85 }]) {
    const o = gpuiFirstRunObservation(
      fr({ tone }),
      { recordRaw: record },
      { notifications: cleanNotifications(), ui: { primaryCount: 1 } }
    )
    assert.deepEqual(evaluateFirstRunSmokeStep('tone', o).failures, [], JSON.stringify(tone))
  }
})

test('a closed setup reads as the workspace when ui-tree confirms the sidebar', () => {
  const o = gpuiFirstRunObservation(
    fr({
      open: false,
      step: null,
      position: null,
      count: null,
      primary: null,
      backdrop: { mode: 'starting', reason: null, presentedFrames: null, mountToMovingMs: null }
    }),
    { recordRaw: JSON.stringify({ ...JSON.parse(record), status: 'done', step: 'destinations' }) },
    { notifications: cleanNotifications(), ui: { sidebarVisible: true } }
  )
  assert.equal(o.setup, null)
  assert.equal(o.sidebar, true)
  assert.equal(o.retainedContextsLost, true)
})

test('notifications-state toasts and entries feed observation.toasts and fail the gate on errors', () => {
  assert.equal(gpuiNotificationTexts(null), null)
  assert.equal(gpuiNotificationTexts({ hook: false, toasts: [], entries: [] }), null)

  const fromToast = gpuiFirstRunObservation(
    fr(),
    { recordRaw: record },
    {
      notifications: {
        hook: true,
        toasts: [{ id: 't1', text: 'Videorc hit a problem: unexpected' }],
        entries: []
      },
      ui: { primaryCount: 1 }
    }
  )
  assert.equal(evaluateFirstRunSmokeStep('fresh', fromToast).pass, false)

  const fromBellEntry = gpuiFirstRunObservation(
    fr(),
    { recordRaw: record },
    {
      notifications: {
        hook: true,
        toasts: [],
        entries: [{ title: 'Videorc hit a problem', detail: 'backend failed' }]
      },
      ui: { primaryCount: 1 }
    }
  )
  assert.equal(evaluateFirstRunSmokeStep('fresh', fromBellEntry).pass, false)

  const clipsFailure = gpuiFirstRunObservation(
    fr({
      open: false,
      step: null,
      position: null,
      count: null,
      primary: null,
      backdrop: { mode: 'starting', reason: null, presentedFrames: null, mountToMovingMs: null }
    }),
    {
      recordRaw: JSON.stringify({ ...JSON.parse(record), status: 'done', step: 'sound' }),
      configRaw: JSON.stringify({ layout: { layoutPreset: 'screen-only' } }),
      registryRaw: JSON.stringify({ live: { activeId: 'silk' }, activeSlotId: null })
    },
    {
      notifications: {
        hook: true,
        toasts: [],
        entries: [{ title: "Clips couldn't start", detail: 'no capture source' }]
      },
      ui: { sidebarVisible: true }
    }
  )
  const wsResult = evaluateFirstRunSmokeStep('workspace-look', {
    ...clipsFailure,
    committedLayout: 'screen-only',
    committedBackground: 'silk',
    chosenLayout: 'screen-only',
    chosenBackground: 'silk',
    watchMs: 10_100,
    refusedStarts: []
  })
  assert.equal(wsResult.pass, false)
  assert.ok(wsResult.failures.some((msg) => msg.includes('Clips failure toast')))
})

test('strict no-device-starts guard refuses unfinished overwrites and catches open-time device starts', () => {
  const idle = {
    camera: { state: 'idle', id: null, framesCaptured: 0 },
    screen: { state: 'idle', id: null, framesCaptured: 0 }
  }
  const liveCamera = {
    camera: { state: 'live', id: 'cam-1', framesCaptured: 12 },
    screen: { state: 'idle', id: null, framesCaptured: 0 }
  }
  const g = createFirstRunGuard({
    startMs: 1000,
    previewAtOpen: idle,
    allowExistingSources: false,
    label: 'recordings'
  })
  assert.throws(() => assertNoActiveGuard(g, 'startApp(livestreams)'), /unfinished no-device-starts/)

  const clean = buildNoDeviceStartsObservation({
    guard: g,
    previewBeforeLeave: idle,
    endMs: 5000,
    appLines: [{ at: 2000, line: 'INFO normal startup line' }]
  })
  assert.deepEqual(evaluateFirstRunSmokeStep('no-device-starts', clean).failures, [])

  const cameraStarted = buildNoDeviceStartsObservation({
    guard: g,
    previewBeforeLeave: liveCamera,
    endMs: 5000,
    appLines: [
      { at: 1500, line: '[capture-generation] source=camera id=cam-1 config=1280x720@30' }
    ]
  })
  const failed = evaluateFirstRunSmokeStep('no-device-starts', cameraStarted)
  assert.equal(failed.pass, false)
  assert.equal(failed.failures.length, 2)

  // Replay (lenient) keeps an already-live camera unchanged, still fails on new log starts.
  const replayGuard = createFirstRunGuard({
    startMs: 6000,
    previewAtOpen: liveCamera,
    allowExistingSources: true,
    label: 'replay'
  })
  const replayClean = buildNoDeviceStartsObservation({
    guard: replayGuard,
    previewBeforeLeave: liveCamera,
    endMs: 9000,
    appLines: []
  })
  assert.deepEqual(evaluateFirstRunSmokeStep('no-device-starts', replayClean).failures, [])
})

test('passive launch-quiet catches active toasts and unknown errors behind the bell', () => {
  assert.deepEqual(
    evaluateGpuiLaunchQuietPassive({
      notifications: cleanNotifications(),
      watchMs: 6100,
      setup: null,
      sidebar: true
    }).failures,
    []
  )
  assert.equal(
    evaluateGpuiLaunchQuietPassive({
      notifications: { hook: true, toasts: [{ id: '1', text: 'Unexpected toast' }], entries: [] },
      watchMs: 6100,
      setup: null,
      sidebar: true
    }).pass,
    false
  )
  assert.equal(
    evaluateGpuiLaunchQuietPassive({
      notifications: {
        hook: true,
        toasts: [],
        entries: [{ title: 'Videorc hit a problem', detail: 'crash' }]
      },
      watchMs: 6100,
      setup: null,
      sidebar: true
    }).pass,
    false
  )
})

test('GPUI observation skip catalog lists only remaining non-observed shared-gate fields', () => {
  const names = GPUI_FIRST_RUN_OBSERVATION_SKIPS.map((s) => s.name)
  assert.deepEqual(names, ['css-backdrop-filters', 'webgl-context-loss', 'whats-new'])
  const whatsNew = GPUI_FIRST_RUN_OBSERVATION_SKIPS.find((s) => s.name === 'whats-new')
  assert.match(whatsNew.reason, /KNOWN GAP P1433/)
})

test('frAndUiTreeAgree waits out unpainted transitions without hiding duplicate primaries or leaked sidebar', () => {
  assert.equal(
    frAndUiTreeAgree({ open: true, primary: 'Continue' }, { sidebarVisible: false, primaryCount: 0 }),
    false
  )
  assert.equal(
    frAndUiTreeAgree({ open: true, primary: 'Continue' }, { sidebarVisible: true, primaryCount: 1 }),
    false
  )
  assert.equal(
    frAndUiTreeAgree({ open: true, primary: 'Continue' }, { sidebarVisible: false, primaryCount: 1 }),
    true
  )
  assert.equal(
    frAndUiTreeAgree({ open: true, primary: 'Continue' }, { sidebarVisible: false, primaryCount: 2 }),
    true
  )
  assert.equal(
    frAndUiTreeAgree({ open: true, primary: null }, { sidebarVisible: false, primaryCount: 1 }),
    false
  )
  assert.equal(
    frAndUiTreeAgree({ open: true, primary: null }, { sidebarVisible: false, primaryCount: 0 }),
    true
  )
  assert.equal(frAndUiTreeAgree({ open: false, primary: null }, { sidebarVisible: false }), false)
  assert.equal(frAndUiTreeAgree({ open: false, primary: null }, { sidebarVisible: true }), true)
})
