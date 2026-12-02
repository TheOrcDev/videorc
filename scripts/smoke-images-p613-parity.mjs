#!/usr/bin/env node
// Interactive end-to-end parity proof for P613:
// - Images -> Banners real pointer drag-reorder (`ui-drag`)
// - Keyboard Alt+Left / Alt+Right reorder coexistence
// - Inline row rename: Escape cancels without mutating, whitespace rejected,
//   Enter commits trimmed name and persists to backend `banners.list`.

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
import { baselineFixtureBytes } from './lib/rust-ui-baseline-profile.mjs'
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

function collectNodes(node, pred, out = []) {
  if (!node || typeof node !== 'object') return out
  if (pred(node)) out.push(node)
  for (const child of node.children ?? []) collectNodes(child, pred, out)
  return out
}

const buildDir = realpathSync(resolve(values.build ?? join(repo, 'target', 'debug')))
const scratch = mkdtempSync(join(tmpdir(), 'images-p613-bin-'))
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
const stateDir = mkdtempSync(join(tmpdir(), 'images-p613-state-'))
const profileDir = join(stateDir, 'profile')
const shotsDir = join(stateDir, 'shots')
const fixturesDir = join(stateDir, 'fixtures')
mkdirSync(profileDir, { recursive: true })
mkdirSync(shotsDir, { recursive: true })
mkdirSync(fixturesDir, { recursive: true })

const bytes = baselineFixtureBytes()
const pngFiles = ['alpha-banner.png', 'beta-banner.png', 'gamma-banner.png'].map((name, i) => {
  const path = join(fixturesDir, name)
  writeFileSync(path, i % 2 === 0 ? bytes['banner-lower-third.png'] : bytes['banner-logo.png'])
  return path
})

const lock = await requireAppRunLock({
  lane: 'smoke-images-p613-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'unknown'} pid ${owner?.pid ?? '?'})`)
})

let app = null
let backend = null
const results = []
const record = (name, detail) => {
  results.push({ row: 'P613', name, ok: true, detail })
  console.log(`PASS [P613] ${name}: ${detail}`)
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
  backend = await connectBackend(app.connections['backend-ready'], 30_000)
  const rpc = (method, params = {}) => backendRequest(backend, 15_000, method, params)

  await smoke('studio-put-setting', { key: 'onboardingCompletedVersion', value: 'creator-ux-v1' })
  await smoke('resize-window', { width: 1280, height: 800 })
  await smoke('raise-window', { role: 'main', level: 'floating', focus: false }).catch(() => {})
  await sleep(500)

  // Import 3 real banners through the backend
  for (const filePath of pngFiles) {
    const auth = await smoke('authorize-smoke-resource', { path: filePath, kind: 'input-file' })
    await rpc('banners.importImage', { sourceCapability: auth.capabilityId })
  }

  const listBannerNames = async () => {
    const res = await rpc('banners.list', {})
    const arr = Array.isArray(res) ? res : (res?.banners ?? [])
    return arr.map((b) => b.name)
  }

  const initialNames = await listBannerNames()
  assert.deepEqual(initialNames, ['alpha-banner', 'beta-banner', 'gamma-banner'])

  const getTree = async () => {
    for (let i = 0; i < 10; i++) {
      try {
        return await smoke('ui-tree', { depth: 40 })
      } catch {
        await sleep(300)
      }
    }
    return smoke('ui-tree', { depth: 40 })
  }

  // Open Images page and scroll Banners into view
  await smoke('open-tab', { tab: 'assets' })
  await sleep(500)
  await getTree()
  await smoke('ui-scroll', { dy: 450 })
  await sleep(350)

  const bannerRows = async () => {
    const tree = await getTree()
    return collectNodes(
      tree.root ?? tree,
      (n) => n.role === 'list-item' && typeof n.id === 'string' && n.id.startsWith('banner-host-')
    )
  }

  let rows = await bannerRows()
  assert.deepEqual(
    rows.map((r) => r.label),
    ['alpha-banner', 'beta-banner', 'gamma-banner'],
    `Expected 3 banner list-items; got ${JSON.stringify(rows.map((r) => ({ id: r.id, label: r.label })))}`
  )

  // 1. Real pointer drag-reorder: drag first banner (alpha-banner) onto third banner (gamma-banner)
  const fromBounds = rows[0].bounds
  const toBounds = rows[2].bounds
  assert.ok(fromBounds && toBounds, 'Expected bounds on banner list items')
  await smoke('ui-drag', {
    fromX: Math.round(fromBounds.x + fromBounds.width * 0.25),
    fromY: Math.round(fromBounds.y + fromBounds.height * 0.5),
    toX: Math.round(toBounds.x + toBounds.width * 0.25),
    toY: Math.round(toBounds.y + toBounds.height * 0.5),
    steps: 12
  })
  await sleep(450)
  let afterDrag = await listBannerNames()
  for (let i = 0; i < 10 && afterDrag[0] === 'alpha-banner'; i++) {
    await sleep(150)
    afterDrag = await listBannerNames()
  }
  assert.deepEqual(afterDrag, ['beta-banner', 'gamma-banner', 'alpha-banner'])
  rows = await bannerRows()
  assert.deepEqual(
    rows.map((r) => r.label),
    ['beta-banner', 'gamma-banner', 'alpha-banner']
  )
  record(
    'Pointer drag-reorder',
    'dragged alpha-banner onto gamma-banner -> [beta-banner, gamma-banner, alpha-banner]'
  )

  // 2. Keyboard Alt+Left / Alt+Right reorder coexistence
  await smoke('ui-focus', { role: 'list-item', label: 'gamma-banner' })
  await sleep(200)
  await smoke('ui-key', { key: 'ArrowLeft', modifiers: ['Alt'] })
  await sleep(400)
  assert.deepEqual(await listBannerNames(), ['gamma-banner', 'beta-banner', 'alpha-banner'])
  await smoke('ui-focus', { role: 'list-item', label: 'gamma-banner' })
  await sleep(200)
  await smoke('ui-key', { key: 'ArrowRight', modifiers: ['Alt'] })
  await sleep(400)
  assert.deepEqual(await listBannerNames(), ['beta-banner', 'gamma-banner', 'alpha-banner'])
  record(
    'Keyboard Alt+Left / Alt+Right reorder',
    'moved gamma-banner earlier then later with Alt+Arrow keys'
  )

  // 3. Inline row rename: Escape cancels without mutating, kebab hidden while renaming
  await smoke('ui-click', { role: 'button', label: 'Actions for beta-banner' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Rename…' })
  await sleep(300)
  let tree = await getTree()
  const renameInput = findNode(
    tree.root ?? tree,
    (n) => n.role === 'text-input' && n.label === 'Rename beta-banner'
  )
  assert.ok(renameInput, 'Expected inline Rename text-input inside row')
  assert.equal(
    findNode(
      tree.root ?? tree,
      (n) => n.role === 'button' && n.label === 'Actions for beta-banner'
    ),
    null,
    'Kebab menu must hide while row is renaming'
  )
  await smoke('ui-type', {
    role: 'text-input',
    label: 'Rename beta-banner',
    text: 'Should Not Save',
    clear: true
  })
  await sleep(150)
  await smoke('ui-key', { key: 'Escape' })
  await sleep(300)
  assert.deepEqual(await listBannerNames(), ['beta-banner', 'gamma-banner', 'alpha-banner'])
  record(
    'Inline rename Escape cancel',
    'Escape discarded draft and restored row without mutating backend'
  )

  // 4. Inline row rename: whitespace-only rejected, Enter commits trimmed valid name
  await smoke('ui-click', { role: 'button', label: 'Actions for beta-banner' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Rename…' })
  await sleep(300)
  await smoke('ui-type', {
    role: 'text-input',
    label: 'Rename beta-banner',
    text: '   ',
    clear: true
  })
  await sleep(150)
  await smoke('ui-key', { key: 'Enter' })
  await sleep(300)
  assert.deepEqual(await listBannerNames(), ['beta-banner', 'gamma-banner', 'alpha-banner'])

  await smoke('ui-click', { role: 'button', label: 'Actions for beta-banner' })
  await sleep(250)
  await smoke('ui-click', { role: 'menu-item', label: 'Rename…' })
  await sleep(300)
  await smoke('ui-type', {
    role: 'text-input',
    label: 'Rename beta-banner',
    text: '  Sponsor Lower Third  ',
    clear: true
  })
  await sleep(150)
  await smoke('ui-key', { key: 'Enter' })
  await sleep(450)
  let finalNames = await listBannerNames()
  for (let i = 0; i < 10 && finalNames[0] !== 'Sponsor Lower Third'; i++) {
    await sleep(150)
    finalNames = await listBannerNames()
  }
  assert.deepEqual(finalNames, ['Sponsor Lower Third', 'gamma-banner', 'alpha-banner'])
  rows = await bannerRows()
  assert.deepEqual(
    rows.map((r) => r.label),
    ['Sponsor Lower Third', 'gamma-banner', 'alpha-banner']
  )
  record(
    'Inline rename Enter commit + validation',
    'rejected whitespace-only; committed trimmed "Sponsor Lower Third" to backend'
  )

  if (values.out) {
    mkdirSync(values.out, { recursive: true })
    writeFileSync(
      join(values.out, 'interactive-checks.json'),
      JSON.stringify({ passed: results.length, total: results.length, checks: results }, null, 2)
    )
  }
  console.log(`\nIMAGES P613 INTERACTIVE SMOKE COMPLETE: ${results.length}/${results.length} PASS!`)
} finally {
  if (backend) {
    try {
      backend.close()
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
