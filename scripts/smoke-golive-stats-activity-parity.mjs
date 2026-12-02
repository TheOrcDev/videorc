#!/usr/bin/env node
// Interactive parity smoke for:
// - Go Live X Category select (P1562 Go Live half: Ready pick, Loading, Idle, Gone, Failed + Try again)
// - Stream Manager stats.rs (P945 ON AIR / Recording chips, P946 Watchdog alert ranking + hover card + Studio fix relay, P949 left/right pointer drag-reorder)
// - Stream Manager activity.rs (P988 Show on stream / Take off stream + On stream badge + Reconnect Twitch + Copy)
//
// Uses strictly debug-only local parity seeds with zero network or cloud spend.

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFileSync, linkSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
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

const buildDir = resolve(values.build ?? join(repo, 'target/debug'))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const descendants = (rootPid) => {
  try {
    const out = execFileSync('ps', ['-axo', 'pid=,ppid='], { encoding: 'utf8' })
    const kids = new Map()
    for (const line of out.split('\n')) {
      const m = line.trim().match(/^(\d+)\s+(\d+)$/)
      if (!m) continue
      const p = Number(m[1])
      const pp = Number(m[2])
      if (!kids.has(pp)) kids.set(pp, [])
      kids.get(pp).push(p)
    }
    const found = []
    const stack = [rootPid]
    while (stack.length > 0) {
      const cur = stack.pop()
      for (const child of kids.get(cur) ?? []) {
        found.push(child)
        stack.push(child)
      }
    }
    return found
  } catch {
    return []
  }
}

const killOwnedPids = (pids, sig) => {
  for (const pid of pids) {
    try {
      process.kill(pid, sig)
    } catch {}
  }
}

const collectNodes = (node, pred, out = []) => {
  if (!node || typeof node !== 'object') return out
  if (pred(node)) out.push(node)
  for (const child of node.children ?? []) collectNodes(child, pred, out)
  return out
}

const findNode = (tree, pred) => collectNodes(tree.root ?? tree, pred)[0] ?? null
const hasId = (n, id) => n.id === id || (typeof n.id === 'string' && n.id.endsWith(`::${id}`))
const nodeText = (n) =>
  n.role === 'label' || n.role === 'text-run'
    ? n.value || n.label || ''
    : [n.label, n.value].filter(Boolean).join(' ')

const X_CATEGORIES = [
  { id: 'gaming', name: 'Gaming' },
  { id: 'music', name: 'Music' },
  { id: 'sports', name: 'Sports' }
]

const LIVE_PROVIDERS = [
  {
    id: 'twitch:main',
    platform: 'twitch',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  },
  {
    id: 'youtube:main',
    platform: 'youtube',
    state: 'connected',
    read: 'ready',
    write: 'read-only',
    message: ''
  }
]

const LIVE_ACTIVITY_MESSAGES = [
  {
    id: 'act-follow-1',
    platform: 'twitch',
    sessionId: 'sm-smoke-1',
    authorName: 'RiverFollower',
    messageText: '',
    eventType: 'follow',
    receivedAt: '2026-11-30T00:05:00Z',
    details: { kind: 'follow', handle: 'river_follower' }
  },
  {
    id: 'act-tip-1',
    platform: 'youtube',
    sessionId: 'sm-smoke-1',
    authorName: 'CedarTip',
    messageText: 'Keep going!',
    eventType: 'paid',
    receivedAt: '2026-11-30T00:07:00Z',
    details: { kind: 'super-chat', amountDisplay: '$15.50' }
  }
]

const LIVE_STATS_SEED = {
  clipAvailable: true,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T00:00:00Z',
    latestViewers: {
      sessionId: 'sm-smoke-1',
      platforms: [
        { platform: 'twitch', count: 140 },
        { platform: 'youtube', count: 85 }
      ],
      total: 225,
      at: '2026-11-30T00:15:00Z'
    },
    peakViewers: 260,
    viewerHistory: [
      ['2026-11-30T00:05:00Z', 120],
      ['2026-11-30T00:10:00Z', 190],
      ['2026-11-30T00:15:00Z', 225]
    ],
    audience: {
      sessionId: 'sm-smoke-1',
      platforms: [
        {
          platform: 'twitch',
          metric: 'followers',
          capability: 'available',
          total: 1200,
          delta: 14,
          subscribers: 32,
          audienceScopes: false,
          followerGains: [{ at: '2026-11-30T00:04:00Z', count: 2 }]
        }
      ],
      updatedAt: '2026-11-30T00:15:00Z'
    },
    chatTotals: {
      status: 'available',
      sessionId: 'sm-smoke-1',
      revision: 4,
      messageCount: 88,
      chatters: 29,
      follows: 14,
      supporters: 5,
      bits: 500,
      raids: 1,
      platforms: ['twitch', 'youtube'],
      tips: [{ currency: 'USD', amountMicros: 15_500_000 }]
    },
    alerts: [
      {
        id: 'alert-snoozed',
        check: 'mic-muted',
        severity: 'critical',
        state: 'snoozed',
        since: '2026-11-30T00:01:00Z',
        title: 'Your microphone is muted',
        detail: 'Snoozed alert must not win the chip.',
        source: 'desktop',
        fixes: [{ kind: 'unmute', label: 'Unmute' }]
      },
      {
        id: 'alert-warn',
        check: 'destination-down',
        severity: 'warning',
        state: 'open',
        since: '2026-11-30T00:02:00Z',
        title: 'YouTube has been down for 0:20',
        detail: 'Check YouTube Studio.',
        source: 'cloud',
        platform: 'youtube',
        targetId: 'yt-1',
        fixes: [{ kind: 'open-livestream', label: 'Open Destinations' }]
      },
      {
        id: 'alert-crit',
        check: 'bitrate-floor',
        severity: 'critical',
        state: 'open',
        since: '2026-11-30T00:03:00Z',
        title: 'Bitrate dropped',
        detail: 'Upload fell below target bitrate.',
        source: 'desktop',
        fixes: [
          { kind: 'open-health', label: 'Open Health' },
          { kind: 'open-livestream', label: 'Open Destinations' }
        ]
      }
    ]
  },
  chat: {
    sessionId: 'sm-smoke-1',
    providers: LIVE_PROVIDERS,
    messages: LIVE_ACTIVITY_MESSAGES,
    updatedAt: '2026-11-30T00:15:00Z'
  }
}

const scratch = mkdtempSync(join(tmpdir(), 'golive-sm-parity-bin-'))
const place = (name) => {
  const target = join(scratch, name)
  try {
    linkSync(join(buildDir, name), target)
  } catch {
    copyFileSync(join(buildDir, name), target)
  }
  return target
}
const bins = { app: place('Videorc'), backend: place('videorc-backend') }
const stateDir = mkdtempSync(join(tmpdir(), 'golive-sm-parity-state-'))
const profileDir = join(stateDir, 'profile')
const shotsDir = join(stateDir, 'shots')
mkdirSync(profileDir, { recursive: true })
mkdirSync(shotsDir, { recursive: true })

const lock = await requireAppRunLock({
  lane: 'smoke-golive-stats-activity-parity',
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
    await Promise.race([handle.stop().catch(() => {}), sleep(10_000)])
  } catch {}
  const all = [...kids, ...(pid ? [pid] : [])]
  killOwnedPids(all, 'SIGTERM')
  await sleep(300)
  killOwnedPids(all, 'SIGKILL')
}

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
      args: ['--backend', bins.backend, '--workspace', repo],
      cwd: repo
    },
    timeoutMs: 180_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })
  const conn = app.connections['preview-motion-ready']
  const smoke = (command, params = {}) =>
    requestSmokeCommand(conn, command, params, { timeoutMs: 30_000 })
  const getTree = async (params = {}) => {
    for (let i = 0; i < 12; i++) {
      try {
        return await smoke('ui-tree', { depth: 40, ...params })
      } catch (err) {
        if (i === 11) throw err
        await sleep(300)
      }
    }
    return smoke('ui-tree', { depth: 40, ...params })
  }

  await smoke('studio-put-setting', { key: 'onboardingCompletedVersion', value: 'creator-ux-v1' })
  await smoke('studio-put-setting', {
    key: 'videorc.firstRun',
    value: JSON.stringify({
      version: 2,
      status: 'done',
      step: 'permissions',
      goal: 'stream',
      updatedAt: '2026-11-30T00:00:00Z'
    })
  })
  await smoke('resize-window', { width: 1280, height: 820 })
  await smoke('raise-window', { role: 'main', level: 'floating', focus: false }).catch(() => {})
  await sleep(500)
  // Wake AccessKit tree on main window
  await getTree()

  // =========================================================================
  // 1. Go Live X Category Select (P1562 Go Live half)
  // =========================================================================
  const xTarget = (enabled) => ({
    id: 'x',
    platform: 'x',
    label: 'X',
    enabled,
    serverUrl: '',
    urlMode: 'server-and-key',
    streamKey: '',
    streamKeyPresent: false,
    authMode: 'oauth',
    status: { state: 'not-configured' },
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z'
  })
  await smoke('enable-synthetic-source', {})
  await smoke('studio-capture-configure', {
    config: {
      streamEnabled: true,
      streaming: {
        enabled: true,
        mode: 'single',
        defaultOutputPreset: 'stream-safe-1080p30',
        defaultBitrateKbps: 6000,
        enabledTargetIds: ['x'],
        targets: [xTarget(true)]
      }
    }
  })
  // Loading state first (before any category is saved)
  await smoke('studio-destinations-parity-seed', {
    clear: true,
    draftTitle: 'Friday X Live',
    xLiveCategoriesStatus: 'loading',
    xLiveCategories: [],
    xCategory: null
  })
  await sleep(300)
  await smoke('studio-go-live', { action: 'open' })
  await sleep(500)

  let mainTree = await getTree()
  const findXCategorySelect = (tree) =>
    findNode(
      tree,
      (n) => (n.role === 'combo-box' || n.role === 'button') && nodeText(n).includes('X category')
    )
  let xSelect = findXCategorySelect(mainTree)
  if (!xSelect) {
    const goLiveState = await smoke('studio-go-live', { action: 'state' }).catch(() => null)
    const notes = await smoke('notifications-state').catch(() => null)
    console.error('DIAG goLiveState:', JSON.stringify(goLiveState))
    console.error('DIAG notes:', JSON.stringify(notes))
  }
  assert.ok(xSelect, 'go-live-x-category Select must render when instant X target is enabled')
  assert.equal(
    xSelect.enabled,
    false,
    `X category Select must be disabled while loading; got ${JSON.stringify(xSelect)}`
  )
  assert.ok(
    !xSelect.value,
    `X category Select must have empty value (placeholder) while loading; got ${JSON.stringify(xSelect)}`
  )
  record(
    'P1562',
    'Go Live X Category Loading',
    'disabled with empty value (placeholder) while loading'
  )

  // Idle state (needs X Live auth)
  await smoke('studio-destinations-parity-seed', {
    clear: true,
    draftTitle: 'Friday X Live',
    xLiveCategoriesStatus: 'idle',
    xLiveCategories: [],
    xCategory: null
  })
  await sleep(350)
  mainTree = await getTree()
  const idleNote = findNode(
    mainTree,
    (n) => hasId(n, 'go-live-x-category-note') && nodeText(n).includes('Authorize X Live')
  )
  assert.ok(idleNote, 'Idle note must prompt authorizing X Live')
  record('P1562', 'Go Live X Category Idle', 'Authorize X Live note visible')

  // Failed + Try again local retry (zero network calls) -> picks Music
  await smoke('studio-destinations-parity-seed', {
    clear: true,
    draftTitle: 'Friday X Live',
    xLiveCategoriesStatus: 'failed',
    xLiveCategories: [],
    xCategory: null,
    xLive: { broadcastId: '', retryCategories: X_CATEGORIES }
  })
  await sleep(350)
  mainTree = await getTree()
  const retryBtn = findNode(
    mainTree,
    (n) => n.role === 'button' && nodeText(n).includes('Try again')
  )
  assert.ok(retryBtn, 'Try again button must render on failed status')
  await smoke('ui-click', { role: 'button', label: 'Try again' })
  await sleep(400)
  mainTree = await getTree()
  xSelect = findXCategorySelect(mainTree)
  assert.ok(xSelect, 'go-live-x-category must remain present after Try again')
  await smoke('ui-click', { label: 'X category' })
  await sleep(300)
  mainTree = await getTree()
  const musicOpt = findNode(
    mainTree,
    (n) => n.role === 'list-box-option' && nodeText(n).includes('Music')
  )
  assert.ok(musicOpt, 'Try again must recover categories locally and show Music option')
  await smoke('ui-click', { role: 'list-box-option', label: 'Music' })
  await sleep(300)
  mainTree = await getTree()
  assert.ok(
    findNode(mainTree, (n) => nodeText(n).includes('Music')),
    'Music must be selected after Try again recovery'
  )
  record('P1562', 'Go Live X Category Failed + Try again', 'recovered locally and picked Music')

  // Ready pick Gaming
  await smoke('ui-click', { label: 'X category' })
  await sleep(300)
  await smoke('ui-click', { role: 'list-box-option', label: 'Gaming' })
  await sleep(300)
  mainTree = await getTree()
  const pickedGaming = findNode(mainTree, (n) => nodeText(n).includes('Gaming'))
  assert.ok(pickedGaming, 'Gaming must be selected after picking in Go Live X Category')
  record('P1562', 'Go Live X Category Ready + Pick', 'selected Gaming in #go-live-x-category')

  // Gone saved category state
  await smoke('studio-destinations-parity-seed', {
    clear: true,
    draftTitle: 'Friday X Live',
    xLiveCategoriesStatus: 'ready',
    xLiveCategories: X_CATEGORIES,
    xCategory: { id: 'retro', name: 'Retro' }
  })
  await sleep(350)
  mainTree = await getTree()
  const goneNode = findNode(mainTree, (n) => nodeText(n).includes('no longer lists'))
  assert.ok(goneNode, 'Gone category note ("X no longer lists …") must appear')
  record('P1562', 'Go Live X Category Gone', 'X no longer lists Retro note rendered')

  await smoke('studio-go-live', { action: 'cancel' })
  await smoke('studio-destinations-parity-seed', { clear: true })
  await smoke('studio-capture-configure', {
    config: {
      streamEnabled: false,
      streaming: {
        enabled: false,
        mode: 'single',
        defaultOutputPreset: 'stream-safe-1080p30',
        defaultBitrateKbps: 6000,
        enabledTargetIds: [],
        targets: [xTarget(false)]
      }
    }
  })
  await sleep(300)

  // =========================================================================
  // 2. Stream Manager stats.rs (P945, P946, P949)
  // =========================================================================
  await smoke('studio-stream-manager-parity-seed', {
    clipAvailable: false,
    dashboard: {
      session: 'recording',
      startedAt: '2026-11-30T00:00:00Z',
      alerts: []
    },
    chat: {
      sessionId: 'sm-smoke-rec',
      providers: LIVE_PROVIDERS,
      messages: [],
      updatedAt: '2026-11-30T00:15:00Z'
    }
  })
  await smoke('comments-window-open')
  await sleep(700)
  await smoke('comments-window-set-bounds', { x: 80, y: 80, width: 1120, height: 820 })
  await smoke('raise-window', { role: 'stream-manager', level: 'floating', focus: false }).catch(
    () => {}
  )
  await sleep(400)

  let smTree = await getTree({ window: 'stream-manager' })
  const recChip = findNode(
    smTree,
    (n) => hasId(n, 'stats-session-chip') && nodeText(n).includes('Recording')
  )
  assert.ok(recChip, 'Recording session chip must appear during recording session')
  record('P945', 'Recording session chip', 'verified #stats-session-chip = Recording')

  // Live session + ranked watchdog alert chip + HoverCard fix relay
  await smoke('studio-stream-manager-parity-seed', LIVE_STATS_SEED)
  await sleep(500)
  smTree = await getTree({ window: 'stream-manager' })
  const onAirChip = findNode(
    smTree,
    (n) => hasId(n, 'stats-session-chip') && nodeText(n).includes('ON AIR')
  )
  assert.ok(onAirChip, 'ON AIR session chip must appear during live session')
  record('P945', 'ON AIR session chip', 'verified #stats-session-chip = ON AIR')

  const alertChipNode = findNode(smTree, (n) => hasId(n, 'stats-session-alert'))
  assert.ok(alertChipNode, '#stats-session-alert must render for open watchdog alert')
  assert.ok(
    nodeText(alertChipNode).includes('Connection too slow'),
    `expected ranked chip label 'Connection too slow', got ${JSON.stringify(alertChipNode)}`
  )
  // Rest pointer over #stats-session-alert (via ui-click at its center, then poll >600ms HoverCard open delay)
  await smoke('ui-click', { window: 'stream-manager', id: alertChipNode.id })
  let alertTitle = null
  let alertFixBtn = null
  for (let i = 0; i < 12; i++) {
    await sleep(250)
    smTree = await getTree({ window: 'stream-manager' })
    alertTitle = findNode(
      smTree,
      (n) => hasId(n, 'stats-session-alert-title') && nodeText(n).includes('Bitrate dropped')
    )
    alertFixBtn = findNode(
      smTree,
      (n) => hasId(n, 'stats-alert-fix-open-health') && nodeText(n).includes('Open Health')
    )
    if (alertTitle && alertFixBtn) break
  }
  assert.ok(alertTitle, 'Watchdog HoverCard title must appear on hover')
  assert.ok(alertFixBtn, 'Watchdog HoverCard Open Health fix button must appear on hover')
  await smoke('ui-click', { window: 'stream-manager', id: alertFixBtn.id })
  await sleep(500)
  const mainStateAfterFix = await smoke('main-window-state')
  assert.equal(
    mainStateAfterFix.page,
    'Diagnostics',
    `expected Open Health fix to switch main window to Diagnostics, got ${JSON.stringify(mainStateAfterFix)}`
  )
  record(
    'P946',
    'Watchdog alert chip + HoverCard + Studio fix relay',
    'ranked Connection too slow, opened HoverCard, clicked Open Health -> Studio diagnostics'
  )

  // Move mouse away from alert chip so HoverCard closes before drag test
  await smoke('ui-click', { window: 'stream-manager', x: 600, y: 120 })
  await sleep(500)

  // P949: Pointer drag-reorder (left half = before, right half = after)
  const statBounds = async (id) => {
    const tree = await getTree({ window: 'stream-manager' })
    const node = findNode(tree, (n) => hasId(n, id))
    assert.ok(node?.bounds, `stat cell ${id} must have bounds`)
    return { id: node.id, bounds: node.bounds }
  }

  const followersBefore = (await statBounds('stat-followers')).bounds
  const tipsBefore = (await statBounds('stat-tips')).bounds
  assert.ok(
    followersBefore.x < tipsBefore.x,
    `expected followers (${followersBefore.x}) left of tips (${tipsBefore.x}) initially`
  )

  // Drag tips onto LEFT half of followers -> tips moves BEFORE followers
  await smoke('ui-drag', {
    window: 'stream-manager',
    fromX: tipsBefore.x + tipsBefore.width / 2,
    fromY: tipsBefore.y + tipsBefore.height / 2,
    toX: followersBefore.x + Math.max(2, followersBefore.width * 0.2),
    toY: followersBefore.y + followersBefore.height / 2,
    steps: 12
  })
  await sleep(450)
  const followersAfterLeft = (await statBounds('stat-followers')).bounds
  const tipsAfterLeft = (await statBounds('stat-tips')).bounds
  assert.ok(
    tipsAfterLeft.x < followersAfterLeft.x,
    `expected tips (${tipsAfterLeft.x}) before followers (${followersAfterLeft.x}) after left-half drop`
  )

  // Drag tips onto RIGHT half of followers -> tips moves AFTER followers
  await smoke('ui-drag', {
    window: 'stream-manager',
    fromX: tipsAfterLeft.x + tipsAfterLeft.width / 2,
    fromY: tipsAfterLeft.y + tipsAfterLeft.height / 2,
    toX: followersAfterLeft.x + followersAfterLeft.width * 0.85,
    toY: followersAfterLeft.y + followersAfterLeft.height / 2,
    steps: 12
  })
  await sleep(450)
  const followersAfterRight = (await statBounds('stat-followers')).bounds
  const tipsAfterRightNode = await statBounds('stat-tips')
  const tipsAfterRight = tipsAfterRightNode.bounds
  assert.ok(
    tipsAfterRight.x > followersAfterRight.x,
    `expected tips (${tipsAfterRight.x}) after followers (${followersAfterRight.x}) after right-half drop`
  )
  record(
    'P949',
    'Stats bar pointer drag-reorder (left & right halves)',
    `followers/tips reordered left (${Math.round(tipsAfterLeft.x)} < ${Math.round(followersAfterLeft.x)}) and right (${Math.round(tipsAfterRight.x)} > ${Math.round(followersAfterRight.x)})`
  )

  // Reset stats layout via right-click context menu
  await smoke('ui-click', {
    window: 'stream-manager',
    id: tipsAfterRightNode.id,
    button: 'right'
  })
  await sleep(300)
  await smoke('ui-click', {
    window: 'stream-manager',
    role: 'menu-item',
    label: 'Reset stats'
  })
  await sleep(350)

  // =========================================================================
  // 3. Stream Manager activity.rs (P988: Show on stream / Take off stream, Reconnect Twitch, Copy)
  // =========================================================================
  // Install the debug-only local highlight RPC handler (zero network spend) so
  // `comments.highlight.set` / `.clear` emit real `comments.highlight.status`
  // events back to ActivityPane.
  await smoke('studio-cohost-parity-seed', {
    chat: LIVE_STATS_SEED.chat
  })
  await sleep(400)

  // Click kebab menu on RiverFollower row
  await smoke('ui-click', { window: 'stream-manager', label: 'Actions for RiverFollower' })
  await sleep(350)
  smTree = await getTree({ window: 'stream-manager' })
  assert.ok(
    findNode(smTree, (n) => n.role === 'menu-item' && nodeText(n).includes('Show on stream')),
    'Show on stream menu item must appear for message-backed activity row'
  )
  assert.ok(
    findNode(smTree, (n) => n.role === 'menu-item' && nodeText(n).includes('Thank in chat')),
    'Thank in chat menu item must appear for viewer activity row'
  )
  assert.ok(
    findNode(smTree, (n) => n.role === 'menu-item' && nodeText(n).includes('Copy')),
    'Copy menu item must appear'
  )

  // Click Show on stream -> verify On stream badge + menu toggles to Take off stream
  await smoke('ui-click', {
    window: 'stream-manager',
    role: 'menu-item',
    label: 'Show on stream'
  })
  await sleep(600)
  smTree = await getTree({ window: 'stream-manager' })
  const onStreamBadge = findNode(smTree, (n) => nodeText(n).trim() === 'On stream')
  assert.ok(onStreamBadge, 'On stream badge must appear after clicking Show on stream')

  // Open menu again -> verify Take off stream -> click it -> verify On stream clears
  await smoke('ui-click', { window: 'stream-manager', label: 'Actions for RiverFollower' })
  await sleep(350)
  smTree = await getTree({ window: 'stream-manager' })
  const takeOffItem = findNode(
    smTree,
    (n) => n.role === 'menu-item' && nodeText(n).includes('Take off stream')
  )
  assert.ok(takeOffItem, 'Menu item must flip to Take off stream while row is live on stream')
  await smoke('ui-click', {
    window: 'stream-manager',
    role: 'menu-item',
    label: 'Take off stream'
  })
  await sleep(600)
  smTree = await getTree({ window: 'stream-manager' })
  const onStreamAfterClear = findNode(smTree, (n) => nodeText(n).trim() === 'On stream')
  assert.equal(onStreamAfterClear, null, 'On stream badge must clear after Take off stream')
  const hlCalls = (await smoke('studio-cohost-parity-calls')).calls ?? []
  assert.ok(
    hlCalls.some((c) => c.method === 'comments.highlight.set'),
    'Show on stream must send comments.highlight.set'
  )
  assert.ok(
    hlCalls.some((c) => c.method === 'comments.highlight.clear'),
    'Take off stream must send comments.highlight.clear'
  )
  record(
    'P988',
    'Activity Show on stream / Take off stream round trip',
    'toggled live highlight on RiverFollower row -> On stream badge -> Take off stream -> cleared'
  )

  // Reconnect Twitch on unnamed Twitch follower gain row
  await smoke('ui-click', { window: 'stream-manager', label: 'Actions for 2 new followers' })
  await sleep(350)
  await smoke('ui-click', {
    window: 'stream-manager',
    role: 'menu-item',
    label: 'Reconnect Twitch'
  })
  await sleep(500)
  const mainStateAfterReconnect = await smoke('main-window-state')
  assert.equal(
    mainStateAfterReconnect.page,
    'Live',
    `expected Reconnect Twitch to switch main window to Live (Destinations), got ${JSON.stringify(mainStateAfterReconnect)}`
  )
  record('P988', 'Activity Reconnect Twitch', 'switched main window to Destinations (live)')

  await smoke('studio-cohost-parity-seed', { clear: true })
  await smoke('studio-stream-manager-parity-seed', { clear: true })
  await smoke('comments-window-close')
  await sleep(300)

  if (values.out) {
    mkdirSync(dirname(values.out), { recursive: true })
    writeFileSync(
      values.out,
      JSON.stringify({ passed: results.length, total: results.length, results }, null, 2)
    )
  }
  console.log(`\nALL ${results.length}/${results.length} CHECKS PASSED`)
} finally {
  await stopApp(app)
  lock.release()
  rmSync(scratch, { recursive: true, force: true })
  rmSync(stateDir, { recursive: true, force: true })
}
