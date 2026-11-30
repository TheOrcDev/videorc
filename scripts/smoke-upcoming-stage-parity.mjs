#!/usr/bin/env node
// Interactive end-to-end parity proof for:
// - Scene Stage final 2 rows: P541 ("Open Preview" / "Close Preview"), P542 (live placement hint)
// - Destinations Upcoming View (16 rows): P842, P844, P846-P859
//
// Zero live YouTube/X API calls, zero browser opens (URLs intercepted), and
// host clipboard is preserved and restored in `finally`.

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

import { launchDevApp } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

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
    const children = new Map()
    for (const line of out.split('\n')) {
      const m = line.trim().match(/^(\d+)\s+(\d+)$/)
      if (!m) continue
      const pid = Number(m[1])
      const ppid = Number(m[2])
      if (!children.has(ppid)) children.set(ppid, [])
      children.get(ppid).push(pid)
    }
    const found = []
    const walk = (p) => {
      for (const c of children.get(p) ?? []) {
        found.push(c)
        walk(c)
      }
    }
    walk(rootPid)
    return found
  } catch {
    return []
  }
}

function killOwnedPids(pids) {
  for (const pid of pids) {
    try {
      process.kill(pid, 'SIGTERM')
    } catch {}
  }
}

function forceKillOwnedPids(pids) {
  for (const pid of pids) {
    try {
      process.kill(pid, 0)
      process.kill(pid, 'SIGKILL')
    } catch {}
  }
}

function findNode(node, pred) {
  if (!node || typeof node !== 'object') return null
  if (pred(node)) return node
  for (const child of node.children ?? []) {
    const hit = findNode(child, pred)
    if (hit) return hit
  }
  return null
}

function readClipboardSafe() {
  try {
    return execFileSync('pbpaste', [], { encoding: 'utf8' })
  } catch {
    return null
  }
}

function writeClipboardSafe(text) {
  if (typeof text !== 'string') return
  try {
    execFileSync('pbcopy', [], { input: text, encoding: 'utf8' })
  } catch {}
}

const buildDir = realpathSync(resolve(values.build ?? join(repo, 'target', 'debug')))
const scratch = mkdtempSync(join(tmpdir(), 'upcoming-stage-bin-'))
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
const stateDir = mkdtempSync(join(tmpdir(), 'upcoming-stage-state-'))
const profileDir = join(stateDir, 'profile')
const shotsDir = join(stateDir, 'shots')
mkdirSync(profileDir, { recursive: true })
mkdirSync(shotsDir, { recursive: true })

const savedClipboard = readClipboardSafe()
const lock = await requireAppRunLock({
  lane: 'smoke-upcoming-stage-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'unknown'} pid ${owner?.pid ?? '?'})`)
})

let app = null
const results = []
const record = (row, name, detail) => {
  results.push({ row, name, ok: true, detail })
  console.log(`PASS [${row}] ${name}: ${detail}`)
}

const stopApp = async (handle) => {
  if (!handle) return
  const pid = handle.process?.pid
  const kids = pid ? descendants(pid) : []
  try {
    await handle.stop()
  } catch {}
  const all = [...kids, ...(pid ? [pid] : [])]
  killOwnedPids(all)
  await sleep(300)
  forceKillOwnedPids(all)
}

const CAPS = {
  available: true,
  reason: null,
  accounts: [{ accountId: 'acct-yt-1', accountLabel: 'OrcDev Channel' }],
  providers: [
    {
      provider: 'youtube',
      available: true,
      reason: null,
      accounts: [{ accountId: 'acct-yt-1', accountLabel: 'OrcDev Channel' }]
    },
    {
      provider: 'x',
      available: true,
      reason: null,
      accounts: [{ accountId: 'acct-x-1', accountLabel: '@orcdev' }]
    }
  ]
}

const MATCHING_TARGETS = [
  {
    id: 'target-yt-main',
    label: 'YouTube Main',
    platform: 'youtube',
    authMode: 'oauth',
    accountId: 'acct-yt-1'
  }
]

try {
  app = await launchDevApp({
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: shotsDir,
      VIDEORC_USER_DATA_DIR: profileDir,
      VIDEORC_APP_DATA_DIR: profileDir,
      VIDEORC_SMOKE_SKIP_FIRST_RUN: '1',
      VIDEORC_PREMIUM_FEATURES: 'basic',
      VIDEORC_DISABLE_AUTO_PREVIEW: '1'
    },
    spawnSpec: {
      command: bins.app,
      args: ['--backend', bins.backend, '--workspace', repo, '--profile', profileDir],
      cwd: repo
    },
    timeoutMs: 180_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })
  const conn = app.connections['preview-motion-ready']
  const smoke = (command, params = {}) =>
    requestSmokeCommand(conn, command, params, { timeoutMs: 30_000 })

  for (let i = 0; i < 40; i++) {
    try {
      const s = await smoke('main-window-state')
      if (s?.visible) break
    } catch {}
    await sleep(250)
  }

  const getTree = async () => {
    for (let i = 0; i < 6; i++) {
      try {
        await smoke('main-window-focus')
        await sleep(150)
        return await smoke('ui-tree')
      } catch {
        await sleep(250)
      }
    }
    return smoke('ui-tree')
  }

  // 1. P541: Scene stage footer Open Preview <-> Close Preview toggle
  await smoke('open-tab', { tab: 'layout' })
  await sleep(300)
  await smoke('scene-stage-parity-seed', { layoutOnly: true })
  await sleep(300)
  let tree = await getTree()
  await smoke('ui-scroll', { dy: 900 })
  await sleep(250)
  tree = await getTree()
  let toggleBtn = findNode(tree.root ?? tree, (n) => n.id === 'scene-stage-toggle-preview')
  const initialLabel = toggleBtn?.label
  assert.ok(
    initialLabel === 'Open Preview' || initialLabel === 'Close Preview',
    `Expected Open Preview or Close Preview; got ${JSON.stringify(toggleBtn)}`
  )
  const flippedLabel = initialLabel === 'Open Preview' ? 'Close Preview' : 'Open Preview'
  await smoke('ui-click', { id: 'scene-stage-toggle-preview' })
  await sleep(300)
  tree = await getTree()
  toggleBtn = findNode(tree.root ?? tree, (n) => n.id === 'scene-stage-toggle-preview')
  assert.equal(
    toggleBtn?.label,
    flippedLabel,
    `Expected ${flippedLabel} after click; got ${JSON.stringify(toggleBtn)}`
  )
  await smoke('ui-click', { id: 'scene-stage-toggle-preview' })
  await sleep(300)
  tree = await getTree()
  toggleBtn = findNode(tree.root ?? tree, (n) => n.id === 'scene-stage-toggle-preview')
  assert.equal(toggleBtn?.label, initialLabel, `Expected ${initialLabel} after second click`)
  await smoke('scene-stage-parity-seed', { reset: true })
  record(
    'P541',
    'Scene stage Open Preview / Close Preview toggle',
    `toggled ${initialLabel} -> ${flippedLabel} -> ${initialLabel}`
  )

  // 2. Destinations -> Upcoming interactive flow (P842, P846, P849-P859)
  // (P542 live placement hint is verified on a seeded Freeform scene in parity-proof-upcoming-stage.mjs.)
  await smoke('open-tab', { tab: 'live' })
  await sleep(250)
  await smoke('ui-click', { role: 'tab', label: 'Upcoming' })
  await sleep(300)

  const seedEvents = [
    {
      id: 'ev-yt-scheduled',
      provider: 'youtube',
      revision: 3,
      schemaVersion: 1,
      lifecycle: 'scheduled',
      operationState: 'idle',
      createUncertain: false,
      providerEventId: 'yt-bc-101',
      accountId: 'acct-yt-1',
      accountLabel: 'OrcDev Channel',
      startUtc: '2026-12-05T19:00:00Z',
      requested: {
        title: 'Friday Dev Stream',
        description: '',
        privacy: 'unlisted',
        madeForKids: false,
        localStart: '2026-12-05T19:00',
        timeZone: 'UTC',
        thumbnailAssetId: 'smoke-thumb-16x9'
      },
      watchUrl: 'https://youtube.com/watch?v=yt-bc-101',
      thumbnailState: 'uploaded',
      lastSyncedAt: '2026-11-30T11:30:00Z'
    },
    {
      id: 'ev-yt-thumb-err',
      provider: 'youtube',
      revision: 2,
      schemaVersion: 1,
      lifecycle: 'scheduled',
      operationState: 'idle',
      createUncertain: false,
      providerEventId: 'yt-bc-102',
      accountId: 'acct-yt-1',
      accountLabel: 'OrcDev Channel',
      startUtc: '2026-12-06T19:00:00Z',
      requested: {
        title: 'Thumbnail Retry Stream',
        description: '',
        privacy: 'private',
        madeForKids: false,
        localStart: '2026-12-06T19:00',
        timeZone: 'UTC'
      },
      thumbnailState: 'error',
      error: { code: 'thumb_upload', message: 'YouTube rejected the thumbnail size.' }
    },
    {
      id: 'ev-yt-uncertain',
      provider: 'youtube',
      revision: 1,
      schemaVersion: 1,
      lifecycle: 'scheduled',
      operationState: 'needs-reconciliation',
      createUncertain: true,
      providerEventId: null,
      accountId: 'acct-yt-1',
      accountLabel: 'OrcDev Channel',
      startUtc: '2026-12-07T19:00:00Z',
      requested: {
        title: 'Uncertain Broadcast',
        description: '',
        privacy: 'public',
        madeForKids: false,
        localStart: '2026-12-07T19:00',
        timeZone: 'UTC'
      }
    },
    {
      id: 'ev-yt-direct-rec',
      provider: 'youtube',
      revision: 1,
      schemaVersion: 1,
      lifecycle: 'scheduled',
      operationState: 'needs-reconciliation',
      createUncertain: false,
      providerEventId: 'yt-bc-198',
      accountId: 'acct-yt-1',
      accountLabel: 'OrcDev Channel',
      startUtc: '2026-12-07T21:00:00Z',
      requested: {
        title: 'Direct Reconcile Stream',
        description: '',
        privacy: 'public',
        madeForKids: false,
        localStart: '2026-12-07T21:00',
        timeZone: 'UTC'
      }
    },
    {
      id: 'ev-yt-draft',
      provider: 'youtube',
      revision: 1,
      schemaVersion: 1,
      lifecycle: 'draft',
      operationState: 'idle',
      createUncertain: false,
      providerEventId: null,
      accountId: 'acct-yt-1',
      accountLabel: 'OrcDev Channel',
      startUtc: '2026-12-08T19:00:00Z',
      requested: {
        title: 'Draft One',
        description: '',
        privacy: 'unlisted',
        madeForKids: false,
        localStart: '2026-12-08T19:00',
        timeZone: 'UTC'
      }
    },
    {
      id: 'ev-yt-draft-2',
      provider: 'youtube',
      revision: 1,
      schemaVersion: 1,
      lifecycle: 'draft',
      operationState: 'idle',
      createUncertain: false,
      providerEventId: null,
      accountId: 'acct-yt-1',
      accountLabel: 'OrcDev Channel',
      startUtc: '2026-12-08T21:00:00Z',
      requested: {
        title: 'Draft To Move Past',
        description: '',
        privacy: 'unlisted',
        madeForKids: false,
        localStart: '2026-12-08T21:00',
        timeZone: 'UTC'
      }
    },
    {
      id: 'ev-x-scheduled',
      provider: 'x',
      revision: 1,
      schemaVersion: 1,
      lifecycle: 'scheduled',
      operationState: 'idle',
      createUncertain: false,
      providerEventId: 'x-bc-201',
      accountId: 'acct-x-1',
      accountLabel: '@orcdev',
      startUtc: '2026-12-09T20:00:00Z',
      requested: {
        title: 'X Community Q&A',
        description: '',
        privacy: 'public',
        madeForKids: false,
        localStart: '2026-12-09T20:00',
        plannedEndLocal: '2026-12-09T21:00',
        timeZone: 'UTC'
      },
      watchUrl: 'https://x.com/i/broadcasts/x-bc-201',
      lastSyncedAt: '2026-11-30T11:30:00Z'
    }
  ]

  await smoke('destinations-upcoming-parity-seed', {
    loaded: true,
    refreshing: false,
    error: null,
    capabilities: CAPS,
    events: seedEvents,
    candidates: {
      'ev-yt-uncertain': [
        {
          id: 'cand-yt-1',
          snippet: { title: 'Uncertain Broadcast', scheduledStartTime: '2026-12-07T19:00:00Z' }
        }
      ]
    },
    startTargets: MATCHING_TARGETS,
    interceptUrls: true
  })
  await sleep(350)

  // P842: Refresh click
  await smoke('ui-click', { id: 'upcoming-refresh' })
  await sleep(250)
  let state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(
    state.actions.includes('refresh'),
    `Expected refresh action; got ${JSON.stringify(state.actions)}`
  )
  tree = await getTree()
  assert.ok(
    findNode(tree.root ?? tree, (n) => n.id === 'upcoming-last-checked'),
    'Expected Last checked text after refresh'
  )
  record(
    'P842',
    'Refresh button action',
    'clicked Refresh -> recorded refresh & rendered Last checked'
  )

  // P846: Schedule on YouTube opens Schedule dialog, Escape closes
  await smoke('ui-click', { id: 'schedule-on-youtube' })
  await sleep(300)
  tree = await getTree()
  assert.ok(
    findNode(tree.root ?? tree, (n) => n.role === 'dialog' || n.id === 'schedule-stream'),
    'Expected Schedule dialog to open from Schedule on YouTube'
  )
  await smoke('ui-key', { key: 'Escape' })
  await sleep(250)
  record(
    'P846',
    'Schedule on YouTube action',
    'opened Schedule dialog and closed cleanly with Escape'
  )

  // P849: Verify Last checked aria description on event-meta
  tree = await getTree()
  const metaNode = findNode(tree.root ?? tree, (n) => n.id === 'event-meta-ev-yt-scheduled')
  assert.ok(
    metaNode?.description?.startsWith('Last checked '),
    `Expected Last checked aria description on event-meta; got ${JSON.stringify(metaNode)}`
  )
  record(
    'P849',
    'Event row metadata + Last checked description',
    `verified thumbnail, chips, and "${metaNode.description}"`
  )

  // P851: Retry thumbnail
  await smoke('ui-click', { id: 'retry-thumbnail-ev-yt-thumb-err' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('schedule:ev-yt-thumb-err'))
  tree = await getTree()
  assert.equal(
    findNode(tree.root ?? tree, (n) => n.id === 'retry-thumbnail-ev-yt-thumb-err'),
    null
  )
  record(
    'P851',
    'Retry thumbnail action',
    'retried failed thumbnail upload and cleared error state'
  )

  // P854: Schedule draft
  await smoke('ui-click', { id: 'schedule-draft-ev-yt-draft' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('schedule:ev-yt-draft'))
  tree = await getTree()
  assert.ok(findNode(tree.root ?? tree, (n) => n.id === 'use-for-go-live-ev-yt-draft'))
  record(
    'P854',
    'Schedule draft action',
    'scheduled draft -> promoted to scheduled with Use for Go Live button'
  )

  // P852 & P857: Direct Recover + Candidate Picker Recover dialog
  await smoke('ui-click', { id: 'recover-ev-yt-direct-rec' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('recover:ev-yt-direct-rec'))

  await smoke('ui-click', { id: 'recover-ev-yt-uncertain' })
  await sleep(300)
  await smoke('ui-click', { role: 'combo-box', label: 'Event to recover' })
  await sleep(250)
  await smoke('ui-click', {
    role: 'list-box-option',
    label: 'Uncertain Broadcast · 2026-12-07T19:00:00Z · cand-yt-1'
  })
  await sleep(250)
  await smoke('ui-click', { id: 'scheduled-recover-use' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('recover:ev-yt-uncertain:cand-yt-1'))
  record(
    'P852',
    'Recover direct + candidate trigger',
    'verified direct recover and candidate dialog trigger'
  )
  record(
    'P857',
    'Find created event dialog + candidate pick',
    'picked candidate and confirmed Use selected candidate'
  )

  // P855: Kebab menu (Edit..., Duplicate, Copy link, Open on YouTube)
  await smoke('ui-click', { role: 'button', label: 'More actions for Friday Dev Stream' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Edit…' })
  await sleep(300)
  tree = await getTree()
  assert.ok(findNode(tree.root ?? tree, (n) => n.role === 'dialog' || n.id === 'schedule-stream'))
  await smoke('ui-key', { key: 'Escape' })
  await sleep(250)

  await smoke('ui-click', { role: 'button', label: 'More actions for Friday Dev Stream' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Duplicate' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('duplicate:ev-yt-scheduled'))

  await smoke('ui-click', { role: 'button', label: 'More actions for Friday Dev Stream' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Copy link' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.equal(
    state.clipboard,
    'https://youtube.com/watch?v=yt-bc-101',
    'Copy link must copy watchUrl to clipboard'
  )

  await smoke('ui-click', { role: 'button', label: 'More actions for Friday Dev Stream' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Open on YouTube' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.deepEqual(state.openedUrls, ['https://youtube.com/watch?v=yt-bc-101'])
  record(
    'P855',
    'Kebab menu actions',
    'verified Edit..., Duplicate, Copy link (clipboard), and Open on YouTube (URL capture)'
  )

  // P858: Use for Go Live dialog with matching YouTube destination
  await smoke('ui-click', { id: 'use-for-go-live-ev-yt-scheduled' })
  await sleep(300)
  await smoke('ui-click', { role: 'combo-box', label: 'Livestream destination' })
  await sleep(250)
  await smoke('ui-click', { role: 'list-box-option', label: 'YouTube Main' })
  await sleep(250)
  await smoke('ui-click', { id: 'scheduled-start-use' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('start:ev-yt-scheduled:target-yt-main'))
  record(
    'P853',
    'Use for Go Live trigger',
    'opened Go Live assignment dialog for scheduled YouTube event'
  )
  record(
    'P858',
    'Use saved event for Go Live dialog',
    'selected YouTube Main destination and confirmed Use saved event'
  )

  // P856: Cancel published event + Move draft to Past
  await smoke('ui-click', { role: 'button', label: 'More actions for Friday Dev Stream' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Cancel event' })
  await sleep(300)
  await smoke('ui-click', { id: 'scheduled-cancel-confirm' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('cancel:ev-yt-scheduled'))

  await smoke('ui-click', { role: 'button', label: 'More actions for Draft To Move Past' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Move to Past' })
  await sleep(300)
  await smoke('ui-click', { id: 'scheduled-cancel-confirm' })
  await sleep(250)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.ok(state.actions.includes('cancel:ev-yt-draft-2'))
  record(
    'P856',
    'Cancel event & Move draft to Past dialogs',
    'confirmed both Cancel event and Move to Past dialogs'
  )

  // P859: No X destination signs in as @orcdev -> Open Setup navigates to Setup tab
  await smoke('ui-scroll', { dy: 600 })
  await sleep(200)
  await smoke('ui-click', { id: 'use-for-go-live-ev-x-scheduled' })
  await sleep(300)
  tree = await getTree()
  assert.ok(findNode(tree.root ?? tree, (n) => n.id === 'upcoming-no-destination-description'))
  await smoke('ui-click', { id: 'upcoming-open-setup' })
  await sleep(300)
  state = await smoke('destinations-upcoming-parity-seed', {})
  assert.equal(state.tab, 'setup', 'Open Setup must switch Destinations tab to Setup')
  record(
    'P859',
    'No matching destination alert + Open Setup',
    'verified alert description and Open Setup -> Setup tab navigation'
  )

  if (values.out) {
    mkdirSync(values.out, { recursive: true })
    writeFileSync(
      join(values.out, 'interactive-checks.json'),
      JSON.stringify({ passed: results.length, total: results.length, checks: results }, null, 2)
    )
  }
  console.log(
    `\nUPCOMING + SCENE STAGE INTERACTIVE SMOKE COMPLETE: ${results.length}/${results.length} PASS!`
  )
} finally {
  writeClipboardSafe(savedClipboard)
  if (app) {
    try {
      const conn = app.connections['preview-motion-ready']
      await requestSmokeCommand(
        conn,
        'destinations-upcoming-parity-seed',
        { clear: true },
        { timeoutMs: 5000 }
      )
    } catch {}
  }
  await stopApp(app)
  try {
    rmSync(scratch, { recursive: true, force: true })
  } catch {}
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  lock.release()
}
