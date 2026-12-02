#!/usr/bin/env node
// Interactive end-to-end parity smoke for the final 2 Stream Manager macOS rows:
// - P1004: Dialog "Let {name} post as you?" ("Not now" / "Allow" / Escape)
// - P1021: Narrow (<640 px) More menu "Show or hide stats" submenu + Reset stats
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
const nodeText = (n) =>
  [n.text, n.label, n.value].filter((v) => typeof v === 'string' && v.length > 0).join(' ')
const allTexts = (tree) =>
  collectNodes(tree.root ?? tree, () => true)
    .map(nodeText)
    .filter(Boolean)

const results = []
const record = (name, ok, detail) => {
  results.push({ name, ok, detail })
  console.log(`[${ok ? 'PASS' : 'FAIL'}] ${name}: ${detail}`)
}

const lock = await requireAppRunLock({
  lane: 'smoke-sm-p1004-p1021-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'unknown'} pid ${owner?.pid ?? '?'})`)
})
const stateDir = mkdtempSync(join(tmpdir(), 'videorc-sm-p1004-p1021-smoke-'))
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

const clickNode = async (node) => {
  assert(node?.id || node?.bounds, `Expected id or bounds on ${JSON.stringify(node?.label)}`)
  if (node.id) {
    await cmd('ui-click', { window: 'stream-manager', id: node.id })
  } else {
    const x = Math.round(node.bounds.x + node.bounds.width / 2)
    const y = Math.round(node.bounds.y + node.bounds.height / 2)
    await cmd('ui-click', { window: 'stream-manager', x, y })
  }
}

const pressKey = async (key, modifiers = []) =>
  cmd('ui-key', { window: 'stream-manager', key, modifiers })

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

  // Open Stream Manager at Wide for P1004 posting-consent dialog test
  await cmd('comments-window-open')
  await sleep(600)
  await cmd('comments-window-set-bounds', { x: 80, y: 80, width: 1120, height: 720 })
  await sleep(400)

  await cmd('studio-cohost-parity-seed', {
    premium: true,
    onAir: true,
    aiConsent: true,
    postingConsent: false,
    listenPromptDismissed: true,
    resetCalls: true,
    settings: {
      enabled: true,
      sensitivity: 'balanced',
      listen: false,
      persona: { id: 'grum-1', name: 'Grum' },
      autoChat: {
        talk: 'bubble',
        answers: { enabled: true },
        banter: { enabled: true },
        greetings: { enabled: true, ai: true }
      }
    }
  })
  await sleep(450)

  // 1. P1004: Open "Let Grum post as you?", Escape cancels, "Not now" cancels, "Allow" persists & switches to Suggest
  {
    const t0 = await smTree()
    const sidekickTab = findNode(t0, (n) => n.role === 'tab' && n.label === 'Sidekick')
    assert(sidekickTab, 'Expected Sidekick tab')
    await clickNode(sidekickTab)
    const { hit: suggestBtn } = await waitFor(
      (t) => findNode(t, (n) => n.label === 'Suggest'),
      'P1004 Suggest segment'
    )
    await clickNode(suggestBtn)
    await waitFor(
      (t) =>
        findNode(t, (n) => n.role === 'dialog' && n.label === 'Let Grum post as you?') &&
        findNode(t, (n) => n.role === 'button' && n.label === 'Not now') &&
        findNode(t, (n) => n.role === 'button' && n.label === 'Allow'),
      'P1004 posting consent dialog open'
    )
    // Escape dismisses without calling cohost.settings.set
    await pressKey('Escape')
    await waitFor(
      (t) => !findNode(t, (n) => n.role === 'dialog' && n.label === 'Let Grum post as you?'),
      'P1004 dialog closed by Escape'
    )
    const callsAfterEsc = (await cmd('studio-cohost-parity-calls')).calls ?? []
    assert.equal(
      callsAfterEsc.filter((c) => c.method === 'cohost.settings.set').length,
      0,
      `Escape must not call cohost.settings.set, got ${JSON.stringify(callsAfterEsc)}`
    )

    // Reopen and click "Not now" inside the dialog -> closes without calling cohost.settings.set
    const t1 = await smTree()
    await clickNode(findNode(t1, (n) => n.label === 'Suggest'))
    const { hit: notNow } = await waitFor((t) => {
      const dlg = findNode(t, (n) => n.role === 'dialog' && n.label === 'Let Grum post as you?')
      return dlg && findNode(dlg, (n) => n.role === 'button' && n.label === 'Not now')
    }, 'P1004 Not now button inside dialog')
    await clickNode(notNow)
    await waitFor(
      (t) => !findNode(t, (n) => n.role === 'dialog' && n.label === 'Let Grum post as you?'),
      'P1004 dialog closed by Not now'
    )
    const callsAfterNotNow = (await cmd('studio-cohost-parity-calls')).calls ?? []
    assert.equal(
      callsAfterNotNow.filter((c) => c.method === 'cohost.settings.set').length,
      0,
      `Not now must not call cohost.settings.set, got ${JSON.stringify(callsAfterNotNow)}`
    )

    // Reopen and click "Allow" inside the dialog -> closes and calls cohost.settings.set { autoChat: { talk: "suggest" } }
    const t2 = await smTree()
    await clickNode(findNode(t2, (n) => n.label === 'Suggest'))
    const { hit: allow } = await waitFor((t) => {
      const dlg = findNode(t, (n) => n.role === 'dialog' && n.label === 'Let Grum post as you?')
      return dlg && findNode(dlg, (n) => n.role === 'button' && n.label === 'Allow')
    }, 'P1004 Allow button inside dialog')
    await clickNode(allow)
    await waitFor(
      (t) => !findNode(t, (n) => n.role === 'dialog' && n.label === 'Let Grum post as you?'),
      'P1004 dialog closed by Allow'
    )
    await sleep(350)
    const callsAfterAllow = (await cmd('studio-cohost-parity-calls')).calls ?? []
    const talkCall = callsAfterAllow.find(
      (c) => c.method === 'cohost.settings.set' && c.params?.autoChat?.talk === 'suggest'
    )
    assert(
      talkCall,
      `Allow must call cohost.settings.set autoChat.talk=suggest, got ${JSON.stringify(callsAfterAllow)}`
    )
    record(
      'P1004 posting consent dialog',
      true,
      'Let Grum post as you? verified for Escape, Not now (no write), and Allow (cohost.settings.set talk=suggest)'
    )
  }

  // 2. P1021: Narrow More menu -> "Show or hide stats" submenu hides & restores Chat pace stat cell
  {
    await cmd('comments-window-set-bounds', { x: 80, y: 80, width: 520, height: 720 })
    await sleep(450)
    const tNarrow = await smTree()
    assert(
      findNode(tNarrow, (n) => typeof n.label === 'string' && n.label.startsWith('Chat pace:')),
      'Expected Chat pace stat cell visible before hiding'
    )
    const moreBtn = findNode(
      tNarrow,
      (n) => n.role === 'button' && n.label === 'More Stream Manager actions'
    )
    assert(moreBtn, 'Expected Narrow More Stream Manager actions trigger')
    await clickNode(moreBtn)
    const { hit: statsSub } = await waitFor(
      (t) => findNode(t, (n) => n.role === 'menu-item' && n.label === 'Show or hide stats'),
      'P1021 Show or hide stats submenu trigger'
    )
    await clickNode(statsSub)
    const { hit: chatPaceItem } = await waitFor(
      (t) => findNode(t, (n) => n.role === 'menu-item-check-box' && n.label === 'Chat pace'),
      'P1021 Chat pace checkbox inside Show or hide stats submenu'
    )
    // Verify all 4 toggleable stats + Reset stats exist
    const tSub = await smTree()
    for (const label of ['Followers', 'Subs and members', 'Tips', 'Chat pace']) {
      assert(
        findNode(tSub, (n) => n.role === 'menu-item-check-box' && n.label === label),
        `Expected "${label}" checkbox in Show or hide stats submenu`
      )
    }
    assert(
      findNode(tSub, (n) => n.role === 'menu-item' && n.label === 'Reset stats'),
      'Expected Reset stats item in Show or hide stats submenu'
    )
    await clickNode(chatPaceItem)
    await pressKey('Escape')
    await waitFor(
      (t) => !findNode(t, (n) => typeof n.label === 'string' && n.label.startsWith('Chat pace:')),
      'P1021 Chat pace cell hidden in stats bar'
    )

    // Reopen More -> Show or hide stats -> click Reset stats -> Chat pace restored!
    const tHidden = await smTree()
    await clickNode(
      findNode(tHidden, (n) => n.role === 'button' && n.label === 'More Stream Manager actions')
    )
    const { hit: statsSub2 } = await waitFor(
      (t) => findNode(t, (n) => n.role === 'menu-item' && n.label === 'Show or hide stats'),
      'P1021 Show or hide stats submenu (reopen)'
    )
    await clickNode(statsSub2)
    const { hit: resetItem } = await waitFor(
      (t) => findNode(t, (n) => n.role === 'menu-item' && n.label === 'Reset stats'),
      'P1021 Reset stats item'
    )
    await clickNode(resetItem)
    await waitFor(
      (t) => findNode(t, (n) => typeof n.label === 'string' && n.label.startsWith('Chat pace:')),
      'P1021 Chat pace cell restored by Reset stats'
    )
    record(
      'P1021 Narrow More Show or hide stats submenu',
      true,
      'Unchecking Chat pace hid the stat cell; Reset stats restored it'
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
      await requestSmokeCommand(conn, 'studio-cohost-parity-seed', { clear: true })
    } catch {}
    try {
      await requestSmokeCommand(conn, 'comments-window-close', {})
    } catch {}
  }
  await stopApp(app)
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  lock.release()
}
