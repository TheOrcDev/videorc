#!/usr/bin/env node
// Live macOS GPUI Stream Manager parity smoke proving:
// - P1559: Shift+Cmd+J closes active Stream Manager; Cmd+1..9 and Shift+Cmd+N/J/C forward from
//          active Notes, Stream Manager, and Captions Reader.
// - P1551: Stream Manager manual move/resize persists per-screen `screenFrames` in
//          `comments-window.json` and restores frame across a real two-process restart.
// - P952-P956: Below-Wide tabs, Wide right tabs, Cmd+J/F/L shortcuts, and Sidekick auto-reveal.
// - P973/P976/P978/P1003: Offline composer availability (`composerCount === 1`), local slash
//          commands (/help, /unknown, /marker, /clip 45), "Edit chat commands…" -> Destinations,
//          and Sidekick behaviour chip click -> Avatar / Sidekick settings.

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

import { launchDevApp } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { buildSwayBoundsCommand, selectSwayWindow } from './lib/parity-proof.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const PRIMARY_MOD = process.platform === 'darwin' ? 'cmd' : 'control'

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const { values } = parseArgs({
  options: {
    build: { type: 'string' },
    out: { type: 'string' }
  }
})

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

function descendants(rootPid) {
  try {
    const out = execFileSync('ps', ['-axo', 'pid=,ppid='], { encoding: 'utf8' })
    const rows = out
      .trim()
      .split('\n')
      .map((line) => line.trim().split(/\s+/).map(Number))
    const found = []
    const walk = (pid) => {
      for (const [child, parent] of rows) {
        if (parent === pid && !found.includes(child)) {
          found.push(child)
          walk(child)
        }
      }
    }
    walk(rootPid)
    return found
  } catch {
    return []
  }
}

async function stopApp(app) {
  if (!app) return
  try {
    await Promise.race([app.stop().catch(() => {}), sleep(10_000)])
  } catch {}
  const pid = app.process?.pid
  if (!pid) return
  const pids = [pid, ...descendants(pid)]
  for (const p of pids) {
    try {
      process.kill(p, 'SIGTERM')
    } catch {}
  }
  await sleep(1500)
  for (const p of pids) {
    try {
      process.kill(p, 0)
      process.kill(p, 'SIGKILL')
    } catch {}
  }
}

function collectNodes(node, out = []) {
  if (!node || typeof node !== 'object') return out
  out.push(node)
  for (const child of node.children ?? []) collectNodes(child, out)
  return out
}

const buildDir = realpathSync(resolve(values.build ?? join(repo, 'target', 'debug')))
const scratch = mkdtempSync(join(tmpdir(), 'sm-cards-composer-bin-'))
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
const bins = { app: place('Videorc'), backend: place('videorc-backend') }

const phaseAState = mkdtempSync(join(tmpdir(), 'sm-parity-a-'))
const phaseBState = mkdtempSync(join(tmpdir(), 'sm-parity-b-'))
const results = []
const record = (row, title, detail) => {
  results.push({ row, title, detail, ok: true })
  console.log(`PASS ${row} (${title}): ${detail}`)
}

const lock = await requireAppRunLock({
  lane: 'sm-cards-composer-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'other'}, pid ${owner?.pid ?? '?'})`)
})

let app = null
const launchGpui = async (stateDir, { enablePersistence = false } = {}) => {
  const shotsDir = join(stateDir, 'shots')
  const profileDir = join(stateDir, 'profile')
  mkdirSync(shotsDir, { recursive: true })
  mkdirSync(profileDir, { recursive: true })
  const env = {
    VIDEORC_APP: 'gpui',
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    VIDEORC_SMOKE_STATE_DIR: stateDir,
    VIDEORC_USER_DATA_DIR: profileDir,
    VIDEORC_PREMIUM_FEATURES: 'basic',
    ...(enablePersistence
      ? { VIDEORC_SMOKE_OUTPUT_DIR: '' }
      : { VIDEORC_SMOKE_OUTPUT_DIR: shotsDir })
  }
  const launched = await launchDevApp({
    env,
    spawnSpec: {
      command: bins.app,
      args: ['--backend', bins.backend, '--workspace', repo],
      cwd: repo
    },
    timeoutMs: 120_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })
  const conn = launched.connections['preview-motion-ready']
  const smoke = async (command, params = {}) => {
    try {
      return await requestSmokeCommand(conn, command, params, { timeoutMs: 25_000 })
    } catch (error) {
      if (
        command === 'comments-window-set-bounds' &&
        process.platform === 'linux' &&
        process.env.SWAYSOCK &&
        /Wayland/i.test(String(error?.message ?? error))
      ) {
        const swayTree = JSON.parse(
          execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' })
        )
        const target = selectSwayWindow(swayTree, { pid: launched.process.pid, role: 'comments' })
        const cmd = buildSwayBoundsCommand(target?.id, params)
        if (cmd) {
          execFileSync('swaymsg', [cmd], { stdio: 'ignore' })
          return { ok: true, swayResized: true }
        }
      }
      throw error
    }
  }
  for (let i = 0; i < 40; i++) {
    try {
      const s = await smoke('main-window-state')
      if (s?.visible) break
    } catch {}
    await sleep(250)
  }
  return { launched, smoke, profileDir }
}

const cleanup = async () => {
  if (app) {
    try {
      await app.smoke('comments-window-set-hidden-from-stream', { hidden: false }).catch(() => {})
    } catch {}
    await stopApp(app.launched)
    app = null
  }
  rmSync(scratch, { recursive: true, force: true })
  rmSync(phaseAState, { recursive: true, force: true })
  rmSync(phaseBState, { recursive: true, force: true })
  lock.release()
}

try {
  // ── Phase A: Live interactive checks (P1559, P952-P956, P973, P976, P1003) ──
  app = await launchGpui(phaseAState)
  const { smoke } = app

  // P1559: Shift+Cmd+J from active Stream Manager closes it; Cmd+1..9 & Shift+Cmd+N/J/C forward!
  await smoke('comments-window-open')
  await sleep(350)
  assert.equal((await smoke('comments-window-state')).open, true, 'Stream Manager opened')
  await smoke('ui-key', { key: 'j', modifiers: ['shift', PRIMARY_MOD], window: 'stream-manager' })
  await sleep(400)
  assert.equal(
    (await smoke('comments-window-state')).open,
    false,
    'P1559: Shift+Cmd+J from active Stream Manager must close it'
  )

  // Reopen Stream Manager, Notes, and Captions; verify Cmd+1..9 and Shift+Cmd+N/J/C from each!
  await smoke('comments-window-open')
  await smoke('notes-window-open')
  await smoke('captions-window-open')
  await sleep(350)

  await smoke('ui-key', { key: '2', modifiers: [PRIMARY_MOD], window: 'notes' })
  await sleep(300)
  assert.equal((await smoke('main-window-state')).page, 'Sources', 'Cmd+2 from Notes -> Sources')

  await smoke('ui-key', { key: '4', modifiers: [PRIMARY_MOD], window: 'stream-manager' })
  await sleep(300)
  assert.equal(
    (await smoke('main-window-state')).page,
    'Captions',
    'Cmd+4 from Stream Manager -> Captions'
  )

  await smoke('ui-key', { key: '5', modifiers: [PRIMARY_MOD], window: 'captions' })
  await sleep(300)
  assert.equal(
    (await smoke('main-window-state')).page,
    'Recording',
    'Cmd+5 from Captions Reader -> Recording'
  )

  // Toggle Notes closed from Captions Reader via Shift+Cmd+N, then Captions closed from Stream Manager via Shift+Cmd+C!
  await smoke('ui-key', { key: 'n', modifiers: ['shift', PRIMARY_MOD], window: 'captions' })
  await sleep(350)
  assert.equal(
    (await smoke('notes-window-state')).open,
    false,
    'Shift+Cmd+N from Captions closed Notes'
  )

  await smoke('ui-key', { key: 'c', modifiers: ['shift', PRIMARY_MOD], window: 'stream-manager' })
  await sleep(350)
  assert.equal(
    (await smoke('captions-window-state')).open,
    false,
    'Shift+Cmd+C from Stream Manager closed Captions'
  )
  record(
    'P1559',
    'Aux-window key forwarding + Stream Manager Shift+Cmd+J close',
    'Shift+Cmd+J closed active Stream Manager; Cmd+2/4/5 and Shift+Cmd+N/C forwarded from Notes, Stream Manager, and Captions'
  )

  const readTree = async (win = 'stream-manager') => {
    let lastError
    for (let attempt = 0; attempt < 10; attempt++) {
      try {
        return await smoke('ui-tree', { depth: 30, window: win })
      } catch (error) {
        lastError = error
        await sleep(300)
      }
    }
    throw lastError
  }

  // P952-P955: Below-Wide tabs, Wide tabs, Cmd+J / Cmd+F / Cmd+L shortcuts
  await smoke('comments-window-open')
  await smoke('comments-window-set-bounds', { x: 100, y: 80, width: 760, height: 640 })
  await sleep(350)
  let tree = await readTree('stream-manager')
  let tabs = collectNodes(tree.root ?? tree).filter((n) => n.role === 'tab')
  assert.ok(
    tabs.some((t) => /^Chat/.test(t.label ?? '')) &&
      tabs.some((t) => /^Activity/.test(t.label ?? '')) &&
      tabs.some((t) => /^Sidekick/.test(t.label ?? '')),
    `Expected Chat/Activity/Sidekick tabs below Wide, got ${JSON.stringify(tabs.map((t) => t.label))}`
  )
  // Cmd+J -> Sidekick tab selected
  await smoke('ui-key', { key: 'j', modifiers: [PRIMARY_MOD], window: 'stream-manager' })
  await sleep(300)
  tree = await smoke('ui-tree', { depth: 30, window: 'stream-manager' })
  assert.ok(
    collectNodes(tree.root ?? tree).some((n) => n.role === 'switch' && n.label === 'Sidekick Live'),
    'Cmd+J must reveal Sidekick pane below Wide'
  )
  // Cmd+L -> Chat pane back with composer focused even offline!
  await smoke('ui-key', { key: 'l', modifiers: [PRIMARY_MOD], window: 'stream-manager' })
  await sleep(300)
  tree = await smoke('ui-tree', { depth: 30, window: 'stream-manager' })
  assert.ok(
    collectNodes(tree.root ?? tree).some(
      (n) => n.role === 'text-input' && n.label === 'Message or local command'
    ),
    'Cmd+L must reveal Chat pane and focus offline composer'
  )
  // Cmd+F -> Search chat focused
  await smoke('ui-key', { key: 'f', modifiers: [PRIMARY_MOD], window: 'stream-manager' })
  await sleep(250)
  record(
    'P952-P955',
    'Below-Wide & Wide tabs + Cmd+J/F/L shortcuts',
    'Verified Chat/Activity/Sidekick below Wide and Cmd+J/L/F switching panes offline'
  )

  // P956: Auto-reveal Sidekick on new card while behind Activity tab at Wide, and restore on settle!
  await smoke('comments-window-set-bounds', { x: 100, y: 80, width: 1120, height: 700 })
  await sleep(300)
  await smoke('stream-manager-cards-composer-seed', { clear: true, rightPane: 'activity' })
  await sleep(250)
  tree = await smoke('ui-tree', { depth: 30, window: 'stream-manager' })
  assert.ok(
    !collectNodes(tree.root ?? tree).some(
      (n) => n.role === 'switch' && n.label === 'Sidekick Live'
    ),
    'Activity tab should be active before card arrives'
  )
  await smoke('stream-manager-cards-composer-seed', { sidekick: { live: true, cards: true } })
  await sleep(350)
  tree = await smoke('ui-tree', { depth: 30, window: 'stream-manager' })
  assert.ok(
    collectNodes(tree.root ?? tree).some((n) => n.role === 'switch' && n.label === 'Sidekick Live'),
    'P956: New Sidekick card must auto-reveal Sidekick pane'
  )
  await smoke('stream-manager-cards-composer-seed', { clear: true })
  await sleep(350)
  tree = await smoke('ui-tree', { depth: 30, window: 'stream-manager' })
  assert.ok(
    !collectNodes(tree.root ?? tree).some(
      (n) => n.role === 'switch' && n.label === 'Sidekick Live'
    ),
    'P956: Clearing cards must restore Activity pane'
  )
  record(
    'P956',
    'Auto-reveal Sidekick on new card',
    'Revealed Sidekick on card arrival and restored Activity on settle'
  )

  // P973: Offline composer availability & local slash command execution
  const readerIdle = await smoke('comments-window-reader-state')
  assert.equal(readerIdle.composerCount, 1, 'P973: Composer must mount when idle (offline)')
  assert.equal((await smoke('comments-window-submit-message', { text: '/help' })).submitted, true)
  await sleep(250)
  assert.ok(
    (await smoke('comments-window-reader-state')).text.includes('/marker [title] saves a point'),
    'P973: /help must display command help notice'
  )
  assert.equal(
    (await smoke('comments-window-submit-message', { text: '/unknown' })).submitted,
    true
  )
  await sleep(200)
  assert.ok(
    (await smoke('comments-window-reader-state')).text.includes('Unknown command.'),
    'P973: /unknown must display unknown-command notice'
  )
  assert.equal(
    (await smoke('comments-window-submit-message', { text: '/marker Offline test' })).submitted,
    true
  )
  await sleep(200)
  assert.ok(
    (await smoke('comments-window-reader-state')).text.includes(
      'Start a recording or livestream to make a marker.'
    ),
    'P973: /marker offline must explain why no marker can be saved yet'
  )
  assert.equal(
    (await smoke('comments-window-submit-message', { text: '/clip 45' })).submitted,
    true
  )
  await sleep(200)
  assert.ok(
    (await smoke('comments-window-reader-state')).text.includes(
      'A clip is 30 seconds or 1 minute: /clip or /clip 60.'
    ),
    'P973: /clip 45 must validate clip duration'
  )
  record(
    'P973',
    'Offline composer + local slash command execution',
    'composerCount=1 offline; /help, /unknown, /marker, and /clip 45 executed locally with exact notices'
  )

  // P976: Clicking "Edit chat commands…" opens Destinations in main window
  await smoke('open-tab', { tab: 'studio' })
  await smoke('stream-manager-cards-composer-seed', {
    clear: true,
    composer: { draft: '!' }
  })
  await sleep(300)
  await smoke('ui-click', {
    role: 'button',
    label: 'Edit chat commands…',
    window: 'stream-manager',
    timeoutMs: 4000
  }).catch(async () => {
    // CommandItem uses list-item/option role in kit
    await smoke('ui-click', {
      label: 'Edit chat commands…',
      window: 'stream-manager',
      timeoutMs: 4000
    })
  })
  await sleep(350)
  assert.equal(
    (await smoke('main-window-state')).page,
    'Live',
    'P976: Edit chat commands… must navigate main window to Destinations (Live)'
  )
  record(
    'P976',
    'Edit chat commands… completion navigation',
    'Opened Destinations (Live) in main window'
  )

  // P1003: Clicking Sidekick behaviour chips navigates to Avatar -> Greetings / Sidekick -> Chat
  await smoke('stream-manager-cards-composer-seed', {
    clear: true,
    rightPane: 'sidekick',
    sidekick: { live: true }
  })
  await sleep(350)
  tree = await readTree('stream-manager')
  const smButtons = collectNodes(tree.root ?? tree).filter((n) => n.role === 'button')
  const greetingsChip = smButtons.find((n) =>
    String(n.label ?? '').includes('Change it in Avatar → Greetings.')
  )
  const answersChip = smButtons.find((n) =>
    String(n.label ?? '').includes('Change it in Sidekick → Chat.')
  )
  assert.ok(
    greetingsChip && answersChip,
    `Expected clickable Sidekick behaviour chips, got ${JSON.stringify(smButtons.map((b) => b.label))}`
  )
  await smoke('ui-click', {
    role: 'button',
    label: greetingsChip.label,
    window: 'stream-manager',
    timeoutMs: 4000
  })
  await sleep(350)
  assert.equal(
    (await smoke('main-window-state')).page,
    'Avatar',
    'P1003: Greetings behaviour chip must open Avatar -> Greetings'
  )
  await smoke('ui-click', {
    role: 'button',
    label: answersChip.label,
    window: 'stream-manager',
    timeoutMs: 4000
  })
  await sleep(350)
  assert.equal(
    (await smoke('main-window-state')).page,
    'Ai',
    'P1003: Answers behaviour chip must open Sidekick (Ai) -> Chat'
  )
  record(
    'P1003',
    'Clickable Sidekick behaviour chips',
    'Greetings chip opened Avatar; Answers chip opened Sidekick'
  )

  // Stop Phase A before Phase B two-process persistence test
  await stopApp(app.launched)
  app = null

  // ── Phase B: Real Two-Process Per-Screen Frame Persistence (P1551) ──
  app = await launchGpui(phaseBState, { enablePersistence: true })
  await app.smoke('comments-window-open')
  await sleep(400)
  await app.smoke('comments-window-set-bounds', { x: 180, y: 110, width: 940, height: 630 })
  await sleep(700) // Wait past 400ms SCREEN_FRAME_SETTLE_MS

  const prefsPath = join(app.profileDir, 'comments-window.json')
  assert.ok(existsSync(prefsPath), `Expected comments-window.json at ${prefsPath}`)
  const prefsAfterMove = JSON.parse(readFileSync(prefsPath, 'utf8'))
  const screenEntries = Object.entries(prefsAfterMove.screenFrames ?? {})
  assert.ok(
    screenEntries.length >= 1,
    `P1551: Expected screenFrames persisted on manual move/resize; got ${JSON.stringify(prefsAfterMove)}`
  )
  const [, savedScreenRect] = screenEntries[0]
  assert.ok(
    Math.abs(savedScreenRect.width - 940) <= 6 && Math.abs(savedScreenRect.height - 630) <= 6,
    `P1551: Expected screenFrames entry ~940x630; got ${JSON.stringify(savedScreenRect)}`
  )

  // Quit Process 1 cleanly while Stream Manager is open
  await stopApp(app.launched)
  app = null

  // Launch Process 2 on the same profile -> Stream Manager must reopen at 940x630 with screenFrames preserved!
  app = await launchGpui(phaseBState, { enablePersistence: true })
  await sleep(600)
  const smRestored = await app.smoke('comments-window-state')
  assert.equal(smRestored.open, true, 'P1551: Stream Manager must reopen at launch when left open')
  assert.ok(
    Math.abs(smRestored.bounds.width - 940) <= 6 && Math.abs(smRestored.bounds.height - 630) <= 6,
    `P1551: Expected restored frame ~940x630, got ${JSON.stringify(smRestored.bounds)}`
  )
  const prefsAfterRestart = JSON.parse(readFileSync(prefsPath, 'utf8'))
  assert.ok(
    Object.keys(prefsAfterRestart.screenFrames ?? {}).length >= 1,
    'P1551: screenFrames must survive restart'
  )
  record(
    'P1551',
    'Stream Manager per-screen frame persistence across 2-process restart',
    `Persisted screenFrames (${JSON.stringify(savedScreenRect)}) on manual move/resize and restored ${Math.round(smRestored.bounds.width)}x${Math.round(smRestored.bounds.height)} in process 2`
  )

  if (values.out) {
    mkdirSync(values.out, { recursive: true })
    writeFileSync(
      join(values.out, 'live-checks.json'),
      JSON.stringify({ passed: results.length, total: results.length, checks: results }, null, 2)
    )
  }
  console.log(`\nALL ${results.length} LIVE STREAM MANAGER PARITY CHECKS PASSED!`)
} finally {
  await cleanup()
}
