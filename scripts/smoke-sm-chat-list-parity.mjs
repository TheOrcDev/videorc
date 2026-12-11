#!/usr/bin/env node
// Interactive end-to-end parity smoke for the final 17 Stream Manager rows:
// - Cross-pane hooks: P945 (History chip), P985 (Narrow Activity Filters menu),
//   P988 (Activity Thank in chat -> Chat composer prefill)
// - Chat Filters & Chrome: P957-P965, P970
// - Chat Rows, Keyboard Roving Focus, Overflow Menu, Person Context Menu & Mark
//   as bot: P966-P969
//
// Uses strictly debug-only local parity seeds with zero network or cloud spend.
// Restores host clipboard and URL interception in `finally`.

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
  [n.text, n.label, n.value].filter((v) => typeof v === 'string' && v.length > 0).join(' ')
const nodeHasExactText = (n, text) => [n.text, n.label, n.value].includes(text)
const allTexts = (tree) =>
  collectNodes(tree.root ?? tree, () => true)
    .map(nodeText)
    .filter(Boolean)
const treeHasText = (tree, substr) => allTexts(tree).some((t) => t.includes(substr))
const hasRow = (tree, author) =>
  Boolean(findNode(tree, (n) => n.label === `Actions for ${author}'s message`))

const readClipboard = () => {
  try {
    return execFileSync('pbpaste', { encoding: 'utf8' })
  } catch {
    return null
  }
}

const writeClipboard = (text) => {
  try {
    execFileSync('pbcopy', { input: text, encoding: 'utf8' })
  } catch {}
}

const PROVIDERS_BASE = [
  {
    id: 'twitch:main',
    platform: 'twitch',
    targetId: 'tw-target-1',
    accountLabel: 'orcdev',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  },
  {
    id: 'youtube:main',
    platform: 'youtube',
    targetId: 'yt-target-1',
    accountLabel: 'OrcDevYT',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  },
  {
    id: 'x:main',
    platform: 'x',
    targetId: 'x-target-1',
    state: 'waiting',
    read: 'needs-videorc-sign-in',
    write: 'read-only',
    message: 'Sign in to Videorc to read X chat.'
  },
  {
    id: 'kick:main',
    platform: 'kick',
    targetId: 'kick-target-1',
    state: 'waiting',
    read: 'needs-sign-in',
    write: 'read-only',
    message: 'Kick chat needs Sign in'
  }
]

const SAMPLE_MESSAGES = [
  {
    id: 'm-ada',
    platform: 'twitch',
    sessionId: 'sm-chat-smoke-1',
    authorId: 'u-ada',
    authorName: 'Ada',
    messageText: 'Check out videorc.com and docs.videorc.com today!',
    eventType: 'message',
    receivedAt: '2026-11-30T11:01:00Z'
  },
  {
    id: 'm-bo',
    platform: 'youtube',
    sessionId: 'sm-chat-smoke-1',
    authorId: 'u-bo',
    authorName: 'Bo',
    messageText: 'Hey @orcdev orbit looks awesome!',
    eventType: 'message',
    receivedAt: '2026-11-30T11:02:00Z'
  },
  {
    id: 'm-x-viewer',
    platform: 'x',
    sessionId: 'sm-chat-smoke-1',
    authorId: 'u-x1',
    authorName: 'XViewer',
    messageText: 'Hello from X!',
    eventType: 'message',
    receivedAt: '2026-11-30T11:03:00Z'
  },
  {
    id: 'm-owner',
    platform: 'twitch',
    sessionId: 'sm-chat-smoke-1',
    authorId: 'u-owner',
    authorName: 'OrcBroadcaster',
    authorRoles: ['broadcaster'],
    messageText: 'Welcome everyone!',
    eventType: 'message',
    receivedAt: '2026-11-30T11:04:00Z'
  },
  {
    id: 'm-new-viewer',
    platform: 'twitch',
    sessionId: 'sm-chat-smoke-1',
    authorId: 'u-unknown',
    authorName: 'NewViewer',
    messageText: 'First time chatting here!',
    eventType: 'message',
    receivedAt: '2026-11-30T11:05:00Z'
  },
  {
    id: 'm-tip-1',
    platform: 'youtube',
    sessionId: 'sm-chat-smoke-1',
    authorId: 'u-cedar',
    authorName: 'CedarTip',
    messageText: 'Super helpful stream!',
    eventType: 'paid',
    amountText: '$15.00',
    receivedAt: '2026-11-30T11:06:00Z',
    details: { kind: 'super-chat', amountDisplay: '$15.00' }
  }
]

const COMMUNITY_PEOPLE = [
  {
    id: 'person-ada-1',
    name: 'Ada',
    accounts: [
      {
        accountKey: 'twitch:u-ada',
        platform: 'twitch',
        name: 'Ada',
        handle: 'ada_dev'
      }
    ],
    streams: 9,
    messages: 42,
    inARow: 3,
    bestInARow: 4,
    regular: true,
    firstSeenAt: '2026-10-01T18:00:00Z',
    support: { bits: 0, kicks: 0, giftedSubs: 0, subMonths: 0, tips: {} },
    note: 'Great reviewer.',
    status: 'normal',
    platforms: ['twitch'],
    memories: [],
    youtube: false
  }
]

const results = []
const record = (name, ok, detail) => {
  results.push({ name, ok, detail })
  console.log(`[${ok ? 'PASS' : 'FAIL'}] ${name}: ${detail}`)
}

const savedClipboard = readClipboard()
const lock = await requireAppRunLock({
  lane: 'smoke-sm-chat-list-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'unknown'} pid ${owner?.pid ?? '?'})`)
})
const stateDir = mkdtempSync(join(tmpdir(), 'videorc-sm-chat-list-smoke-'))
const profileDir = join(stateDir, 'profile')
const shotsDir = join(stateDir, 'shots')
const runDir = join(stateDir, 'bin')
mkdirSync(profileDir, { recursive: true })
mkdirSync(shotsDir, { recursive: true })
mkdirSync(runDir, { recursive: true })
for (const bin of ['Videorc', 'videorc-backend']) {
  try {
    linkSync(join(buildDir, bin), join(runDir, bin))
  } catch {
    copyFileSync(join(buildDir, bin), join(runDir, bin))
  }
}

let app = null
let conn = null

const cmd = async (name, params = {}) =>
  requestSmokeCommand(conn, name, params, { timeoutMs: 30_000 })

const smTree = async () => {
  for (let i = 0; i < 8; i++) {
    try {
      return await cmd('ui-tree', { window: 'stream-manager', depth: 40 })
    } catch (err) {
      if (i === 7) throw err
      await sleep(250)
    }
  }
  return cmd('ui-tree', { window: 'stream-manager', depth: 40 })
}
const clickCenter = async (node, opts = {}) => {
  if (opts.button || !node?.id) {
    assert(node?.bounds, `Expected bounds on node ${JSON.stringify(node?.id ?? node?.label)}`)
    const x = Math.round(node.bounds.x + node.bounds.width / 2)
    const y = Math.round(node.bounds.y + node.bounds.height / 2)
    await cmd('ui-click', { window: 'stream-manager', x, y, ...opts })
    return
  }
  await cmd('ui-click', { window: 'stream-manager', id: node.id, ...opts })
}
const pressKey = async (key, modifiers = []) => {
  await cmd('ui-key', { window: 'stream-manager', key, modifiers })
}
const typeText = async (label, text, clear = false) => {
  await cmd('ui-type', { window: 'stream-manager', label, text, clear })
}
const waitFor = async (predicate, label, timeoutMs = 5000) => {
  const deadline = Date.now() + timeoutMs
  let last = null
  while (Date.now() < deadline) {
    last = await smTree()
    const hit = predicate(last)
    if (hit) return { tree: last, hit }
    await sleep(120)
  }
  const sample = last ? allTexts(last).slice(0, 40) : []
  throw new Error(`Timed out waiting for ${label}; sample texts: ${JSON.stringify(sample)}`)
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
      command: join(runDir, 'Videorc'),
      args: ['--backend', join(runDir, 'videorc-backend'), '--workspace', repo],
      cwd: repo
    },
    timeoutMs: 120_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })
  conn = app.connections['preview-motion-ready']

  await cmd('studio-put-setting', { key: 'onboardingCompletedVersion', value: 'creator-ux-v1' })
  await cmd('studio-put-setting', {
    key: 'videorc.firstRun',
    value: JSON.stringify({
      version: 2,
      completedAt: '2026-11-30T00:00:00Z',
      skipped: false
    })
  })

  // Open Stream Manager at Wide bounds
  await cmd('comments-window-open')
  await sleep(600)
  await cmd('comments-window-set-bounds', { x: 80, y: 80, width: 1120, height: 720 })
  await sleep(400)

  // Seed Co-host mock (overlayLayout + open question on m-ada + community people)
  await cmd('studio-cohost-parity-seed', {
    premium: true,
    onAir: true,
    aiConsent: true,
    resetCalls: true,
    overlayLayout: {
      chat: { showOnStream: false },
      buddy: { showOnStream: true, showInRecording: true }
    },
    communityPeople: COMMUNITY_PEOPLE,
    state: {
      enabled: true,
      status: 'active',
      sessionId: 'sm-chat-smoke-1',
      tickSeq: 10,
      questions: [
        {
          id: 'q-ada',
          text: 'Check out videorc.com?',
          priority: 'high',
          askers: ['Ada'],
          platforms: ['twitch'],
          messageIds: ['m-ada'],
          suggestedReply: '@Ada Thanks!'
        }
      ],
      flags: [],
      alerts: [],
      promises: [],
      sayHi: [],
      welcomeBack: [],
      recentlyResolved: [],
      utterances: []
    }
  })
  await sleep(400)

  // Seed live Stream Manager chat + sign-in rows + chat command failure
  await cmd('studio-stream-manager-parity-seed', {
    clipAvailable: true,
    dashboard: {
      session: 'live',
      startedAt: '2026-11-30T11:00:00Z',
      alerts: []
    },
    chat: {
      sessionId: 'sm-chat-smoke-1',
      providers: PROVIDERS_BASE,
      messages: SAMPLE_MESSAGES,
      updatedAt: '2026-11-30T11:06:00Z'
    },
    commandFailures: [
      {
        sessionId: 'sm-chat-smoke-1',
        destinationId: 'youtube:main',
        platform: 'youtube',
        command: 'go',
        reason: 'Chat is off.'
      }
    ]
  })
  await sleep(500)

  // 1. P957: Platform chips + filtering
  {
    const t0 = await smTree()
    const ytChip = findNode(t0, (n) => n.label === 'YouTube' && n.role === 'button')
    const allChip = findNode(t0, (n) => n.label === 'All' && n.role === 'button')
    assert(ytChip && allChip, 'Expected All and YouTube platform filter chips')
    await clickCenter(ytChip)
    await waitFor((t) => hasRow(t, 'Bo') && !hasRow(t, 'Ada'), 'P957 YouTube filter active')
    await clickCenter(allChip)
    await waitFor((t) => hasRow(t, 'Ada') && hasRow(t, 'Bo'), 'P957 All filter restored')
    record('P957 platform filter chips', true, 'YouTube chip filters list; All restores all rows')
  }

  // 2. P958: Questions (fed from Sidekick) + Mentions filter chips
  {
    const { hit: qBtn } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Questions' && n.role === 'button'),
      'P958 Questions chip visible from Sidekick open question'
    )
    await clickCenter(qBtn)
    await waitFor(
      (t) => hasRow(t, 'Ada') && !hasRow(t, 'Bo'),
      'P958 Questions filter narrowed to m-ada'
    )
    await clickCenter(qBtn)
    await sleep(200)
    const t1 = await smTree()
    const mBtn = findNode(t1, (n) => n.label === 'Mentions' && n.role === 'button')
    assert(mBtn, 'Expected Mentions chip')
    await clickCenter(mBtn)
    await waitFor(
      (t) => hasRow(t, 'Bo') && !hasRow(t, 'Ada'),
      'P958 Mentions filter narrowed to @orcdev'
    )
    await clickCenter(mBtn)
    await waitFor((t) => hasRow(t, 'Ada'), 'P958 Mentions cleared')
    record(
      'P958 Questions & Mentions filters',
      true,
      'Questions wired from Sidekick; Mentions narrows to @orcdev'
    )
  }

  // 3. P960 + P964: Search chat, No match empty state, Esc clears & blurs
  {
    const t0 = await smTree()
    const searchInput = findNode(t0, (n) => n.label === 'Search chat')
    assert(searchInput, 'Expected Search chat input')
    await typeText('Search chat', 'orbit', true)
    await waitFor((t) => hasRow(t, 'Bo') && !hasRow(t, 'Ada'), 'P960 search narrowed to orbit')
    await typeText('Search chat', 'orbitzzzzzz', true)
    await waitFor(
      (t) => treeHasText(t, 'No messages match these filters.'),
      'P964 no match empty state'
    )
    await pressKey('Escape')
    await waitFor(
      (t) => hasRow(t, 'Ada') && hasRow(t, 'Bo'),
      'P960 Escape cleared search and restored rows'
    )
    record(
      'P960 & P964 search + Esc clear + no-match empty',
      true,
      'Search filtered, no-match shown, Esc cleared & restored'
    )
  }

  // 4. P961: Chat on stream switch reads & persists overlays.layout.set
  {
    const t0 = await smTree()
    const sw = findNode(t0, (n) => n.label === 'Chat on stream')
    assert(sw, 'Expected Chat on stream switch')
    await clickCenter(sw)
    await sleep(400)
    const mockState = await cmd('studio-cohost-parity-calls')
    const layoutSet = (mockState.calls ?? []).find(
      (c) => c.method === 'overlays.layout.set' && c.params?.chat?.showOnStream === true
    )
    assert(
      layoutSet,
      `Expected overlays.layout.set with chat.showOnStream=true, got ${JSON.stringify(mockState.calls)}`
    )
    record(
      'P961 Chat on stream switch',
      true,
      'Persisted chat.showOnStream=true via overlays.layout.set'
    )
  }

  // 5. P962 + P963: Sign-in rows and chat command reply failure + Dismiss
  {
    const t0 = await smTree()
    assert(
      findNode(t0, (n) => n.label === 'X: Sign in to Videorc'),
      'Expected X: Sign in to Videorc button'
    )
    assert(
      findNode(t0, (n) => n.label === 'Kick: Use Sign in'),
      'Expected Kick: Use Sign in button'
    )
    const failText = "!go couldn't answer on YouTube: Chat is off."
    const dismissBtn = findNode(t0, (n) => n.label === `Dismiss: ${failText}`)
    assert(dismissBtn, 'Expected Dismiss button on failure row')
    await clickCenter(dismissBtn)
    await waitFor(
      (t) => !findNode(t, (n) => n.label === `Dismiss: ${failText}`),
      'P963 failure row dismissed'
    )
    record(
      'P962 & P963 sign-in rows + command failure dismiss',
      true,
      'Both sign-in rows rendered; failure row dismissed cleanly'
    )
  }

  // 6. P966: Roving keyboard focus & actions (Up/Down/Home/End/H/C/R/Backspace)
  {
    const t0 = await smTree()
    const boBody = findNode(
      t0,
      (n) => typeof n.label === 'string' && n.label.startsWith('Bo on YouTube:')
    )
    assert(boBody, 'Expected chat row body for Bo')
    await clickCenter(boBody)
    await sleep(200)
    // Home jumps to first row (m-ada), C copies "Ada: Check out videorc.com and docs.videorc.com today!"
    await pressKey('Home')
    await sleep(150)
    await pressKey('c')
    await sleep(250)
    const copied = readClipboard()
    assert.equal(
      copied,
      'Ada: Check out videorc.com and docs.videorc.com today!',
      `Expected C shortcut to copy m-ada text, got ${JSON.stringify(copied)}`
    )
    // H highlights m-ada via comments.highlight.set
    await cmd('studio-cohost-parity-seed', { resetCalls: true })
    await pressKey('h')
    await sleep(350)
    const afterH = await cmd('studio-cohost-parity-calls')
    const hlCall = (afterH.calls ?? []).find((c) => c.method === 'comments.highlight.set')
    assert(
      hlCall,
      `Expected H shortcut to call comments.highlight.set, got ${JSON.stringify(afterH.calls)}`
    )
    // Backspace triggers 3s Undo toast for Remove from chat
    await pressKey('Backspace')
    await waitFor((t) => treeHasText(t, "Removing Ada's message"), 'P966 Backspace Undo toast')
    // Click Undo so m-ada stays live (wait until toast finishes sliding into view)
    const { hit: undoBtn } = await waitFor(
      (t) =>
        findNode(
          t,
          (n) =>
            n.label === 'Undo' &&
            n.role === 'button' &&
            n.bounds &&
            n.bounds.y + n.bounds.height < 715
        ),
      'P966 Undo button settled inside window'
    )
    await clickCenter(undoBtn)
    await sleep(250)
    // Click m-bo body again, Home -> R prefills "@Ada " into composer
    const t2 = await smTree()
    const boBody2 = findNode(
      t2,
      (n) => typeof n.label === 'string' && n.label.startsWith('Bo on YouTube:')
    )
    await clickCenter(boBody2)
    await sleep(150)
    await pressKey('Home')
    await sleep(150)
    await pressKey('r')
    await waitFor((t) => {
      const draft = findNode(t, (n) => n.label === 'Message or local command')
      return draft?.value === '@Ada '
    }, 'P966 R shortcut prefilled @Ada in composer')
    record(
      'P966 roving keyboard list & shortcuts',
      true,
      'Home/C/H/Backspace+Undo/R verified end-to-end'
    )
  }

  // 7. P967: Row overflow menu (Show/Take off, Reply, About, Open/Copy multi-links, Copy, Remove)
  {
    await cmd('os-integration-parity-seed', { interceptUrls: true })
    const t0 = await smTree()
    const kebab = findNode(t0, (n) => n.label === "Actions for Ada's message")
    assert(kebab, 'Expected kebab trigger for Ada')
    await clickCenter(kebab)
    const { tree: menuTree } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Open videorc.com'),
      'P967 row overflow menu open'
    )
    for (const label of [
      'Reply',
      'About Ada',
      'Open videorc.com',
      'Copy videorc.com link',
      'Open docs.videorc.com',
      'Copy docs.videorc.com link',
      'Copy',
      'Remove from chat'
    ]) {
      assert(
        findNode(menuTree, (n) => n.label === label),
        `Expected overflow menu item "${label}"`
      )
    }
    // Click Copy videorc.com link
    await clickCenter(findNode(menuTree, (n) => n.label === 'Copy videorc.com link'))
    await sleep(250)
    assert.equal(
      readClipboard(),
      'https://videorc.com',
      'Expected Copy videorc.com link to copy URL'
    )

    // Reopen kebab and click Open videorc.com -> captured by URL interceptor
    const t1 = await smTree()
    await clickCenter(findNode(t1, (n) => n.label === "Actions for Ada's message"))
    const { hit: openLink } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Open videorc.com'),
      'P967 Open videorc.com item'
    )
    await clickCenter(openLink)
    await sleep(300)
    const osInfo = await cmd('os-integration-parity-seed', {})
    assert(
      (osInfo.openedUrls ?? []).includes('https://videorc.com/'),
      `Expected intercepted URL https://videorc.com/, got ${JSON.stringify(osInfo.openedUrls)}`
    )
    await cmd('os-integration-parity-seed', { interceptUrls: false })

    // Reopen kebab and click About Ada -> opens PersonCard
    const t2 = await smTree()
    await clickCenter(findNode(t2, (n) => n.label === "Actions for Ada's message"))
    const { hit: aboutAda } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'About Ada'),
      'P967 About Ada item'
    )
    await clickCenter(aboutAda)
    const { tree: pcTree } = await waitFor(
      (t) => treeHasText(t, 'Sidekick remembers'),
      'P967 PersonCard opened via About Ada'
    )
    const closePc = findNode(pcTree, (n) => n.label === 'Close' && n.role === 'button')
    if (closePc) {
      await clickCenter(closePc)
    } else {
      await pressKey('Escape')
    }
    await waitFor((t) => !treeHasText(t, 'Sidekick remembers'), 'P967 PersonCard closed')
    record(
      'P967 row overflow menu',
      true,
      'Multi-link Open/Copy, About Ada -> PersonCard, Reply, Copy, Remove verified'
    )
  }

  // 8. P968 & P969: Person context menu gating, X disable reason, Mark as bot + Undo + unremembered warning
  {
    const t0 = await smTree()
    // Broadcaster row must NOT have About OrcBroadcaster in overflow menu
    const ownerKebab = findNode(t0, (n) => n.label === "Actions for OrcBroadcaster's message")
    assert(ownerKebab, 'Expected kebab on broadcaster row')
    await clickCenter(ownerKebab)
    await waitFor((t) => findNode(t, (n) => n.label === 'Copy'), 'Owner overflow menu open')
    const ownerMenuTree = await smTree()
    assert(
      !findNode(ownerMenuTree, (n) => n.label === 'About OrcBroadcaster'),
      'Broadcaster row must not offer About OrcBroadcaster'
    )
    await pressKey('Escape')
    await sleep(200)

    // Right-click X viewer row -> Same person as… disabled with X_SELF_LINK_REASON
    const tx = await smTree()
    const xBody = findNode(
      tx,
      (n) => typeof n.label === 'string' && n.label.startsWith('XViewer on X:')
    )
    assert(xBody, 'Expected X viewer row body')
    await clickCenter(xBody, { button: 'right' })
    const { tree: xMenuTree } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'About XViewer'),
      'P968 X person context menu'
    )
    const samePersonX = findNode(xMenuTree, (n) => n.label === 'Same person as…')
    assert(samePersonX, 'Expected Same person as… on X context menu')
    assert.deepEqual(
      samePersonX.actions ?? [],
      [],
      `Expected Same person as… non-actionable (disabled) for X viewer, got ${JSON.stringify(samePersonX)}`
    )
    await pressKey('Escape')
    await sleep(200)

    // Right-click remembered viewer Ada -> Mark as bot -> RPC + toast + Undo
    await cmd('studio-cohost-parity-seed', { resetCalls: true })
    const tAda = await smTree()
    const adaBody = findNode(
      tAda,
      (n) => typeof n.label === 'string' && n.label.startsWith('Ada on Twitch:')
    )
    await clickCenter(adaBody, { button: 'right' })
    const { hit: markBotAda } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Mark as bot'),
      'P969 Mark as bot menu item for Ada'
    )
    await clickCenter(markBotAda)
    await waitFor((t) => treeHasText(t, 'Ada is marked as a bot'), 'P969 Mark as bot success toast')
    const afterBot = await cmd('studio-cohost-parity-calls')
    const botCall = (afterBot.calls ?? []).find(
      (c) =>
        c.method === 'cohost.community.update' &&
        c.params?.personId === 'person-ada-1' &&
        c.params?.status === 'bot'
    )
    assert(
      botCall,
      `Expected cohost.community.update status=bot, got ${JSON.stringify(afterBot.calls)}`
    )
    const { hit: undoBot } = await waitFor(
      (t) =>
        findNode(
          t,
          (n) =>
            n.label === 'Undo' &&
            n.role === 'button' &&
            n.bounds &&
            n.bounds.y + n.bounds.height < 715
        ),
      'P969 Undo button settled inside window'
    )
    await clickCenter(undoBot)
    await sleep(350)
    const afterUndoBot = await cmd('studio-cohost-parity-calls')
    const undoCall = (afterUndoBot.calls ?? []).find(
      (c) =>
        c.method === 'cohost.community.update' &&
        c.params?.personId === 'person-ada-1' &&
        c.params?.status === 'normal'
    )
    assert(
      undoCall,
      `Expected Undo to call cohost.community.update status=normal, got ${JSON.stringify(afterUndoBot.calls)}`
    )

    // Right-click unremembered viewer NewViewer -> Mark as bot -> warning toast
    const tNew = await smTree()
    const newBody = findNode(
      tNew,
      (n) => typeof n.label === 'string' && n.label.startsWith('NewViewer on Twitch:')
    )
    await clickCenter(newBody, { button: 'right' })
    const { hit: markBotNew } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Mark as bot'),
      'P969 Mark as bot for unremembered NewViewer'
    )
    await clickCenter(markBotNew)
    await waitFor(
      (t) => treeHasText(t, 'Videorc starts remembering NewViewer from their next message.'),
      'P969 unremembered warning toast'
    )
    record(
      'P968 & P969 person context menu + Mark as bot',
      true,
      'Broadcaster gated, X link disabled, bot+Undo RPCs and unremembered warning verified'
    )
  }

  // 9. P988: Activity Thank in chat -> prefills Chat composer & focuses it
  {
    const t0 = await smTree()
    // Activity pane is visible at Wide width; find CedarTip's kebab menu in Activity
    const actMenu = findNode(t0, (n) => n.label === 'Actions for CedarTip' && n.role === 'button')
    assert(actMenu, 'Expected Activity kebab menu on CedarTip')
    await clickCenter(actMenu)
    const { hit: thankItem } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Thank in chat'),
      'P988 Thank in chat menu item'
    )
    await clickCenter(thankItem)
    await waitFor((t) => {
      const draft = findNode(t, (n) => n.label === 'Message or local command')
      return typeof draft?.value === 'string' && draft.value.includes('CedarTip')
    }, 'P988 Thank in chat prefilled composer')
    record(
      'P988 Activity Thank in chat hook',
      true,
      'Thank in chat prefilled composer with CedarTip mention'
    )
  }

  // 10. P959 & P985: Narrow (<640 px) Chat & Activity Filters menus
  {
    await cmd('comments-window-set-bounds', { x: 80, y: 80, width: 520, height: 700 })
    await sleep(450)
    const tNarrow = await smTree()
    const chatFiltersBtn = findNode(tNarrow, (n) => n.label === 'Chat filters')
    assert(chatFiltersBtn, 'Expected Narrow Chat Filters trigger')
    await clickCenter(chatFiltersBtn)
    const { tree: chatMenuTree } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Every platform'),
      'P959 Narrow Chat Filters menu open'
    )
    assert(
      findNode(chatMenuTree, (n) => n.label === 'Questions'),
      'Expected Questions in Narrow Chat Filters menu'
    )
    assert(
      findNode(chatMenuTree, (n) => n.label === 'Mentions'),
      'Expected Mentions in Narrow Chat Filters menu'
    )
    await clickCenter(findNode(chatMenuTree, (n) => n.label === 'Mentions'))
    await waitFor((t) => {
      const btn = findNode(t, (n) => n.label === 'Chat filters')
      return btn && collectNodes(btn, (c) => nodeHasExactText(c, '1')).length > 0
    }, 'P959 inline active count badge on Chat Filters button')
    // Reset Mentions off (checkbox keeps dropdown open; reopen only if closed)
    let tReset = await smTree()
    let mentionsReset = findNode(tReset, (n) => n.label === 'Mentions')
    if (!mentionsReset) {
      await clickCenter(findNode(tReset, (n) => n.label === 'Chat filters'))
      mentionsReset = (
        await waitFor(
          (t) => findNode(t, (n) => n.label === 'Mentions'),
          'P959 Mentions checkbox to reset'
        )
      ).hit
    }
    await clickCenter(mentionsReset)
    await pressKey('Escape')
    await sleep(200)

    // Switch to Activity tab at Narrow (<640 px) -> test P985 Activity Filters menu
    const tTabs = await smTree()
    const actTab = findNode(
      tTabs,
      (n) =>
        (n.role === 'tab' || n.role === 'button') &&
        typeof n.label === 'string' &&
        n.label.startsWith('Activity')
    )
    assert(actTab, 'Expected Narrow Activity tab button')
    await clickCenter(actTab)
    const { hit: actFiltersBtn } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Activity filters'),
      'P985 Narrow Activity Filters trigger'
    )
    await clickCenter(actFiltersBtn)
    const { hit: tipsCheckbox } = await waitFor(
      (t) => findNode(t, (n) => typeof n.label === 'string' && n.label.startsWith('Tips')),
      'P985 Tips checkbox in Activity Filters menu'
    )
    await clickCenter(tipsCheckbox)
    await waitFor((t) => {
      const btn = findNode(t, (n) => n.label === 'Activity filters')
      return btn && collectNodes(btn, (c) => nodeHasExactText(c, '1')).length > 0
    }, 'P985 inline active count badge on Activity Filters button')
    await pressKey('Escape')
    await sleep(200)
    // Switch back to Chat tab & Wide bounds
    const tBackChat = await smTree()
    const chatTab = findNode(
      tBackChat,
      (n) =>
        (n.role === 'tab' || n.role === 'button') &&
        typeof n.label === 'string' &&
        n.label.startsWith('Chat')
    )
    await clickCenter(chatTab)
    await cmd('comments-window-set-bounds', { x: 80, y: 80, width: 1120, height: 720 })
    await sleep(400)
    record(
      'P959 & P985 Narrow Chat & Activity Filters menus',
      true,
      'Both collapsed menus opened and rendered inline active count badges'
    )
  }

  // 11. P970: Jump chip (Latest -> 1 new filtered -> New chat -> click returns to bottom)
  {
    const many = Array.from({ length: 30 }, (_, i) => ({
      id: `m-bulk-${i}`,
      platform: i % 2 === 0 ? 'twitch' : 'youtube',
      sessionId: 'sm-jump-1',
      authorId: `u-b-${i}`,
      authorName: `Viewer${i}`,
      messageText: `Message number ${i} filling up the chat viewport cleanly.`,
      eventType: 'message',
      receivedAt: `2026-11-30T12:${String(Math.floor(i / 60)).padStart(2, '0')}:${String(i % 60).padStart(2, '0')}Z`
    }))
    await cmd('studio-chat-seed', {
      onAir: true,
      snapshot: {
        sessionId: 'sm-jump-1',
        providers: PROVIDERS_BASE.slice(0, 2),
        messages: many,
        updatedAt: '2026-11-30T12:00:30Z'
      }
    })
    await sleep(450)
    // Scroll up inside #chat-messages via wheel (negative dy scrolls up)
    const tScroll = await smTree()
    const listNode = findNode(tScroll, (n) => n.label === 'Chat messages')
    assert(listNode?.bounds, 'Expected Chat messages list bounds')
    for (let i = 0; i < 6; i++) {
      await cmd('ui-scroll', { window: 'stream-manager', id: listNode.id, dx: 0, dy: -260 })
      await sleep(80)
    }
    const isJumpChip = (n) => typeof n.label === 'string' && n.label.startsWith('Chat paused:')
    await waitFor(
      (t) => findNode(t, (n) => isJumpChip(n) && n.label.includes('reading back')),
      'P970 Latest jump chip after scrolling up'
    )
    // Filter to Twitch, then push a YouTube arrival (must NOT bump count) and a Twitch arrival (bumps to "1 new")
    const tFilt = await smTree()
    await clickCenter(findNode(tFilt, (n) => n.label === 'Twitch' && n.role === 'button'))
    await sleep(200)
    await cmd('studio-chat-seed', {
      message: {
        id: 'm-hidden-yt',
        platform: 'youtube',
        sessionId: 'sm-jump-1',
        authorId: 'u-yt-new',
        authorName: 'HiddenYT',
        messageText: 'Filtered out arrival',
        eventType: 'message',
        receivedAt: '2026-11-30T12:01:00Z'
      }
    })
    await sleep(250)
    const tAfterHidden = await smTree()
    assert(
      !findNode(tAfterHidden, (n) => isJumpChip(n) && n.label.includes('1 new')),
      'Hidden filtered arrival must not bump unread count'
    )
    await cmd('studio-chat-seed', {
      message: {
        id: 'm-visible-tw',
        platform: 'twitch',
        sessionId: 'sm-jump-1',
        authorId: 'u-tw-new',
        authorName: 'VisibleTW',
        messageText: 'Matching arrival',
        eventType: 'message',
        receivedAt: '2026-11-30T12:01:05Z'
      }
    })
    await waitFor(
      (t) => findNode(t, (n) => isJumpChip(n) && n.label.includes('1 new')),
      'P970 1 new on matching arrival'
    )
    // Mark incomplete -> "New chat"
    await cmd('studio-chat-seed', { markIncomplete: true })
    await waitFor(
      (t) => findNode(t, (n) => isJumpChip(n) && n.label.includes('New chat')),
      'P970 New chat on incomplete delivery'
    )
    const tJump = await smTree()
    await clickCenter(findNode(tJump, isJumpChip))
    await waitFor((t) => !findNode(t, isJumpChip), 'P970 jump chip cleared after click')
    // Reset filter back to All
    const tAll = await smTree()
    const allChip = findNode(tAll, (n) => n.label === 'All' && n.role === 'button')
    if (allChip) await clickCenter(allChip)
    record(
      'P970 jump chip (Latest / filtered N new / New chat)',
      true,
      'Filtered arrivals, incomplete fallback, and click-to-bottom verified'
    )
  }

  // 12. P965: Off-air, live no-chat, live connected with badges, live failed provider notice
  {
    await cmd('studio-stream-manager-parity-seed', { clear: true })
    await cmd('studio-chat-seed', { clear: true })
    await waitFor(
      (t) => treeHasText(t, 'Start a livestream to see chat here.'),
      'P965 off-air empty state'
    )
    await cmd('studio-stream-manager-parity-seed', {
      dashboard: { session: 'live', startedAt: '2026-11-30T12:00:00Z', alerts: [] },
      chat: {
        sessionId: 'sm-empty-no-chat',
        providers: [],
        messages: [],
        updatedAt: '2026-11-30T12:00:00Z'
      }
    })
    await waitFor(
      (t) => treeHasText(t, 'No destination on this livestream has chat.'),
      'P965 live no-chat empty state'
    )
    await cmd('studio-stream-manager-parity-seed', {
      dashboard: { session: 'live', startedAt: '2026-11-30T12:00:00Z', alerts: [] },
      chat: {
        sessionId: 'sm-empty-conn',
        providers: [
          {
            id: 'youtube:main',
            platform: 'youtube',
            accountLabel: 'OrcDevYT',
            state: 'connected',
            read: 'ready',
            write: 'ready',
            message: ''
          }
        ],
        messages: [],
        updatedAt: '2026-11-30T12:00:00Z'
      }
    })
    await waitFor(
      (t) =>
        treeHasText(t, 'Chat is connected. New messages appear here.') &&
        treeHasText(t, 'YouTube · Connected'),
      'P965 live connected empty state + destination badge'
    )
    await cmd('studio-stream-manager-parity-seed', {
      dashboard: { session: 'live', startedAt: '2026-11-30T12:00:00Z', alerts: [] },
      chat: {
        sessionId: 'sm-empty-fail',
        providers: [
          {
            id: 'twitch:main',
            platform: 'twitch',
            state: 'failed',
            read: 'failed',
            write: 'failed',
            message: 'Twitch chat disconnected.'
          }
        ],
        messages: [],
        updatedAt: '2026-11-30T12:00:00Z'
      }
    })
    await waitFor(
      (t) => treeHasText(t, 'Twitch chat disconnected.'),
      'P965 live provider notice empty state'
    )
    record(
      'P965 empty chat states + destination badges',
      true,
      'Off-air, no-chat, connected+badges, and provider-notice states verified'
    )
  }

  // 13. P945: History chip in stats bar + hides Chat on stream / composer / sign-in + Back to live
  {
    await cmd('comments-window-push-snapshot', {
      mode: {
        kind: 'history',
        sessionId: 'hist-99',
        title: 'Release Stream #99',
        startedAt: '2026-11-29T18:00:00Z'
      },
      snapshot: {
        sessionId: 'hist-99',
        providers: [],
        messages: [SAMPLE_MESSAGES[0]],
        unreadCount: 0,
        updatedAt: '2026-11-29T19:00:00Z'
      }
    })
    const { tree: histTree } = await waitFor(
      (t) => treeHasText(t, 'History') && findNode(t, (n) => n.label === 'Back to live'),
      'P945 History chip and Back to live button'
    )
    assert(
      !findNode(histTree, (n) => n.label === 'Chat on stream'),
      'Chat on stream switch must hide in History'
    )
    assert(
      !findNode(histTree, (n) => n.label === 'Message or local command'),
      'Composer must hide in History'
    )
    await clickCenter(findNode(histTree, (n) => n.label === 'Back to live'))
    await waitFor(
      (t) => !findNode(t, (n) => n.label === 'Back to live'),
      'P945 Back to live exited History'
    )
    record(
      'P945 History chip + History gating + Back to live',
      true,
      'History chip shown, live-only controls hidden, Back to live restored live view'
    )
  }

  console.log(`\nALL ${results.length}/${results.length} CHECKS PASSED`)
  if (values.out) {
    mkdirSync(dirname(resolve(values.out)), { recursive: true })
    writeFileSync(
      resolve(values.out),
      JSON.stringify({ ok: true, passed: results.length, total: results.length, results }, null, 2)
    )
  }
} finally {
  if (conn) {
    try {
      await requestSmokeCommand(conn, 'os-integration-parity-seed', {
        interceptUrls: false
      })
    } catch {}
    try {
      await requestSmokeCommand(conn, 'studio-cohost-parity-seed', {
        clear: true
      })
    } catch {}
    try {
      await requestSmokeCommand(conn, 'studio-stream-manager-parity-seed', {
        clear: true
      })
    } catch {}
    try {
      await requestSmokeCommand(conn, 'comments-window-close', {})
    } catch {}
  }
  await stopApp(app)
  if (savedClipboard !== null) {
    writeClipboard(savedClipboard)
  }
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  lock.release()
}
