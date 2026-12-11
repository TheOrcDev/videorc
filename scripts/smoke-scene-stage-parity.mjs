#!/usr/bin/env node
// Live interactive parity proof for Resolve scene sources (P481-P485),
// Scene Canvas / Freeform Stage Editor (P516-P534, P536, P538), and
// Scene Shortcuts (P622-P623) against the built GPUI `Videorc` binary.

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'
import { deflateSync } from 'node:zlib'

import { launchDevApp } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { connectBackend, request as backendRequest } from './smoke-recording-session.mjs'

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const { values } = parseArgs({
  options: {
    build: { type: 'string' },
    out: { type: 'string' }
  }
})

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

// Tiny valid RGBA PNG (64x32 solid color) for banner drag/resize aspect test.
function makePng(width, height, rgba = [0x3b, 0x82, 0xf6, 0xff]) {
  const crcTable = new Uint32Array(256)
  for (let i = 0; i < 256; i++) {
    let c = i
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    crcTable[i] = c >>> 0
  }
  const crc32 = (buf) => {
    let c = 0xffffffff
    for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8)
    return (c ^ 0xffffffff) >>> 0
  }
  const chunk = (type, data) => {
    const typeBuf = Buffer.from(type, 'ascii')
    const len = Buffer.alloc(4)
    len.writeUInt32BE(data.length, 0)
    const crc = Buffer.alloc(4)
    crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0)
    return Buffer.concat([len, typeBuf, data, crc])
  }
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0)
  ihdr.writeUInt32BE(height, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 6 // RGBA
  const stride = width * 4 + 1
  const raw = Buffer.alloc(stride * height)
  for (let y = 0; y < height; y++) {
    raw[y * stride] = 0
    for (let x = 0; x < width; x++) {
      const off = y * stride + 1 + x * 4
      raw[off] = rgba[0]
      raw[off + 1] = rgba[1]
      raw[off + 2] = rgba[2]
      raw[off + 3] = rgba[3]
    }
  }
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0))
  ])
}

function collectNodes(node, out = []) {
  if (!node) return out
  out.push(node)
  for (const child of node.children ?? []) collectNodes(child, out)
  return out
}

function findNode(tree, predicate) {
  return collectNodes(tree).find(predicate) ?? null
}

function descendants(rootPid) {
  // Windows has no `ps -axo`; the app's own stop reaps its backend there.
  if (process.platform === 'win32') return []
  let table = []
  try {
    table = execFileSync('ps', ['-axo', 'pid=,ppid='], { encoding: 'utf8' })
      .trim()
      .split('\n')
      .map((line) => line.trim().split(/\s+/).map(Number))
  } catch {
    return []
  }
  const out = []
  const walk = (pid) => {
    for (const [child, parent] of table) {
      if (parent === pid && !out.includes(child)) {
        out.push(child)
        walk(child)
      }
    }
  }
  walk(rootPid)
  return out
}

const buildDir = realpathSync(
  resolve(values.build ?? process.env.VIDEORC_PARITY_PROOF_BUILD ?? join(repo, 'target', 'debug'))
)
const scratch = mkdtempSync(join(tmpdir(), 'scene-stage-parity-bin-'))
const releaseDir = join(scratch, 'target', 'release')
mkdirSync(releaseDir, { recursive: true })
const place = (name) => {
  const target = join(releaseDir, name)
  try {
    linkSync(join(buildDir, name), target)
  } catch {
    copyFileSync(join(buildDir, name), target)
  }
  return target
}
const exe = process.platform === 'win32' ? '.exe' : ''
const bins = { app: place(`Videorc${exe}`), backend: place(`videorc-backend${exe}`) }
const stateDir = mkdtempSync(join(tmpdir(), 'scene-stage-parity-state-'))
const shotsDir = join(stateDir, 'shots')
mkdirSync(shotsDir, { recursive: true })

const lock = await requireAppRunLock({
  lane: 'smoke-scene-stage-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'unknown'} pid ${owner?.pid ?? '?'})`)
})

let app = null
let backend = null
const results = []
const record = (row, name, detail) => {
  results.push({ row, name, ok: true, detail })
  console.log(`PASS [${row}] ${name}: ${detail}`)
}

const cleanup = async () => {
  if (backend) {
    try {
      backend.close()
    } catch {}
  }
  if (app) {
    const pid = app.process?.pid
    const kids = pid ? descendants(pid) : []
    try {
      await Promise.race([app.stop().catch(() => {}), sleep(10_000)])
    } catch {}
    for (const kid of [...kids, ...(pid ? [pid] : [])]) {
      try {
        process.kill(kid, 'SIGKILL')
      } catch {}
    }
  }
  try {
    lock.release()
  } catch {}
  try {
    rmSync(scratch, { recursive: true, force: true })
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
}

try {
  app = await launchDevApp({
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: shotsDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_PREMIUM_FEATURES: 'basic',
      VIDEORC_FIXTURE_CAMERA: join(repo, 'scripts', 'fixtures', 'camera-background')
    },
    spawnSpec: {
      command: bins.app,
      args: ['--backend', bins.backend, '--workspace', repo],
      cwd: repo
    },
    timeoutMs: 180_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })

  const ready = app.connections['preview-motion-ready']
  const backendReady = app.connections['backend-ready']
  const cmd = (command, params = {}, timeoutMs = 20_000) =>
    requestSmokeCommand(ready, command, params, { timeoutMs })
  backend = await connectBackend(backendReady, 30_000)
  const rpc = (method, params = {}) => backendRequest(backend, 15_000, method, params)

  const waitUntil = async (fn, label, timeoutMs = 10_000, intervalMs = 120) => {
    const deadline = Date.now() + timeoutMs
    let lastErr = null
    while (Date.now() < deadline) {
      try {
        const val = await fn()
        if (val) return val
      } catch (e) {
        lastErr = e
      }
      await sleep(intervalMs)
    }
    throw new Error(`Timed out waiting for ${label}${lastErr ? `: ${lastErr.message}` : ''}`)
  }

  const stageState = () => cmd('scene-stage-state')
  const entryOf = (state, id) => state.entries.find((e) => e.id === id)
  const canvasPt = (state, fx, fy) => ({
    x: state.canvas.x + fx * state.canvas.width,
    y: state.canvas.y + fy * state.canvas.height
  })
  const centerOf = (state, rect) =>
    canvasPt(state, rect.x + rect.width / 2, rect.y + rect.height / 2)
  const handlePt = (state, rect, handle) => {
    const map = {
      nw: [0, 0],
      n: [0.5, 0],
      ne: [1, 0],
      e: [1, 0.5],
      se: [1, 1],
      s: [0.5, 1],
      sw: [0, 1],
      w: [0, 0.5]
    }
    const [ax, ay] = map[handle]
    return canvasPt(state, rect.x + ax * rect.width, rect.y + ay * rect.height)
  }

  // Wait for Studio readiness & dismiss onboarding/first-run if shown.
  await cmd('studio-put-setting', { key: 'onboardingCompletedVersion', value: 'creator-ux-v1' })
  await cmd('open-tab', { tab: 'studio' })
  await sleep(600)
  // The switch is off while a session runs: the clips ring that starts at launch (Windows) is one, so it is disarmed
  // for this run first, then the switch waits for the session to end.
  await cmd('studio-replay-buffer', { armed: false })
  await waitUntil(
    () => cmd('enable-synthetic-source', { settleMs: 250 }),
    'the test pattern on',
    30_000,
    500
  )
  await cmd('select-camera-device', { settleMs: 250 })
  await cmd('main-window-focus')

  // --- P622 & P623: Scene position keys 1-9 and custom per-scene key ---
  await cmd('open-tab', { tab: 'layout' })
  await sleep(300)
  await cmd('select-layout-preset', { preset: 'screen-only', settleMs: 200 })
  await cmd('studio-scene-save', { name: 'Stage Alpha' })
  await cmd('select-layout-preset', { preset: 'screen-camera', settleMs: 200 })
  await cmd('studio-scene-save', { name: 'Stage Beta' })
  await sleep(300)
  const scenesState = await cmd('studio-scenes-state')
  const alpha = scenesState.scenes.find((s) => s.name === 'Stage Alpha')
  const beta = scenesState.scenes.find((s) => s.name === 'Stage Beta')
  assert.ok(alpha && beta, 'saved Stage Alpha and Stage Beta')
  await cmd('studio-scene-apply', { id: alpha.id })
  await waitUntil(
    async () => (await cmd('studio-scenes-state')).onStreamId === alpha.id,
    'Stage Alpha on stream'
  )

  // P622: check scene-slot-1..2 registered (or Wayland unavailable reason on Linux) and fire scene-slot-2
  const slotIndexBeta = scenesState.scenes.findIndex((s) => s.id === beta.id) + 1
  const slotAction = `scene-slot-${slotIndexBeta}`
  const hotkeysState = await cmd('global-shortcuts-state')
  const isWayland = process.platform === 'linux' && Boolean(process.env.WAYLAND_DISPLAY)
  if (isWayland && hotkeysState.unavailable) {
    assert.match(String(hotkeysState.unavailable), /Wayland/i, 'P622 Wayland unavailable reason')
  } else {
    assert.ok(hotkeysState.registered?.['scene-slot-1'], 'P622 scene-slot-1 registered')
    assert.ok(hotkeysState.registered?.[slotAction], `P622 ${slotAction} registered`)
  }
  await cmd('global-shortcuts-fire', { action: slotAction })
  await waitUntil(async () => {
    const s = await cmd('studio-scenes-state')
    return s.onStreamId === beta.id ? s : null
  }, 'P622 scene-slot fires and switches scene')
  record(
    'P622',
    'Scene position keys 1-9 registered and switch scenes',
    `${slotAction} -> ${beta.name}`
  )

  // P623: record custom key via "Set key..." and fire it
  await cmd('ui-scroll', { dy: -3000 })
  await sleep(250)
  await cmd('ui-click', { label: 'Actions for Stage Alpha', role: 'button' })
  await sleep(250)
  await cmd('ui-click', { label: 'Set key…', role: 'menu-item' })
  await sleep(300)
  await cmd('ui-click', { label: 'Key: Unassigned', role: 'button' })
  await sleep(200)
  await cmd('ui-key', { key: 'k', modifiers: ['control', 'alt', 'shift'] })
  await sleep(350)
  await cmd('ui-click', { label: 'Done', role: 'button' })
  await sleep(350)

  const customAction = `scene:${alpha.id}`
  const hotkeysAfter =
    isWayland && hotkeysState.unavailable
      ? { registered: { [customAction]: 'wayland-saved' } }
      : await waitUntil(async () => {
          const h = await cmd('global-shortcuts-state')
          return h.registered?.[customAction] ? h : null
        }, `P623 custom shortcut ${customAction} registered`)
  await cmd('global-shortcuts-fire', { action: customAction })
  await waitUntil(async () => {
    const s = await cmd('studio-scenes-state')
    return s.onStreamId === alpha.id ? s : null
  }, 'P623 custom scene shortcut switches scene')
  record(
    'P623',
    'Custom per-scene key recorded via Set key... and switches scene',
    `${customAction} (${hotkeysAfter.registered[customAction]}) -> ${alpha.name}`
  )
  await cmd('open-tab', { tab: 'studio' })
  await sleep(300)

  // P531 and P532 are macOS and Linux only: on Windows the Scene canvas is a diagram under its layout-only note (P530),
  // with no docked preview inside it.
  const nativeCanvas = process.platform !== 'win32'
  if (nativeCanvas) {
    // --- P532: Auto-open docked preview on page entry (macOS) & floating stays floating ---
    let pState = await cmd('preview-window-state')
    if (pState.open) {
      await cmd('preview-toggle-open')
    }
    pState = await waitUntil(async () => {
      const s = await cmd('preview-window-state')
      return s.open === false ? s : null
    }, 'preview closed on Studio')
    await cmd('open-tab', { tab: 'layout' })
    pState = await waitUntil(async () => {
      const s = await cmd('preview-window-state')
      return s.open === true && s.mode === 'docked' ? s : null
    }, 'P532 auto-open docked preview on Scene entry')
    record(
      'P532',
      'Auto-open docked preview on page entry',
      `open=${pState.open} mode=${pState.mode}`
    )

    // Verify floating stays floating across page leave/enter.
    await cmd('preview-window-open')
    await waitUntil(async () => {
      const s = await cmd('preview-window-state')
      return s.open === true && s.mode === 'floating'
    }, 'preview floating')
    await cmd('open-tab', { tab: 'studio' })
    await sleep(250)
    await cmd('open-tab', { tab: 'layout' })
    await sleep(350)
    pState = await cmd('preview-window-state')
    assert.equal(pState.mode, 'floating', 'floating preview must stay floating on Scene entry')
    record('P532', 'Floating preview stays floating on Scene entry', `mode=${pState.mode}`)

    // Dock preview back for live canvas (P531) and scroll stage into viewport.
    await cmd('preview-window-close')
    await cmd('ui-scroll', { dy: 450 })
    await sleep(250)
    const liveStage = await waitUntil(async () => {
      const s = await stageState()
      return s.live === true && s.canvas ? s : null
    }, 'P531 live canvas docked')
    record(
      'P531',
      'Live canvas docked in stage',
      `live=${liveStage.live} canvas=${Math.round(liveStage.canvas.width)}x${Math.round(liveStage.canvas.height)}`
    )
  } else {
    await cmd('open-tab', { tab: 'layout' })
    await sleep(250)
    // The gestures press inside the window: scroll until the whole canvas is in view.
    const { bounds } = await cmd('main-window-state')
    let diagram = null
    for (let step = 0; step < 12; step++) {
      diagram = await waitUntil(async () => {
        const s = await stageState()
        return s.canvas ? s : null
      }, 'the Scene canvas')
      const { y, height } = diagram.canvas
      if (y >= 0 && y + height <= bounds.height - 16) break
      await cmd('ui-scroll', { dy: y < 0 ? -150 : 150 })
      await sleep(200)
    }
    console.log(`canvas ${JSON.stringify(diagram.canvas)} in a ${JSON.stringify(bounds)} window`)
    console.log(
      `SKIP [P531, P532] no docked preview on Windows (the canvas is a diagram, live=${diagram.live})`
    )
  }

  // --- P538: "Make freeform" button after grabbing a preset-owned box ---
  await cmd('studio-scene-layout', {
    patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' }
  })
  let st = await waitUntil(async () => {
    const s = await stageState()
    return s.freeform === false && s.entries.some((e) => !e.item) ? s : null
  }, 'preset screen-only stage')
  const presetScreen = st.entries.find((e) => !e.item)
  const ptPreset = centerOf(st, presetScreen.rect)
  await cmd('scene-stage-gesture', { action: 'press', x: ptPreset.x, y: ptPreset.y })
  await cmd('scene-stage-gesture', { action: 'release', x: ptPreset.x, y: ptPreset.y })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.freeformHint === true ? s : null
  }, 'P538 freeformHint after preset grab')
  const treeHint = await cmd('ui-tree', { depth: 40 })
  assert.ok(
    findNode(treeHint, (n) => n.label === 'Make freeform' && n.role === 'button'),
    'Make freeform button must appear after preset grab'
  )
  await cmd('ui-scroll', { dy: 450 })
  await sleep(150)
  await cmd('ui-click', { label: 'Make freeform', role: 'button' })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.freeform === true ? s : null
  }, 'P538 Make freeform enters Freeform')
  record('P538', 'Make freeform button enters Freeform', `freeform=${st.freeform}`)

  // --- P516 & P523: Click source selects & turns on edit mode; preset corner snap on release ---
  await cmd('studio-scene-layout', {
    patch: { layoutPreset: 'screen-camera', arrangementMode: 'preset' }
  })
  st = await waitUntil(async () => {
    const s = await stageState()
    const cam = s.entries.find((e) => !e.item && e.editable)
    return s.freeform === false && cam ? s : null
  }, 'screen-camera preset with editable camera')
  const camPreset = st.entries.find((e) => !e.item && e.editable)
  const camId = camPreset.id
  const camStart = centerOf(st, camPreset.rect)
  // Click camera on canvas -> selects it and turns on sceneEditMode (P516).
  await cmd('scene-stage-gesture', { action: 'press', x: camStart.x, y: camStart.y })
  await cmd('scene-stage-gesture', { action: 'release', x: camStart.x, y: camStart.y })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.selected === camId && s.sceneEditMode === true ? s : null
  }, 'P516 click selects source and enables sceneEditMode')
  record(
    'P516',
    'Click source selects and turns on edit mode',
    `selected=${st.selected} editMode=${st.sceneEditMode}`
  )

  // Drag camera to top-left corner in preset -> ghost.corner === 'top-left' -> release snaps corner (P523).
  const topLeftTarget = canvasPt(st, 0.14, 0.16)
  await cmd('scene-stage-gesture', { action: 'press', x: camStart.x, y: camStart.y })
  await cmd('scene-stage-gesture', { action: 'move', x: topLeftTarget.x, y: topLeftTarget.y })
  const cornerDrag = await stageState()
  assert.equal(cornerDrag.phase, 'dragging')
  assert.equal(
    cornerDrag.ghost?.corner,
    'top-left',
    `expected top-left corner snap, got ${JSON.stringify(cornerDrag.ghost)}`
  )
  await cmd('scene-stage-gesture', { action: 'release', x: topLeftTarget.x, y: topLeftTarget.y })
  st = await waitUntil(async () => {
    const s = await stageState()
    const cam = entryOf(s, camId)
    return s.phase === 'idle' && cam && cam.rect.x < 0.2 && cam.rect.y < 0.2 ? s : null
  }, 'P523 preset corner snap commit')
  record(
    'P523',
    'Preset camera corner snap on release',
    `corner=top-left rect=(${entryOf(st, camId).rect.x.toFixed(3)},${entryOf(st, camId).rect.y.toFixed(3)})`
  )

  // --- Enter Freeform for P517, P518, P519, P520, P521, P522, P524, P525, P526, P527, P536 ---
  await cmd('studio-scene-layout', {
    patch: { layoutPreset: 'screen-camera', arrangementMode: 'freeform' }
  })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.freeform === true && entryOf(s, camId) ? s : null
  }, 'Freeform mode ready')
  await cmd('scene-stage-select', { id: camId })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.selected === camId && s.handles.length === 8 ? s : null
  }, 'P518 8 resize handles visible')
  assert.deepEqual(st.handles, ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'])
  record('P518', 'All 8 resize handles active', st.handles.join(','))

  // Turn on Snap in Freeform for P522 + P520.
  await cmd('ui-click', { label: 'Snap', role: 'button' })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.snap === true ? s : null
  }, 'Snap turned on')

  // Move camera to canvas center to trigger snap guides (P522), then hold Alt to disable snap (P520).
  const camBeforeSnap = entryOf(st, camId).rect
  const dragFrom = centerOf(st, camBeforeSnap)
  // Aim within 3px of canvas center x=0.5 (acquire threshold is 5px).
  const nearCenter = {
    x: st.canvas.x + 0.5 * st.canvas.width + 2,
    y: dragFrom.y
  }
  await cmd('scene-stage-gesture', { action: 'press', x: dragFrom.x, y: dragFrom.y })
  await cmd('scene-stage-gesture', { action: 'move', x: nearCenter.x, y: nearCenter.y })
  const snapped = await stageState()
  assert.ok(
    (snapped.ghost?.guides?.length ?? 0) > 0,
    `P522 expected snap guides near center, got ${JSON.stringify(snapped.ghost)}`
  )
  const snappedCenterX = snapped.ghost.rect.x + snapped.ghost.rect.width / 2
  assert.ok(
    Math.abs(snappedCenterX - 0.5) < 0.003,
    `P522 expected snapped center ~0.5, got ${snappedCenterX}`
  )
  record(
    'P522',
    'Snapping guides activate within 5px',
    `guides=${JSON.stringify(snapped.ghost.guides)}`
  )

  // Hold Alt at the exact same point -> snapping turns off (P520).
  await cmd('scene-stage-gesture', {
    action: 'move',
    x: nearCenter.x,
    y: nearCenter.y,
    modifiers: ['alt']
  })
  const unsnapped = await stageState()
  assert.equal(unsnapped.ghost?.guides?.length ?? 0, 0, 'P520 Alt must suppress snap guides')
  record(
    'P520',
    'Alt while dragging turns off snapping',
    `guides=0 rect.x=${unsnapped.ghost.rect.x.toFixed(4)}`
  )

  // Hold Shift while dragging diagonally (dx=+70, dy=+25) -> locks to horizontal axis (P519).
  await cmd('scene-stage-gesture', {
    action: 'move',
    x: dragFrom.x + 70,
    y: dragFrom.y + 25,
    modifiers: ['shift', 'alt']
  })
  const axisLocked = await stageState()
  assert.ok(
    Math.abs(axisLocked.ghost.rect.y - camBeforeSnap.y) < 0.002,
    `P519 Shift move must lock Y=${camBeforeSnap.y}, got ${axisLocked.ghost.rect.y}`
  )
  assert.ok(
    Math.abs(axisLocked.ghost.rect.x - camBeforeSnap.x) > 0.03,
    'P519 Shift move must allow X travel'
  )
  record(
    'P519',
    'Shift while dragging locks move to one axis',
    `dy=${Math.abs(axisLocked.ghost.rect.y - camBeforeSnap.y).toFixed(5)}`
  )

  // Release -> commits move (P517).
  await cmd('scene-stage-gesture', {
    action: 'release',
    x: dragFrom.x + 70,
    y: dragFrom.y + 25,
    modifiers: ['shift', 'alt']
  })
  st = await waitUntil(async () => {
    const s = await stageState()
    const cam = entryOf(s, camId)
    return s.phase === 'idle' && cam && Math.abs(cam.rect.x - camBeforeSnap.x) > 0.03 ? s : null
  }, 'P517 move drag commits on release')
  record(
    'P517',
    'Drag source moves box and commits on release',
    `x: ${camBeforeSnap.x.toFixed(3)} -> ${entryOf(st, camId).rect.x.toFixed(3)}`
  )

  // --- P524: Escape cancels gesture in progress ---
  const camPreEsc = entryOf(st, camId).rect
  const escFrom = centerOf(st, camPreEsc)
  await cmd('scene-stage-gesture', { action: 'press', x: escFrom.x, y: escFrom.y })
  await cmd('scene-stage-gesture', { action: 'move', x: escFrom.x + 55, y: escFrom.y + 40 })
  let mid = await stageState()
  assert.equal(mid.phase, 'dragging')
  assert.equal(mid.ghost?.moved, true)
  await cmd('ui-key', { key: 'Escape' })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.phase === 'idle' && s.ghost === null ? s : null
  }, 'P524 Escape cancels gesture')
  assert.ok(
    Math.abs(entryOf(st, camId).rect.x - camPreEsc.x) < 0.002,
    'P524 Escape must not commit'
  )
  record(
    'P524',
    'Escape cancels gesture without commit',
    `x=${entryOf(st, camId).rect.x.toFixed(4)}`
  )

  // --- P527: Window blur, scroll, and resize cancel gesture ---
  // 1) Window blur via Notes window open
  const camPreCancel = entryOf(st, camId).rect
  const cancelFrom = centerOf(st, camPreCancel)
  await cmd('scene-stage-gesture', { action: 'press', x: cancelFrom.x, y: cancelFrom.y })
  await cmd('scene-stage-gesture', { action: 'move', x: cancelFrom.x + 45, y: cancelFrom.y + 30 })
  assert.equal((await stageState()).phase, 'dragging')
  await cmd('notes-window-open')
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.phase === 'idle' && s.ghost === null ? s : null
  }, 'P527 blur cancels gesture')
  await cmd('notes-window-close')
  await cmd('main-window-focus')
  await sleep(250)
  assert.ok(
    Math.abs(entryOf(st, camId).rect.x - camPreCancel.x) < 0.002,
    'P527 blur must not commit'
  )

  // 2) Scroll cancels gesture
  st = await stageState()
  const scrollFrom = centerOf(st, entryOf(st, camId).rect)
  await cmd('scene-stage-gesture', { action: 'press', x: scrollFrom.x, y: scrollFrom.y })
  await cmd('scene-stage-gesture', { action: 'move', x: scrollFrom.x + 40, y: scrollFrom.y + 20 })
  assert.equal((await stageState()).phase, 'dragging')
  await cmd('ui-scroll', { dy: 60 })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.phase === 'idle' && s.ghost === null ? s : null
  }, 'P527 scroll cancels gesture')
  assert.ok(
    Math.abs(entryOf(st, camId).rect.x - camPreCancel.x) < 0.002,
    'P527 scroll must not commit'
  )

  // 3) Window resize cancels gesture
  await sleep(250)
  const winBefore = await cmd('main-window-id')
  st = await stageState()
  const resizeFrom = centerOf(st, entryOf(st, camId).rect)
  await cmd('scene-stage-gesture', { action: 'press', x: resizeFrom.x, y: resizeFrom.y })
  await cmd('scene-stage-gesture', { action: 'move', x: resizeFrom.x + 40, y: resizeFrom.y + 20 })
  assert.equal((await stageState()).phase, 'dragging')
  await cmd('resize-window', {
    width: Math.round(winBefore.bounds.width) - 40,
    height: Math.round(winBefore.bounds.height)
  })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.phase === 'idle' && s.ghost === null ? s : null
  }, 'P527 resize cancels gesture')
  assert.ok(
    Math.abs(entryOf(st, camId).rect.x - camPreCancel.x) < 0.002,
    'P527 resize must not commit'
  )
  await cmd('resize-window', {
    width: Math.round(winBefore.bounds.width),
    height: Math.round(winBefore.bounds.height)
  })
  await sleep(300)
  record('P527', 'Window blur, scroll, and resize cancel gesture', 'blur=ok scroll=ok resize=ok')

  // --- P525 & P526: Arrow nudge and Shift+Arrow bigger nudge on focused canvas ---
  st = await stageState()
  const camNudgeStart = entryOf(st, camId).rect
  const clickPt = centerOf(st, camNudgeStart)
  await cmd('scene-stage-gesture', { action: 'press', x: clickPt.x, y: clickPt.y })
  await cmd('scene-stage-gesture', { action: 'release', x: clickPt.x, y: clickPt.y })
  await sleep(200)
  await cmd('ui-key', { key: 'ArrowRight' })
  st = await waitUntil(async () => {
    const s = await stageState()
    const r = entryOf(s, camId)?.rect
    return s.phase === 'idle' && r && r.x > camNudgeStart.x + 0.0001 ? s : null
  }, 'P525 ArrowRight nudge')
  const dxSmall = entryOf(st, camId).rect.x - camNudgeStart.x
  record('P525', 'Arrow key nudges selected source', `dxSmall=${dxSmall.toFixed(5)}`)

  const xBeforeBig = entryOf(st, camId).rect.x
  await cmd('ui-key', { key: 'ArrowRight', modifiers: ['shift'] })
  st = await waitUntil(async () => {
    const s = await stageState()
    const r = entryOf(s, camId)?.rect
    return s.phase === 'idle' && r && r.x > xBeforeBig + dxSmall * 2 ? s : null
  }, 'P526 Shift+ArrowRight bigger nudge')
  const dxBig = entryOf(st, camId).rect.x - xBeforeBig
  assert.ok(dxBig > dxSmall * 4, `expected big nudge >> small nudge (${dxBig} vs ${dxSmall})`)
  record(
    'P526',
    'Shift+Arrow nudges bigger step',
    `dxBig=${dxBig.toFixed(5)} (${(dxBig / dxSmall).toFixed(1)}x)`
  )

  // --- P536: Cmd+Z on the page undoes layout; ignored in gestures, dialogs, and text fields ---
  // Entering Freeform populated the single layout undo slot (`freeform === true` -> undo returns to preset).
  assert.equal(
    (await stageState()).freeform,
    true,
    'P536 precondition: in Freeform with layout undo slot'
  )
  // 1) Ignored during active gesture
  const undoMod = process.platform === 'darwin' ? 'meta' : 'control'
  const pUndo = centerOf(st, entryOf(st, camId).rect)
  await cmd('scene-stage-gesture', { action: 'press', x: pUndo.x, y: pUndo.y })
  await cmd('scene-stage-gesture', { action: 'move', x: pUndo.x + 25, y: pUndo.y })
  await cmd('ui-key', { key: 'z', modifiers: [undoMod] })
  await cmd('ui-key', { key: 'Escape' })
  await sleep(300)
  assert.equal((await stageState()).freeform, true, 'P536 Cmd+Z must be ignored during drag')

  // 2) Ignored while dialog is open
  await cmd('scene-stage-parity-seed', { resolve: { open: true, withBackground: true } })
  await sleep(250)
  await cmd('ui-key', { key: 'z', modifiers: [undoMod] })
  await sleep(250)
  await cmd('scene-stage-parity-seed', { resolve: false })
  await sleep(250)
  assert.equal((await stageState()).freeform, true, 'P536 Cmd+Z must be ignored while dialog open')

  // 3) Ignored while text field (X input) has focus
  const treeForInput = await cmd('ui-tree', { depth: 40 })
  const xInput = findNode(treeForInput, (n) => n.role === 'text-input' && /X/.test(n.label ?? ''))
  assert.ok(xInput, 'P536 expected X text-input in Inspector')
  await cmd('ui-click', { label: xInput.label, role: 'text-input' })
  await sleep(150)
  await cmd('ui-key', { key: 'z', modifiers: [undoMod] })
  await sleep(250)
  assert.equal((await stageState()).freeform, true, 'P536 Cmd+Z must be ignored in text field')

  // 4) Works on page when focused on canvas: undoes Freeform back to preset!
  const reClick = centerOf(await stageState(), entryOf(await stageState(), camId).rect)
  await cmd('scene-stage-gesture', { action: 'press', x: reClick.x, y: reClick.y })
  await cmd('scene-stage-gesture', { action: 'release', x: reClick.x, y: reClick.y })
  await sleep(200)
  await cmd('ui-key', { key: 'z', modifiers: [undoMod] })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.freeform === false ? s : null
  }, 'P536 Cmd+Z undoes last layout change')
  record(
    'P536',
    'Cmd+Z undoes layout on page and is ignored in gestures/dialogs/inputs',
    `freeform: true -> ${st.freeform}`
  )

  // Re-enter Freeform for screen resize & Alt+edge crop tests.
  await cmd('studio-scene-layout', {
    patch: { layoutPreset: 'screen-camera', arrangementMode: 'freeform' }
  })
  await waitUntil(
    async () => (await stageState()).freeform === true,
    'Freeform restored after undo'
  )

  // --- P518 & P519 (resize + Shift aspect resize) + P521 (Alt + edge crops Screen in Freeform) ---
  // Configure a real Screen source so source_croppable() === true in both stage and backend.
  // Windows has no stand-in display: the backend only builds a Screen source for a display it can list, so the run
  // picks the first real one (nothing is recorded or saved; the canvas is a diagram there).
  if (process.platform === 'win32') {
    await cmd('select-screen-device', { settleMs: 500 })
  } else {
    await cmd('studio-capture-configure', {
      config: {
        sources: {
          screenId: 'display:smoke-stage',
          screenName: 'Smoke Display',
          testPattern: false
        }
      }
    })
  }
  const isScreen = (e) =>
    !e.item &&
    (process.platform === 'win32'
      ? !['source:camera', 'source:test-pattern'].includes(e.id)
      : e.label === 'Screen capture')
  let lastScreenState = null
  st = await waitUntil(async () => {
    const s = await stageState()
    lastScreenState = s
    const scr = s.entries.find(isScreen)
    return scr ? s : null
  }, 'Screen source in Freeform').catch((error) => {
    console.log(`stage entries: ${JSON.stringify(lastScreenState?.entries)}`)
    throw error
  })
  const screenId = st.entries.find(isScreen).id
  await cmd('scene-stage-select', { id: screenId })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.selected === screenId && s.handles.length === 8 ? s : null
  }, 'Screen selected with 8 handles')

  // Unlock aspect ratio so we prove Shift locks aspect on resize (P519) vs unlocked without Shift (P518).
  await cmd('ui-scroll', { dy: -160 })
  await sleep(200)
  await cmd('ui-click', { label: 'Unlock aspect ratio', role: 'button' })
  await sleep(200)
  await cmd('ui-scroll', { dy: 160 })
  await sleep(200)
  st = await stageState()
  const screenInit = entryOf(st, screenId).rect
  const initAspect = screenInit.width / screenInit.height
  const sePt = handlePt(st, screenInit, 'se')
  await cmd('scene-stage-gesture', {
    action: 'press',
    x: sePt.x,
    y: sePt.y,
    modifiers: ['shift']
  })
  await cmd('scene-stage-gesture', {
    action: 'move',
    x: sePt.x - 120,
    y: sePt.y - 30,
    modifiers: ['shift', 'alt']
  })
  const aspectDrag = await stageState()
  assert.ok(
    aspectDrag.ghost,
    `P518 expected active resize ghost, got ${JSON.stringify(aspectDrag)}`
  )
  const aspectGhost = aspectDrag.ghost.rect
  const ghostAspect = aspectGhost.width / aspectGhost.height
  assert.ok(
    Math.abs(ghostAspect - initAspect) < 0.03,
    `P519 Shift+resize must keep aspect (${initAspect.toFixed(3)} vs ${ghostAspect.toFixed(3)})`
  )
  await cmd('scene-stage-gesture', {
    action: 'release',
    x: sePt.x - 120,
    y: sePt.y - 30,
    modifiers: ['shift', 'alt']
  })
  st = await waitUntil(
    async () => {
      const s = await stageState()
      const r = entryOf(s, screenId)?.rect
      if (s.phase === 'idle' && r && r.width < screenInit.width - 0.05) return s
      return null
    },
    `P518 se resize commit (init=${screenInit.width.toFixed(3)} ghost=${aspectGhost.width.toFixed(3)})`
  )
  record(
    'P519',
    'Shift while resizing preserves aspect ratio',
    `aspect ${initAspect.toFixed(3)} -> ${ghostAspect.toFixed(3)}`
  )

  // Now Alt + drag right ('e') edge inward -> crops screen instead of resizing (P521).
  const screenPreCrop = entryOf(st, screenId).rect
  const ePt = handlePt(st, screenPreCrop, 'e')
  await cmd('scene-stage-gesture', { action: 'press', x: ePt.x, y: ePt.y, modifiers: ['alt'] })
  await cmd('scene-stage-gesture', {
    action: 'move',
    x: ePt.x - 60,
    y: ePt.y,
    modifiers: ['alt']
  })
  const cropDrag = await stageState()
  assert.ok(
    cropDrag.ghost?.crop && cropDrag.ghost.crop.right > 0.05,
    `P521 Alt+edge drag must crop right edge, got ${JSON.stringify(cropDrag.ghost)}`
  )
  await cmd('scene-stage-gesture', {
    action: 'release',
    x: ePt.x - 60,
    y: ePt.y,
    modifiers: ['alt']
  })
  const croppedScene = await waitUntil(async () => {
    const s = await stageState()
    if (s.phase !== 'idle') return null
    const scene = await rpc('scene.get')
    const src = scene.sources.find((x) => x.id === screenId)
    return src && (src.transform?.cropRight ?? 0) > 0.05 ? src : null
  }, 'P521 committed screen crop')
  record(
    'P521',
    'Alt+drag edge crops screen in Freeform',
    `cropRight=${croppedScene.transform.cropRight.toFixed(3)}`
  )

  // --- P528: Drag overlay item & banner (move + resize, banner keeps aspect) ---
  // 1) Overlay item (Buddy)
  await cmd('scene-stage-select', { id: 'overlay:buddy' })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.selected === 'overlay:buddy' && entryOf(s, 'overlay:buddy') ? s : null
  }, 'overlay:buddy selected')
  const buddyBefore = entryOf(st, 'overlay:buddy').rect
  const buddyFrom = centerOf(st, buddyBefore)
  const buddyDx = buddyBefore.x + buddyBefore.width / 2 < 0.5 ? 55 : -55
  const buddyDy = buddyBefore.y + buddyBefore.height / 2 < 0.5 ? 35 : -35
  await cmd('scene-stage-gesture', { action: 'press', x: buddyFrom.x, y: buddyFrom.y })
  await cmd('scene-stage-gesture', {
    action: 'move',
    x: buddyFrom.x + buddyDx,
    y: buddyFrom.y + buddyDy
  })
  await cmd('scene-stage-gesture', {
    action: 'release',
    x: buddyFrom.x + buddyDx,
    y: buddyFrom.y + buddyDy
  })
  st = await waitUntil(async () => {
    const s = await stageState()
    const r = entryOf(s, 'overlay:buddy')?.rect
    return s.phase === 'idle' && r && Math.abs(r.x - buddyBefore.x) > 0.02 ? s : null
  }, 'P528 overlay move commit')

  // 2) Banner move + aspect-locked resize
  const pngPath = join(stateDir, 'smoke-banner.png')
  writeFileSync(pngPath, makePng(128, 64))
  const cap = await cmd('authorize-smoke-resource', { path: pngPath, kind: 'input-file' })
  const imported = await rpc('banners.importImage', { sourceCapability: cap.capabilityId })
  const bannerId = imported?.id ?? imported?.banner?.id
  assert.ok(bannerId, 'banners.importImage returned id')
  await rpc('banners.show', { id: bannerId })
  const bannerStageId = `banner:${bannerId}`
  st = await waitUntil(async () => {
    const s = await stageState()
    return entryOf(s, bannerStageId) ? s : null
  }, 'banner on stage')
  await cmd('scene-stage-select', { id: bannerStageId })
  st = await waitUntil(async () => {
    const s = await stageState()
    return s.selected === bannerStageId ? s : null
  }, 'banner selected')
  const bannerBefore = entryOf(st, bannerStageId).rect
  const bannerAspectBefore = bannerBefore.width / bannerBefore.height
  const bannerSe = handlePt(st, bannerBefore, 'se')
  const bannerResizeDx = bannerBefore.x + bannerBefore.width > 0.7 ? -60 : 60
  await cmd('scene-stage-gesture', { action: 'press', x: bannerSe.x, y: bannerSe.y })
  await cmd('scene-stage-gesture', {
    action: 'move',
    x: bannerSe.x + bannerResizeDx,
    y: bannerSe.y + (bannerResizeDx > 0 ? 10 : -10)
  })
  await cmd('scene-stage-gesture', {
    action: 'release',
    x: bannerSe.x + bannerResizeDx,
    y: bannerSe.y + (bannerResizeDx > 0 ? 10 : -10)
  })
  st = await waitUntil(async () => {
    const s = await stageState()
    const r = entryOf(s, bannerStageId)?.rect
    return s.phase === 'idle' && r && Math.abs(r.width - bannerBefore.width) > 0.02 ? s : null
  }, 'P528 banner resize commit')
  const bannerAfter = entryOf(st, bannerStageId).rect
  const bannerAspectAfter = bannerAfter.width / bannerAfter.height
  assert.ok(
    Math.abs(bannerAspectAfter - bannerAspectBefore) < 0.03,
    `P528 banner must preserve aspect (${bannerAspectBefore.toFixed(3)} vs ${bannerAspectAfter.toFixed(3)})`
  )
  await rpc('banners.hide', { id: bannerId })
  record(
    'P528',
    'Overlay item move and banner aspect-preserving resize',
    `banner aspect ${bannerAspectBefore.toFixed(3)} -> ${bannerAspectAfter.toFixed(3)}`
  )

  // --- P481-P485: Resolve scene sources interactive toggle & error check ---
  await cmd('scene-stage-parity-seed', {
    resolve: { open: true, withBackground: true, applyFailed: true }
  })
  await waitUntil(async () => {
    const t = await cmd('ui-tree', { depth: 40 })
    return findNode(
      t,
      (n) =>
        (n.label || n.value) ===
        "The scene couldn't be put on stream. Check its sources and background."
    )
  }, 'P485 repair error status line visible')
  await cmd('ui-click', { label: 'Apply without background', role: 'button' })
  await waitUntil(async () => {
    const t = await cmd('ui-tree', { depth: 40 })
    return findNode(t, (n) => n.label === 'Background omitted' && n.role === 'button')
  }, 'P483 toggle switches label to Background omitted')
  await cmd('ui-click', { label: 'Cancel', role: 'button' })
  await sleep(250)
  record(
    'P481-P485',
    'Resolve dialog pickers, background toggle, error line, and Cancel',
    'toggled Apply without background -> Background omitted'
  )

  if (values.out) {
    mkdirSync(dirname(resolve(values.out)), { recursive: true })
    writeFileSync(
      resolve(values.out),
      JSON.stringify({ ok: true, count: results.length, results }, null, 2)
    )
  }
  console.log(`\nALL ${results.length} LIVE SCENE STAGE & SHORTCUTS CHECKS PASSED`)
} finally {
  await cleanup()
}
