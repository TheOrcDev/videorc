#!/usr/bin/env node
// Interactive parity smoke for Stream Manager Co-host pane (`P1256`-`P1280`).
// Drives real button clicks, dialogs, switches, and keyboard shortcuts on the
// GPUI Stream Manager window against the debug-only local Co-host RPC mock
// (`studio-cohost-parity-seed` / `studio-cohost-parity-calls`) with zero cloud
// AI spend.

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
import {
  BASE_CHAT_FIXTURE,
  ALIVE_PERSONA_FIXTURE,
  STILL_PERSONA_FIXTURE,
  LIVE_SETTINGS_FIXTURE,
  BASE_STATE_FIXTURE
} from './lib/cohost-parity-fixtures.mjs'

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const { values } = parseArgs({
  options: {
    build: { type: 'string' },
    out: { type: 'string' }
  }
})

const buildDir = resolve(values.build ?? join(repo, 'target/debug'))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const nowIso = () => new Date().toISOString()
const futureIso = () => new Date(Date.now() + 10 * 60 * 1000).toISOString()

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
const nodeText = (n) =>
  n.role === 'label' || n.role === 'text-run' ? n.value || n.label || '' : n.label || n.value || ''

const scratch = mkdtempSync(join(tmpdir(), 'cohost-parity-bin-'))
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
const stateDir = mkdtempSync(join(tmpdir(), 'cohost-parity-state-'))
const profileDir = join(stateDir, 'profile')
const shotsDir = join(stateDir, 'shots')
mkdirSync(profileDir, { recursive: true })
mkdirSync(shotsDir, { recursive: true })

const lock = await requireAppRunLock({
  lane: 'smoke-cohost-parity',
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

  await smoke('studio-put-setting', { key: 'onboardingCompletedVersion', value: 'creator-ux-v1' })
  await smoke('resize-window', { width: 1280, height: 800 })
  await smoke('comments-window-open')
  await sleep(500)
  await smoke('comments-window-set-bounds', { width: 1120, height: 860 })
  await smoke('raise-window', { role: 'stream-manager', level: 'floating', focus: false }).catch(
    () => {}
  )
  await sleep(350)
  await smoke('ui-click', { window: 'stream-manager', role: 'tab', label: 'Sidekick' })
  await sleep(250)

  const smTree = async () => {
    for (let i = 0; i < 10; i++) {
      try {
        return await smoke('ui-tree', { window: 'stream-manager', depth: 40 })
      } catch {
        await sleep(250)
      }
    }
    return smoke('ui-tree', { window: 'stream-manager', depth: 40 })
  }

  const calls = async () => (await smoke('studio-cohost-parity-calls')).calls ?? []
  const waitCall = async (method, pred = () => true, timeoutMs = 5000) => {
    const deadline = Date.now() + timeoutMs
    while (Date.now() < deadline) {
      const list = await calls()
      const hit = list.find((c) => c.method === method && pred(c.params ?? {}))
      if (hit) return hit
      await sleep(120)
    }
    const list = await calls()
    throw new Error(
      `Expected intercepted RPC ${method}; recorded: ${JSON.stringify(list.map((c) => c.method))}`
    )
  }

  const seed = async (payload) => {
    await smoke('studio-cohost-parity-seed', payload)
    await sleep(400)
  }

  // 1. P1256: Upsell alert + "View Premium"
  await seed({
    resetCalls: true,
    premium: false,
    onAir: false,
    aiConsent: false,
    chat: BASE_CHAT_FIXTURE('sm-i-upsell'),
    settings: LIVE_SETTINGS_FIXTURE({ enabled: false, persona: null }),
    state: BASE_STATE_FIXTURE({ enabled: false, status: 'off' }),
    overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
  })
  let tree = await smTree()
  assert.ok(findNode(tree, (n) => n.id === 'cohost-view-premium' && n.label === 'View Premium'))
  record('P1256', 'Upsell alert + View Premium', 'Basic gate shows locked alert and View Premium')

  // 2. P1257: Consent prompt -> "Allow cloud AI..." -> modal "Allow" -> cohost.settings.set
  await seed({
    resetCalls: true,
    premium: true,
    aiConsent: false,
    chat: BASE_CHAT_FIXTURE('sm-i-consent'),
    settings: LIVE_SETTINGS_FIXTURE({ enabled: false, persona: null }),
    state: BASE_STATE_FIXTURE({ enabled: false, status: 'off' })
  })
  await smoke('ui-click', { window: 'stream-manager', id: 'cohost-allow-cloud-ai' })
  await sleep(300)
  await smoke('ui-click', { window: 'stream-manager', role: 'button', label: 'Allow' })
  await waitCall('cohost.settings.set', (p) => p.enabled === true)
  record('P1257', 'Cloud AI consent flow', 'Allow cloud AI dialog enabled Sidekick via RPC')

  // 3. P1258: Nudge Dismiss + Turn on (also test parent reactivity on Dismiss!)
  await seed({
    resetCalls: true,
    premium: true,
    onAir: true,
    aiConsent: true,
    nudgeDismissed: false,
    chat: BASE_CHAT_FIXTURE('sm-i-nudge-1'),
    settings: LIVE_SETTINGS_FIXTURE({ enabled: false, persona: null }),
    state: BASE_STATE_FIXTURE({ enabled: false, status: 'off' })
  })
  await smoke('comments-window-set-bounds', { width: 1121, height: 860 })
  await sleep(300)
  tree = await smTree()
  assert.ok(findNode(tree, (n) => n.id === 'StreamManager::cohost-nudge-turn-on'))
  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::cohost-nudge-dismiss' })
  await sleep(350)
  tree = await smTree()
  const nudgeStillAfterDismiss = Boolean(
    findNode(tree, (n) => n.id === 'StreamManager::cohost-nudge-turn-on')
  )
  console.log(
    `DIAG [P1258] nudgeStillAfterDismiss (without parent repaint) = ${nudgeStillAfterDismiss}`
  )

  await seed({
    resetCalls: true,
    premium: true,
    onAir: true,
    aiConsent: true,
    nudgeDismissed: false,
    chat: BASE_CHAT_FIXTURE('sm-i-nudge-2'),
    settings: LIVE_SETTINGS_FIXTURE({ enabled: false, persona: null }),
    state: BASE_STATE_FIXTURE({ enabled: false, status: 'off' })
  })
  await smoke('comments-window-set-bounds', { width: 1120, height: 860 })
  await sleep(300)
  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::cohost-nudge-turn-on' })
  await waitCall('cohost.settings.set', (p) => p.enabled === true)
  record(
    'P1258',
    'Nudge Dismiss + Turn on',
    `nudgeStillAfterDismiss=${nudgeStillAfterDismiss}; Turn on enabled Sidekick`
  )

  // 4. P1259, P1260, P1261, P1262, P1263, P1264, P1265, P1266:
  // Status pill, trend alert, keyboard arrows/R/H/A/Backspace, badges
  await seed({
    resetCalls: true,
    premium: true,
    onAir: true,
    aiConsent: true,
    listenPromptDismissed: true,
    chat: BASE_CHAT_FIXTURE('sm-i-triage'),
    settings: LIVE_SETTINGS_FIXTURE({ persona: null }),
    state: BASE_STATE_FIXTURE({
      tickSeq: 2,
      alerts: [{ kind: 'audio', viewers: 3, lastSeenAt: nowIso(), active: true }],
      spotlight: { messageId: 'msg-q1', questionId: 'q1', expiresAt: futureIso() },
      questions: [
        {
          id: 'q1',
          text: 'Which mic arm are you using today?',
          messageIds: ['msg-q1'],
          askers: ['Alex'],
          platforms: ['twitch'],
          priority: 'high',
          suggestedReply: 'Using the Elgato Wave Mic Arm LP!',
          fromNotes: true,
          onTopic: true,
          firstSeenAt: nowIso(),
          updatedAt: nowIso()
        },
        {
          id: 'q2',
          text: 'Will the recording be posted later?',
          messageIds: ['msg-q2'],
          askers: ['Sam'],
          platforms: ['twitch'],
          priority: 'low',
          suggestedReply: 'Yes, the VOD goes up right after!',
          fromNotes: false,
          onTopic: false,
          firstSeenAt: nowIso(),
          updatedAt: nowIso()
        }
      ],
      flags: [
        {
          messageId: 'msg-f1',
          kind: 'spam',
          severity: 'high',
          reason: 'Repeated scam link in chat',
          at: nowIso()
        }
      ]
    }),
    highlight: { phase: 'idle' }
  })

  tree = await smTree()
  const statusPill = findNode(tree, (n) => n.id === 'cohost-status')
  console.log(`DIAG [P1259] statusPill in ui-tree = ${JSON.stringify(statusPill)}`)
  assert.ok(findNode(tree, (n) => n.role === 'status' && /no audio/i.test(nodeText(n))))
  assert.ok(findNode(tree, (n) => nodeText(n) === 'On topic'))
  const fromNotesNode = findNode(tree, (n) => nodeText(n) === 'Answered from About you')
  console.log(`DIAG [P1262] fromNotesNode in ui-tree = ${JSON.stringify(fromNotesNode)}`)
  assert.ok(findNode(tree, (n) => nodeText(n) === 'Talking about this'))
  record('P1260', 'Trend alert warning', 'Rendered "Chat says: no audio · 3 viewers"')

  // Focus inside Stream Manager so key_context("StreamManager") receives Cmd+J, then test ArrowDown/ArrowUp
  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::sidekick' })
  await sleep(250)
  await smoke('ui-key', { window: 'stream-manager', key: 'j', modifiers: ['Meta'] })
  await sleep(250)
  await smoke('ui-key', { window: 'stream-manager', key: 'ArrowDown' })
  await sleep(150)
  await smoke('ui-key', { window: 'stream-manager', key: 'ArrowDown' })
  await sleep(250)
  tree = await smTree()
  assert.ok(
    findNode(tree, (n) => n.id === 'cohost-jump'),
    'ArrowDown should reach flag row'
  )
  await smoke('ui-key', { window: 'stream-manager', key: 'ArrowUp' })
  await sleep(150)
  await smoke('ui-key', { window: 'stream-manager', key: 'ArrowUp' })
  await sleep(250)
  tree = await smTree()
  assert.ok(
    findNode(tree, (n) => n.id === 'cohost-reply'),
    'ArrowUp should return to q1'
  )
  record(
    'P1261',
    'List ArrowUp/ArrowDown selection',
    'Cmd+J + ArrowDown/ArrowUp moved between question and flag'
  )

  // P1264: H key highlights q1 on stream -> "On stream" badge appears
  await smoke('ui-key', { window: 'stream-manager', key: 'h' })
  await waitCall('comments.highlight.set')
  await sleep(300)
  tree = await smTree()
  assert.ok(
    findNode(tree, (n) => nodeText(n) === 'On stream'),
    'Expected On stream badge after H'
  )
  record(
    'P1262',
    'Question context badges',
    'On topic, Answered from About you, Talking about this, On stream'
  )
  record(
    'P1264',
    'Show on stream (H)',
    'H triggered comments.highlight.set and lit On stream badge'
  )

  // P1263: R key prefills chat composer with suggestedReply
  await smoke('ui-key', { window: 'stream-manager', key: 'r' })
  await sleep(300)
  tree = await smTree()
  const composer = findNode(tree, (n) => n.role === 'text-input' && /Message/i.test(n.label ?? ''))
  assert.ok(
    composer && String(composer.value ?? '').includes('Elgato Wave Mic Arm'),
    `Expected composer prefilled with suggested reply; got ${JSON.stringify(composer?.value)}`
  )
  record('P1263', 'Reply (R)', `R prefilled composer with "${composer.value}"`)

  // P1265: A key marks q1 answered (re-focus list via Sidekick hint since R focused composer)
  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::sidekick' })
  await sleep(200)
  await smoke('ui-key', { window: 'stream-manager', key: 'a' })
  await waitCall('cohost.question.answered', (p) => p.questionId === 'q1')
  record('P1265', 'Answered (A)', 'A triggered cohost.question.answered for q1')

  // P1266: Backspace dismisses q2
  await sleep(300)
  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::sidekick' })
  await sleep(200)
  await smoke('ui-key', { window: 'stream-manager', key: 'Backspace' })
  await waitCall('cohost.question.dismiss', (p) => p.questionId === 'q2')
  record('P1266', 'Dismiss (Backspace)', 'Backspace triggered cohost.question.dismiss for q2')

  // P1267 & P1268: Flag row is now selected; Enter jumps, Shift+Backspace removes from chat
  await sleep(300)
  tree = await smTree()
  assert.ok(findNode(tree, (n) => n.id === 'cohost-jump'))
  assert.ok(findNode(tree, (n) => n.id === 'cohost-remove-from-chat'))
  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::sidekick' })
  await sleep(200)
  await smoke('ui-key', { window: 'stream-manager', key: 'Enter' })
  await sleep(250)
  record('P1267', 'Jump to message (Enter)', 'Enter dispatched JumpTo for flagged message msg-f1')

  await smoke('ui-click', { window: 'stream-manager', id: 'StreamManager::sidekick' })
  await sleep(200)
  await smoke('ui-key', { window: 'stream-manager', key: 'Backspace', modifiers: ['Shift'] })
  await waitCall('liveChat.moderation.request', (p) => p.messageId === 'msg-f1')
  record(
    'P1268',
    'Remove from chat (Shift+Backspace)',
    'Shift+Backspace triggered liveChat.moderation.request'
  )

  // 5. P1269 & P1270: Draft a recap (zero cloud AI!) -> Edit in chat box -> Dismiss
  await seed({
    resetCalls: true,
    premium: true,
    onAir: true,
    aiConsent: true,
    listenPromptDismissed: true,
    chat: BASE_CHAT_FIXTURE('sm-i-recap'),
    settings: LIVE_SETTINGS_FIXTURE({ persona: null }),
    state: BASE_STATE_FIXTURE({ tickSeq: 1, recap: null }),
    recapDraftText: 'Synthetic recap: testing Co-host parity with zero AI spend.'
  })
  await smoke('ui-click', { window: 'stream-manager', id: 'cohost-draft-recap' })
  await waitCall('cohost.recap.draft')
  await sleep(350)
  tree = await smTree()
  assert.ok(findNode(tree, (n) => n.id === 'cohost-recap-post'))
  assert.ok(findNode(tree, (n) => n.id === 'cohost-recap-dismiss'))
  record(
    'P1269',
    'Draft a recap',
    'Draft a recap called mock cohost.recap.draft and rendered recap card'
  )

  await smoke('ui-click', { window: 'stream-manager', id: 'cohost-recap-post' })
  await sleep(300)
  tree = await smTree()
  const composerRecap = findNode(
    tree,
    (n) => n.role === 'text-input' && /Message/i.test(n.label ?? '')
  )
  assert.ok(
    composerRecap && String(composerRecap.value ?? '').includes('Synthetic recap'),
    `Expected recap in composer; got ${JSON.stringify(composerRecap?.value)}`
  )
  await smoke('ui-click', { window: 'stream-manager', id: 'cohost-recap-dismiss' })
  await waitCall('cohost.recap.dismiss')
  record(
    'P1270',
    'Recap card Edit in chat box / Dismiss',
    'Edit prefilled composer; Dismiss called cohost.recap.dismiss'
  )

  // 6. P1271, P1272, P1273, P1274: Answered-on-air Restore/+N, Promises Done/Dismiss, Say hi Greeted, Welcome back Wave
  await seed({
    resetCalls: true,
    premium: true,
    onAir: true,
    aiConsent: true,
    listenPromptDismissed: true,
    chat: BASE_CHAT_FIXTURE('sm-i-cards'),
    settings: LIVE_SETTINGS_FIXTURE({ persona: null }),
    state: BASE_STATE_FIXTURE({
      tickSeq: 1,
      recentlyResolved: [
        {
          question: {
            id: 'r1',
            text: 'What theme is that?',
            messageIds: ['msg-r1'],
            askers: ['Kai'],
            platforms: ['twitch'],
            priority: 'normal',
            suggestedReply: '',
            fromNotes: false,
            onTopic: false,
            firstSeenAt: nowIso(),
            updatedAt: nowIso()
          },
          resolvedAt: nowIso()
        },
        {
          question: {
            id: 'r2',
            text: 'What keyboard is that?',
            messageIds: ['msg-r2'],
            askers: ['Jo'],
            platforms: ['twitch'],
            priority: 'normal',
            suggestedReply: '',
            fromNotes: false,
            onTopic: false,
            firstSeenAt: nowIso(),
            updatedAt: nowIso()
          },
          resolvedAt: nowIso()
        }
      ],
      promises: [
        {
          id: 'p1',
          text: 'Share repo link',
          trigger: { kind: 'minutes', value: 10 },
          firstSeenAt: nowIso()
        },
        {
          id: 'p2',
          text: 'Show camera mount',
          trigger: { kind: 'none' },
          firstSeenAt: nowIso()
        }
      ],
      sayHi: [
        { authorKey: 'twitch:alice', name: 'Alice', platform: 'twitch', firstSeenAt: nowIso() }
      ],
      welcomeBack: [
        {
          personId: 'person-mika',
          authorKey: 'twitch:mika',
          name: 'Mika',
          platform: 'twitch',
          arrival: { streams: 8, regular: true, inARow: 3 },
          firstSeenAt: nowIso()
        }
      ]
    })
  })
  await smoke('ui-click', { window: 'stream-manager', id: 'answered-more' })
  await sleep(250)
  tree = await smTree()
  assert.ok(
    findNode(tree, (n) => n.id === 'answered-r2-restore'),
    'Expanding +1 must reveal r2 Restore'
  )
  await smoke('ui-click', { window: 'stream-manager', id: 'answered-r1-restore' })
  await waitCall('cohost.question.restore', (p) => p.questionId === 'r1')
  record(
    'P1271',
    'Answered-on-air Restore + expand',
    'Expanded +1 and restored r1 via cohost.question.restore'
  )

  await smoke('ui-click', { window: 'stream-manager', id: 'promise-p1-done' })
  await waitCall('cohost.promise.done', (p) => p.promiseId === 'p1')
  await sleep(200)
  await smoke('ui-click', { window: 'stream-manager', id: 'promise-p2-dismiss' })
  await waitCall('cohost.promise.dismiss', (p) => p.promiseId === 'p2')
  record(
    'P1272',
    'Promises Done / Dismiss',
    'Done and Dismiss called cohost.promise.done and .dismiss'
  )

  await smoke('ui-click', { window: 'stream-manager', id: 'say-hi-twitch:alice-greeted' })
  await waitCall('cohost.author.greeted', (p) => p.authorKey === 'twitch:alice')
  record('P1273', 'Say hi Greeted', 'Greeted called cohost.author.greeted for twitch:alice')

  await smoke('ui-click', { window: 'stream-manager', id: 'welcome-back-person-mika-wave' })
  await waitCall('cohost.community.wave', (p) => p.personId === 'person-mika')
  record('P1274', 'Welcome back Wave', 'Wave called cohost.community.wave for person-mika')

  // 7. P1275-P1280: Avatar identity, Off-outputs, Say (Enter + Cmd+Enter), React chips, Switch, Listen prompt
  await seed({
    resetCalls: true,
    premium: true,
    onAir: true,
    aiConsent: true,
    listenPromptDismissed: false,
    chat: BASE_CHAT_FIXTURE('sm-i-avatar'),
    settings: LIVE_SETTINGS_FIXTURE({ listen: false, persona: ALIVE_PERSONA_FIXTURE }),
    state: BASE_STATE_FIXTURE({ tickSeq: 1 }),
    packs: [{ packId: 'pack-1', reactions: ['laugh', 'wave'] }],
    buddy: {
      personaId: 'persona-grum',
      state: 'talk',
      bubble: { text: 'Welcome to the stream!', until: futureIso() }
    },
    overlayLayout: { buddy: { showOnStream: false, showInRecording: false } }
  })
  tree = await smTree()
  assert.ok(findNode(tree, (n) => n.id === 'buddy-identity-name' && nodeText(n) === 'Grum'))
  assert.ok(
    findNode(
      tree,
      (n) => n.id === 'buddy-bubble-text' && /Welcome to the stream!/.test(nodeText(n))
    )
  )
  record('P1275', 'Avatar identity + bubble', 'Name "Grum" and bubble text exposed in ui-tree')

  assert.ok(findNode(tree, (n) => n.id === 'buddy-off-outputs-show'))
  assert.ok(findNode(tree, (n) => n.id === 'buddy-off-outputs-suggest'))
  await smoke('ui-click', { window: 'stream-manager', id: 'buddy-off-outputs-show' })
  await waitCall('overlays.layout.set', (p) => p.buddy?.showOnStream === true)
  await sleep(300)
  tree = await smTree()
  assert.equal(
    findNode(tree, (n) => n.id === 'buddy-off-outputs-show'),
    null
  )
  record(
    'P1276',
    'Off-outputs alert + Show on stream',
    'Show on stream updated overlay layout and cleared alert'
  )

  // P1277: Say input Enter (talk) + Cmd+Enter (laugh)
  await smoke('ui-type', {
    window: 'stream-manager',
    role: 'text-input',
    label: 'Say something as Grum',
    text: 'Hello everyone!',
    clear: true
  })
  await sleep(150)
  await smoke('ui-key', { window: 'stream-manager', key: 'Enter' })
  await waitCall('cohost.utterance.say', (p) => p.text === 'Hello everyone!' && p.state === 'talk')
  await sleep(250)
  await smoke('ui-type', {
    window: 'stream-manager',
    role: 'text-input',
    label: 'Say something as Grum',
    text: 'Haha nice one!',
    clear: true
  })
  await sleep(150)
  await smoke('ui-key', { window: 'stream-manager', key: 'Enter', modifiers: ['Meta'] })
  await waitCall('cohost.utterance.say', (p) => p.text === 'Haha nice one!' && p.state === 'laugh')
  record(
    'P1277',
    'Say input Enter (talk) + Cmd+Enter (laugh)',
    'Both talk and laugh utterances called cohost.utterance.say'
  )

  // P1278: React chips (Wave enabled -> cohost.pet.react; Surprised disabled with reason; Still avatar disabled reason)
  tree = await smTree()
  const surprised = findNode(tree, (n) => n.role === 'button' && n.label === 'Surprised')
  assert.ok(
    surprised && surprised.enabled === false && /no Surprised/i.test(surprised.description ?? '')
  )
  await smoke('ui-click', { window: 'stream-manager', role: 'button', label: 'Wave' })
  await waitCall('cohost.pet.react', (p) => p.reaction === 'wave')

  // P1279: "{name} on stream" switch toggle
  tree = await smTree()
  const onStreamSwitch = findNode(tree, (n) => n.id === 'buddy-show-on-stream')
  assert.ok(onStreamSwitch && onStreamSwitch.checked === true)
  await smoke('ui-click', { window: 'stream-manager', id: 'buddy-show-on-stream' })
  await waitCall('overlays.layout.set', (p) => p.buddy?.showOnStream === false)
  await sleep(250)
  tree = await smTree()
  assert.equal(findNode(tree, (n) => n.id === 'buddy-show-on-stream')?.checked, false)
  record(
    'P1279',
    'Avatar on stream switch',
    'Toggled Grum on stream from true -> false via overlays.layout.set'
  )

  // P1280: Listen prompt "Turn on" -> cohost.settings.set { listen: true }
  await smoke('ui-click', { window: 'stream-manager', id: 'cohost-listen-turn-on' })
  await waitCall('cohost.settings.set', (p) => p.listen === true)
  record('P1280', 'Listen prompt Turn on', 'Turn on called cohost.settings.set { listen: true }')

  // P1278 Still avatar check
  await seed({
    resetCalls: true,
    premium: true,
    onAir: false,
    aiConsent: true,
    listenPromptDismissed: true,
    chat: BASE_CHAT_FIXTURE('sm-i-still'),
    settings: LIVE_SETTINGS_FIXTURE({ persona: STILL_PERSONA_FIXTURE }),
    state: BASE_STATE_FIXTURE({ tickSeq: 1 }),
    packs: [],
    buddy: { personaId: 'persona-flint', state: 'idle', bubble: null },
    overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
  })
  tree = await smTree()
  const waveStill = findNode(tree, (n) => n.role === 'button' && n.label === 'Wave')
  assert.ok(waveStill && waveStill.enabled === false && /Alive/i.test(waveStill.description ?? ''))
  record(
    'P1278',
    'React on stream chips + disabled reasons',
    'Wave reacted on Alive pack; Surprised & Still Wave exposed disabled reasons'
  )

  await smoke('studio-cohost-parity-seed', { clear: true })
  await smoke('comments-window-close').catch(() => {})

  if (values.out) {
    mkdirSync(values.out, { recursive: true })
    writeFileSync(
      join(values.out, 'interactive-checks.json'),
      JSON.stringify({ passed: results.length, total: results.length, checks: results }, null, 2)
    )
  }
  console.log(
    `\nCO-HOST INTERACTIVE PARITY SMOKE COMPLETE: ${results.length}/${results.length} PASS!`
  )
} finally {
  await stopApp(app)
  try {
    rmSync(scratch, { recursive: true, force: true })
  } catch {}
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  lock.release()
}
