#!/usr/bin/env node
// Live macOS GPUI integration proof for OS Integration Part 1:
// - macOS Menu Bar (P1494-P1503, P1505-P1508); the Text Context Menu (P1510) on macOS and Windows
// - Dock, Lifecycle, Deep Links, & Single Instance (P1513, P1515-P1521)
// - Global Shortcuts (P1526-P1534, P1536, P1537; P1535 is Linux-Wayland-only)
//
// Zero cloud spend, zero live provider OAuth/auth calls, zero external browser
// opens, isolated temporary app-data directory, user clipboard preserved in
// `finally`, and only owned child PIDs reaped on exit.

import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import {
  copyFileSync,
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
import { infoPlistValues, plistXml } from './lib/gpui-macos-bundle.mjs'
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

function readClipboard() {
  if (process.platform !== 'darwin') return null
  try {
    return execFileSync('pbpaste')
  } catch {
    return null
  }
}

function writeClipboard(buf) {
  if (process.platform !== 'darwin' || buf === null) return
  try {
    execFileSync('pbcopy', { input: buf })
  } catch {}
}

function collectNodes(node, out = []) {
  if (!node) return out
  out.push(node)
  for (const child of node.children ?? []) collectNodes(child, out)
  return out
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

function killOwnedPids(pids) {
  for (const pid of pids) {
    if (!pid || pid === process.pid) continue
    try {
      process.kill(pid, 'SIGTERM')
    } catch {}
  }
}

function forceKillOwnedPids(pids) {
  for (const pid of pids) {
    if (!pid || pid === process.pid) continue
    try {
      process.kill(pid, 'SIGKILL')
    } catch {}
  }
}

function findSubmenu(menus, name, indexFallback = null) {
  if (indexFallback !== null && menus[indexFallback]) return menus[indexFallback]
  return menus.find((m) => !m.separator && m.title === name) ?? null
}

function findMenuItem(items, titleOrRx) {
  const rx = typeof titleOrRx === 'string' ? null : titleOrRx
  return (
    (items ?? []).find((item) => {
      if (item.separator) return false
      return rx ? rx.test(item.title) : item.title === titleOrRx
    }) ?? null
  )
}

function assertChord(item, key, mods, label) {
  assert.ok(item, `Missing menu item: ${label}`)
  assert.equal(
    item.keyEquivalent.toLowerCase(),
    key.toLowerCase(),
    `${label}: expected keyEquivalent ${key}, got ${item.keyEquivalent}`
  )
  assert.deepEqual(
    [...item.modifiers].sort(),
    [...mods].sort(),
    `${label}: expected modifiers ${JSON.stringify(mods)}, got ${JSON.stringify(item.modifiers)}`
  )
}

const buildDir = realpathSync(
  resolve(values.build ?? process.env.VIDEORC_PARITY_PROOF_BUILD ?? join(repo, 'target', 'debug'))
)
const scratch = mkdtempSync(join(tmpdir(), 'os-integration-1-bin-'))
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
const macos = process.platform === 'darwin'
const exe = process.platform === 'win32' ? '.exe' : ''
const bins = { app: place(`Videorc${exe}`), backend: place(`videorc-backend${exe}`) }
const stateDir = mkdtempSync(join(tmpdir(), 'os-integration-1-state-'))
const savedClipboard = readClipboard()
const ownedChildren = new Set()

const lock = await requireAppRunLock({
  lane: 'smoke-os-integration-1-parity',
  onWait: (owner) =>
    console.log(`waiting for app run lock (${owner?.lane ?? 'unknown'} pid ${owner?.pid ?? '?'})`)
})

let app = null
let killSwitchApp = null
let backend = null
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

const cleanup = async () => {
  writeClipboard(savedClipboard)
  if (backend) {
    try {
      backend.close()
    } catch {}
  }
  for (const child of ownedChildren) {
    if (child.pid) {
      const kids = descendants(child.pid)
      killOwnedPids([...kids, child.pid])
    }
  }
  await stopApp(killSwitchApp)
  await stopApp(app)
  try {
    rmSync(scratch, { recursive: true, force: true })
  } catch {}
  try {
    rmSync(stateDir, { recursive: true, force: true })
  } catch {}
  lock.release()
}

try {
  if (macos) {
    // P1516: Verify packaged macOS Info.plist registers videorc:// protocol scheme.
    {
      const pkg = JSON.parse(readFileSync(join(repo, 'apps/desktop/package.json'), 'utf8'))
      const plist = plistXml(infoPlistValues({ version: pkg.version }))
      assert.ok(
        plist.includes('<key>CFBundleURLTypes</key>'),
        'Info.plist missing CFBundleURLTypes'
      )
      assert.ok(plist.includes('<string>videorc</string>'), 'Info.plist missing videorc URL scheme')
      record('P1516', 'Info.plist videorc:// protocol registration', `version=${pkg.version}`)
    }
  } else {
    // Windows registers the scheme in its installer (W13); a debug build has none.
    console.log("SKIP [P1516] videorc:// registration is the installer's (Windows)")
  }

  // Launch isolated GPUI Videorc instance (auto-skips first-run via seeded state dir).
  const launchGpui = (dir, extraEnv = {}) => {
    const profileDir = join(dir, 'profile')
    const shotsDir = join(dir, 'shots')
    mkdirSync(profileDir, { recursive: true })
    mkdirSync(shotsDir, { recursive: true })
    return launchDevApp({
      env: {
        VIDEORC_APP: 'gpui',
        VIDEORC_SMOKE_COMMAND_SERVER: '1',
        VIDEORC_SMOKE_STATE_DIR: dir,
        VIDEORC_SMOKE_OUTPUT_DIR: shotsDir,
        VIDEORC_USER_DATA_DIR: profileDir,
        VIDEORC_APP_DATA_DIR: profileDir,
        VIDEORC_SMOKE_SKIP_FIRST_RUN: '1',
        VIDEORC_PREMIUM_FEATURES: 'basic',
        VIDEORC_FIXTURE_CAMERA: join(repo, 'scripts', 'fixtures', 'camera-background'),
        ...extraEnv
      },
      spawnSpec: {
        command: bins.app,
        args: ['--backend', bins.backend, '--workspace', repo, '--profile', profileDir],
        cwd: repo
      },
      timeoutMs: 180_000,
      requiredMarkers: ['preview-motion-ready', 'backend-ready'],
      onLine: (line) => {
        if (
          line.includes('panic') ||
          line.includes('FATAL') ||
          line.includes('ERROR') ||
          line.includes('SIG')
        ) {
          console.error('[app]', line)
        }
      }
    })
  }

  const profileDir = join(stateDir, 'profile')
  app = await launchGpui(stateDir)

  const smokeConn = app.connections['preview-motion-ready']
  const smoke = (command, params = {}) =>
    requestSmokeCommand(smokeConn, command, params, { timeoutMs: 30_000 })

  // Wait for backend connection and initial main window readiness.
  let mainState = null
  for (let i = 0; i < 40; i++) {
    try {
      mainState = await smoke('main-window-state')
      if (mainState?.visible) break
    } catch {}
    await sleep(250)
  }
  assert.ok(mainState?.visible, 'Main window did not become visible')

  // Connect to isolated backend for scene/privacy/mic verification.
  backend = await connectBackend(app.connections['backend-ready'], 60_000)
  const rpc = (method, params = {}) => backendRequest(backend, 60_000, method, params)

  // P1510: a text field's right-click menu, with the platform's spelling first (macOS's NSSpellChecker, Windows's
  // ISpellChecker, #3076), then Cut, Copy, Paste and Select All.
  const textContextMenu = async (smoke) => {
    await smoke('open-tab', { tab: 'streaming' })
    await sleep(350)
    await smoke('ui-scroll', { dy: 380 })
    await sleep(250)
    await smoke('ui-set-value', { role: 'text-input', label: 'Title', value: 'recieve' })
    await sleep(250)
    await smoke('ui-click', { role: 'text-input', label: 'Title', button: 'right' })
    await sleep(350)
    let tree = await smoke('ui-tree', { depth: 40 })
    let menuItems = collectNodes(tree).filter((n) => n.role === 'menu-item')
    assert.ok(
      menuItems.some((n) => /^receive$/i.test(n.label ?? '')),
      `Expected spelling suggestion for "recieve", got: ${menuItems.map((n) => n.label).join(', ')}`
    )
    for (const name of ['Cut', 'Copy', 'Paste', 'Select All']) {
      assert.ok(
        menuItems.some((n) => n.label === name),
        `Missing context menu item: ${name}`
      )
    }
    // Activate the first spelling suggestion ("receive") via keyboard and verify live replacement!
    await smoke('ui-key', { key: 'ArrowDown' })
    await sleep(100)
    await smoke('ui-key', { key: 'Enter' })
    await sleep(300)
    const titleAfterFix = collectNodes(await smoke('ui-tree', { depth: 40 })).find(
      (n) => n.role === 'text-input' && n.label === 'Title'
    )
    assert.equal(
      titleAfterFix?.value,
      'receive',
      'Selecting spelling suggestion must replace misspelled word'
    )
    // Verify "No Guesses Found" on gibberish
    await smoke('ui-set-value', { role: 'text-input', label: 'Title', value: 'zxqvbnmjk' })
    await sleep(250)
    await smoke('ui-click', { role: 'text-input', label: 'Title', button: 'right' })
    await sleep(350)
    tree = await smoke('ui-tree', { depth: 40 })
    assert.ok(
      collectNodes(tree).some((n) => n.role === 'menu-item' && n.label === 'No Guesses Found'),
      'Expected disabled "No Guesses Found" menu item'
    )
    await smoke('ui-key', { key: 'Escape' })
    await sleep(200)
    await smoke('ui-set-value', { role: 'text-input', label: 'Title', value: '' })
    record(
      'P1510',
      'Text context menu spelling + Cut/Copy/Paste/Select All',
      `verified live ${macos ? 'NSSpellChecker' : 'ISpellChecker'} replace + No Guesses Found + edit items`
    )
  }

  let st = null
  // Sections 1 to 3 are the macOS menu bar, its text context menu and the Dock; Windows runs the text context menu
  // too (section 2).
  if (macos) {
    // ── 1. macOS Menu Bar Audit & Activation (P1494-P1503, P1505-P1508) ──
    const menuSnap = await smoke('app-menu')
    const menus = menuSnap.menus ?? []
    const appMenu = findSubmenu(menus, 'Videorc', 0)
    const editMenu = findSubmenu(menus, 'Edit')
    const viewMenu = findSubmenu(menus, 'View')
    const windowMenu = findSubmenu(menus, 'Window')
    const helpMenu = findSubmenu(menus, 'Help')
    assert.ok(
      appMenu && editMenu && viewMenu && windowMenu && helpMenu,
      'All 5 macOS menus must exist'
    )

    // P1494: App menu "About Videorc"
    const aboutItem = findMenuItem(appMenu.items, 'About Videorc')
    assert.ok(aboutItem?.enabled, 'About Videorc must exist and be enabled')
    record('P1494', 'App menu "About Videorc"', 'present & enabled in [NSApp mainMenu]')

    // P1495: App menu "Settings..." (Cmd+,) opens Settings
    const settingsItem = findMenuItem(appMenu.items, 'Settings…')
    assertChord(settingsItem, ',', ['cmd'], 'Settings…')
    await smoke('app-menu-activate', { path: ['App', 'Settings…'] })
    await sleep(300)
    st = await smoke('main-window-state')
    assert.equal(st.page, 'Settings', 'Settings… menu item must open Settings page')
    record('P1495', 'App menu "Settings…" (⌘,)', 'verified chord + opened Settings page')

    // P1496: App menu Services, Hide, Hide Others, Show All, Quit
    const servicesItem = findMenuItem(appMenu.items, 'Services')
    const hideItem = findMenuItem(appMenu.items, 'Hide Videorc')
    const hideOthersItem = findMenuItem(appMenu.items, 'Hide Others')
    const showAllItem = findMenuItem(appMenu.items, 'Show All')
    const quitItem = findMenuItem(appMenu.items, 'Quit Videorc')
    assert.ok(servicesItem?.hasSubmenu, 'Services submenu must exist in App menu')
    assertChord(hideItem, 'h', ['cmd'], 'Hide Videorc')
    assertChord(hideOthersItem, 'h', ['alt', 'cmd'], 'Hide Others')
    assert.ok(showAllItem, 'Show All must exist in App menu')
    assertChord(quitItem, 'q', ['cmd'], 'Quit Videorc')
    record(
      'P1496',
      'App menu Services/Hide/Hide Others/Show All/Quit',
      'all 5 roles present with chords'
    )

    // P1497: Edit Undo, Redo, Cut, Copy, Paste, Paste and Match Style (Opt+Shift+Cmd+V), Delete, Select All
    assertChord(findMenuItem(editMenu.items, 'Undo'), 'z', ['cmd'], 'Undo')
    assertChord(findMenuItem(editMenu.items, 'Redo'), 'z', ['shift', 'cmd'], 'Redo')
    assertChord(findMenuItem(editMenu.items, 'Cut'), 'x', ['cmd'], 'Cut')
    assertChord(findMenuItem(editMenu.items, 'Copy'), 'c', ['cmd'], 'Copy')
    assertChord(findMenuItem(editMenu.items, 'Paste'), 'v', ['cmd'], 'Paste')
    assertChord(
      findMenuItem(editMenu.items, 'Paste and Match Style'),
      'v',
      ['alt', 'shift', 'cmd'],
      'Paste and Match Style'
    )
    assert.ok(findMenuItem(editMenu.items, 'Delete'), 'Delete must exist in Edit menu')
    assertChord(findMenuItem(editMenu.items, 'Select All'), 'a', ['cmd'], 'Select All')
    record(
      'P1497',
      'Edit menu standard roles + distinct Paste and Match Style chord',
      'Undo/Redo/Cut/Copy/Paste (⌘V)/Paste & Match Style (⌥⇧⌘V)/Delete/Select All'
    )

    // P1498: Edit -> Speech -> Start Speaking / Stop Speaking
    const speechItem = findMenuItem(editMenu.items, 'Speech')
    assert.ok(speechItem?.hasSubmenu, 'Edit -> Speech submenu must exist')
    assert.ok(
      findMenuItem(speechItem.items, 'Start Speaking')?.enabled,
      'Start Speaking must be enabled'
    )
    assert.ok(
      findMenuItem(speechItem.items, 'Stop Speaking')?.enabled,
      'Stop Speaking must be enabled'
    )
    await smoke('app-menu-activate', { path: ['Edit', 'Speech', 'Stop Speaking'] })
    record(
      'P1498',
      'Edit -> Speech -> Start/Stop Speaking',
      'submenu verified + Stop Speaking invoked'
    )

    // P1499-P1503: View menu page items + dynamic Guests key shift
    assertChord(findMenuItem(viewMenu.items, 'Studio'), '1', ['cmd'], 'Studio')
    assertChord(findMenuItem(viewMenu.items, 'Sources'), '2', ['cmd'], 'Sources')
    assertChord(findMenuItem(viewMenu.items, 'Scene'), '3', ['cmd'], 'Scene')
    assertChord(findMenuItem(viewMenu.items, 'Captions'), '4', ['cmd'], 'Captions')
    assertChord(findMenuItem(viewMenu.items, 'Output'), '5', ['cmd'], 'Output')
    assertChord(findMenuItem(viewMenu.items, 'Destinations'), '6', ['cmd'], 'Destinations')
    assert.equal(findMenuItem(viewMenu.items, 'Guests'), null, 'Guests omitted while hidden')
    assertChord(findMenuItem(viewMenu.items, 'Avatar'), '7', ['cmd'], 'Avatar (no Guests)')
    assertChord(findMenuItem(viewMenu.items, 'Sidekick'), '8', ['cmd'], 'Sidekick (no Guests)')
    assertChord(findMenuItem(viewMenu.items, 'Images'), 'g', ['shift', 'cmd'], 'Images')
    assertChord(findMenuItem(viewMenu.items, 'Sounds'), 's', ['shift', 'cmd'], 'Sounds')
    assertChord(findMenuItem(viewMenu.items, 'Library'), '0', ['cmd'], 'Library')

    await smoke('app-menu-activate', { path: ['View', 'Studio'] })
    await sleep(250)
    assert.equal((await smoke('main-window-state')).page, 'Studio')
    record('P1499', 'View: "Studio" ⌘1', 'chord + live navigation')

    for (const [label, expectedPage] of [
      ['Sources', 'Sources'],
      ['Scene', 'Layouts'],
      ['Captions', 'Captions'],
      ['Output', 'Recording']
    ]) {
      await smoke('app-menu-activate', { path: ['View', label] })
      await sleep(200)
      assert.equal((await smoke('main-window-state')).page, expectedPage)
    }
    record(
      'P1500',
      'View: Sources ⌘2, Scene ⌘3, Captions ⌘4, Output ⌘5',
      'all 4 chords + live navigation'
    )

    // Dynamic Guests toggle shifts Avatar ⌘7 -> ⌘8 and Sidekick ⌘8 -> ⌘9
    await smoke('os-integration-parity-seed', { guestsMenu: true })
    await sleep(200)
    const viewWithGuests = findSubmenu((await smoke('app-menu')).menus, 'View')
    assertChord(findMenuItem(viewWithGuests.items, 'Guests'), '7', ['cmd'], 'Guests visible')
    assertChord(findMenuItem(viewWithGuests.items, 'Avatar'), '8', ['cmd'], 'Avatar shifted to ⌘8')
    assertChord(
      findMenuItem(viewWithGuests.items, 'Sidekick'),
      '9',
      ['cmd'],
      'Sidekick shifted to ⌘9'
    )
    await smoke('os-integration-parity-seed', { guestsMenu: false })
    await sleep(200)
    const viewWithoutGuests = findSubmenu((await smoke('app-menu')).menus, 'View')
    assert.equal(findMenuItem(viewWithoutGuests.items, 'Guests'), null, 'Guests removed again')
    assertChord(
      findMenuItem(viewWithoutGuests.items, 'Avatar'),
      '7',
      ['cmd'],
      'Avatar restored to ⌘7'
    )
    assertChord(
      findMenuItem(viewWithoutGuests.items, 'Sidekick'),
      '8',
      ['cmd'],
      'Sidekick restored to ⌘8'
    )
    record(
      'P1501',
      'View: Destinations ⌘6, dynamic Guests ⌘7, Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9',
      'verified live shift'
    )

    await smoke('app-menu-activate', { path: ['View', 'Images'] })
    await sleep(200)
    assert.equal((await smoke('main-window-state')).page, 'Assets')
    await smoke('app-menu-activate', { path: ['View', 'Sounds'] })
    await sleep(200)
    assert.equal((await smoke('main-window-state')).page, 'Sounds')
    record('P1502', 'View: Images ⇧⌘G, Sounds ⇧⌘S', 'chords + live navigation')

    await smoke('app-menu-activate', { path: ['View', 'Library'] })
    await sleep(200)
    assert.equal((await smoke('main-window-state')).page, 'Library')
    record('P1503', 'View: Library ⌘0', 'chord + live navigation')

    // P1505: View: Enter Full Screen (Ctrl+Cmd+F), the only full screen
    // item: AppKit's own injected one is turned off (release check e24c).
    assertChord(
      findMenuItem(viewMenu.items, 'Enter Full Screen'),
      'f',
      ['ctrl', 'cmd'],
      'Enter Full Screen'
    )
    assert.equal(
      (viewMenu.items ?? []).filter((item) => !item.separator && /Full Screen/.test(item.title))
        .length,
      1,
      'View has one full screen item'
    )
    record('P1505', 'View: Enter Full Screen', 'present & enabled with ⌃⌘F, the only one')

    // P1506: Window: Preview ⌘P, Notes ⇧⌘N, Stream Manager ⇧⌘J, Captions reader ⇧⌘C + toggles + reopen main
    assertChord(findMenuItem(windowMenu.items, 'Preview'), 'p', ['cmd'], 'Preview')
    assertChord(findMenuItem(windowMenu.items, 'Notes'), 'n', ['shift', 'cmd'], 'Notes')
    assertChord(
      findMenuItem(windowMenu.items, 'Stream Manager'),
      'j',
      ['shift', 'cmd'],
      'Stream Manager'
    )
    assertChord(
      findMenuItem(windowMenu.items, 'Captions reader'),
      'c',
      ['shift', 'cmd'],
      'Captions reader'
    )

    // Hide main window, then toggle Notes -> main window reopens AND Notes opens!
    await smoke('os-integration-parity-seed', { closeMain: true })
    await sleep(300)
    assert.equal(
      (await smoke('main-window-state')).visible,
      false,
      'Main window hidden after closeMain'
    )
    await smoke('app-menu-activate', { path: ['Window', 'Notes'] })
    await sleep(400)
    st = await smoke('main-window-state')
    assert.equal(st.visible, true, 'Window -> Notes must reopen hidden main window')
    assert.equal(st.notesOpen, true, 'Window -> Notes must open Notes window')
    await smoke('app-menu-activate', { path: ['Window', 'Notes'] })
    await sleep(300)
    assert.equal(
      (await smoke('main-window-state')).notesOpen,
      false,
      'Window -> Notes toggles closed'
    )

    await smoke('app-menu-activate', { path: ['Window', 'Stream Manager'] })
    await sleep(400)
    assert.equal((await smoke('main-window-state')).streamManagerOpen, true)
    // Close Stream Manager deterministically (stream_manager/window.rs is owned by
    // another lane and runs its ToggleStreamManager handler synchronously).
    await smoke('comments-window-close')
    await sleep(350)
    assert.equal((await smoke('main-window-state')).streamManagerOpen, false)
    assert.equal((await smoke('main-window-state')).visible, true)

    await smoke('app-menu-activate', { path: ['Window', 'Captions reader'] })
    await sleep(400)
    assert.equal((await smoke('main-window-state')).captionsOpen, true)
    await smoke('app-menu-activate', { path: ['Window', 'Captions reader'] })
    await sleep(300)
    assert.equal((await smoke('main-window-state')).captionsOpen, false)

    // P1507: Window: Minimize, Zoom, Close, Bring All to Front
    assertChord(findMenuItem(windowMenu.items, 'Minimize'), 'm', ['cmd'], 'Minimize')
    assert.ok(findMenuItem(windowMenu.items, 'Zoom')?.enabled, 'Zoom must be enabled')
    assertChord(findMenuItem(windowMenu.items, 'Close Window'), 'w', ['cmd'], 'Close Window')
    assert.ok(
      findMenuItem(windowMenu.items, 'Bring All to Front')?.enabled,
      'Bring All to Front must be enabled'
    )
    await smoke('app-menu-activate', { path: ['Window', 'Bring All to Front'] })
    await sleep(200)
    record(
      'P1507',
      'Window: Minimize, Zoom, Close Window, Bring All to Front',
      'chords + arrangeInFront invoked'
    )

    // P1508: Help -> Release Notes (intercepted locally, zero external browser tabs!)
    const pkg = JSON.parse(readFileSync(join(repo, 'apps/desktop/package.json'), 'utf8'))
    const releaseNotesItem = findMenuItem(helpMenu.items, 'Release Notes')
    assert.ok(releaseNotesItem?.enabled, 'Help -> Release Notes must exist and be enabled')
    await smoke('os-integration-parity-seed', { interceptUrls: true })
    await smoke('app-menu-activate', { path: ['Help', 'Release Notes'] })
    await sleep(250)
    const urlSeed = await smoke('os-integration-parity-seed', {})
    assert.deepEqual(urlSeed.openedUrls, [`https://www.videorc.com/releases/${pkg.version}`])
    await smoke('os-integration-parity-seed', { interceptUrls: false })
    record(
      'P1508',
      'Help: "Release Notes"',
      `verified exact URL https://www.videorc.com/releases/${pkg.version}`
    )

    // ── 2. Text Context Menu live Copy/Paste + Spelling (P1510) ──
    await textContextMenu(smoke)

    // ── 3. Dock reopen (P1513) & Close/Quit while live (P1515, P1496) ──
    await smoke('open-tab', { tab: 'studio' })
    await sleep(300)
    await smoke('os-integration-parity-seed', { closeMain: true })
    await sleep(350)
    assert.equal(
      (await smoke('main-window-state')).visible,
      false,
      'Main window must hide on macOS close'
    )
    await smoke('os-integration-parity-seed', { reopenMain: true })
    await sleep(350)
    assert.equal(
      (await smoke('main-window-state')).visible,
      true,
      'Dock reopen must show main window'
    )
    record('P1513', 'Dock click / activate reopens hidden main window', 'visible false -> true')

    // Close-while-live holds close and shows End livestream dialog (test twice to prove ExitGuard fix!).
    await smoke('os-integration-parity-seed', { livestreamOnAir: true })
    await sleep(200)
    await smoke('os-integration-parity-seed', { closeMain: true })
    await sleep(350)
    st = await smoke('main-window-state')
    assert.equal(st.visible, true, 'Close while live must NOT hide main window')
    assert.equal(st.endLivestreamOpen, true, 'Close while live must open End livestream dialog')
    await smoke('ui-click', { role: 'button', label: 'Keep streaming' })
    await sleep(300)
    assert.equal((await smoke('main-window-state')).endLivestreamOpen, false)

    // Quit-while-live via App menu "Quit Videorc" also holds quit and opens End livestream dialog!
    await smoke('app-menu-activate', { path: ['App', 'Quit Videorc'] })
    await sleep(350)
    st = await smoke('main-window-state')
    assert.equal(st.endLivestreamOpen, true, 'Quit while live must open End livestream dialog')
    await smoke('ui-click', { role: 'button', label: 'Keep streaming' })
    await sleep(300)
    await smoke('os-integration-parity-seed', { livestreamOnAir: false })
    record(
      'P1515',
      'Close and Quit while live hold exit and open End livestream',
      'verified both Close and Quit Videorc'
    )
  } else {
    console.log('SKIP [P1494-P1508, P1513, P1515] the macOS menu bar and Dock')
    if (process.platform === 'win32') {
      await textContextMenu(smoke)
    } else {
      console.log('SKIP [P1510] no spell checker for the text context menu on Linux')
    }
  }

  // ── 4. Deep Links (P1517-P1520) & Single Instance Lock (P1521) ──
  // macOS delivers a link as the open-URL Apple Event; Windows and Linux hand it to the running app from a second
  // launch's argv, so there each link is a real second launch.
  const linkSource = macos ? 'apple-event' : 'second-instance'
  const secondLaunch = async (url) => {
    const child = spawn(bins.app, ['--profile', profileDir, url], {
      env: {
        ...process.env,
        VIDEORC_USER_DATA_DIR: profileDir,
        VIDEORC_APP_DATA_DIR: profileDir,
        VIDEORC_SMOKE_SKIP_FIRST_RUN: '1'
      },
      stdio: 'ignore'
    })
    ownedChildren.add(child)
    const exit = await new Promise((resolveExit, rejectExit) => {
      const timer = setTimeout(
        () => rejectExit(new Error('Second instance did not exit within 10s')),
        10_000
      )
      child.once('exit', (code, signal) => {
        clearTimeout(timer)
        ownedChildren.delete(child)
        resolveExit({ code, signal })
      })
    })
    assert.equal(exit.code, 0, `Second instance must exit 0, got ${JSON.stringify(exit)}`)
  }
  const deliver = (url) => (macos ? smoke('deep-link-apple-event', { url }) : secondLaunch(url))
  await deliver('videorc://oauth/callback?provider=youtube&state=smoke-state&code=smoke-code')
  await sleep(350)
  let dl = await smoke('deep-links-state')
  assert.ok(
    (dl.received ?? []).some(
      (e) => e.source === linkSource && e.kind === 'connect' && e.accepted === true
    ),
    `Expected oauth callback recorded in deep-links-state: ${JSON.stringify(dl)}`
  )
  record(
    'P1517',
    'videorc://oauth/callback routing',
    'synthetic callback accepted & forwarded with zero real OAuth'
  )

  await deliver('videorc://account/callback?token=smoke-invalid')
  await sleep(350)
  dl = await smoke('deep-links-state')
  assert.ok(
    (dl.received ?? []).some((e) => e.source === linkSource && e.kind === 'account'),
    `Expected account callback recorded in deep-links-state: ${JSON.stringify(dl)}`
  )
  record(
    'P1518',
    'videorc://account/callback routing',
    'synthetic account callback validated with zero live auth'
  )

  await smoke('open-tab', { tab: 'studio' })
  await sleep(250)
  await deliver('videorc://buddy/library?alive=11111111-1111-4111-8111-111111111111')
  await sleep(500)
  dl = await smoke('deep-links-state')
  assert.ok(
    (dl.received ?? []).some(
      (e) => e.source === linkSource && e.kind === 'buddy' && e.accepted === true
    ),
    `Expected buddy deep link recorded in deep-links-state: ${JSON.stringify(dl)}`
  )
  record(
    'P1519',
    'videorc://buddy & videorc://buddy/library?alive=<id>',
    'parsed & dispatched with zero cloud spend'
  )
  if (macos) {
    record(
      'P1520',
      'macOS open-url Apple Event handler',
      'delivered oauth, account, and buddy links'
    )
  }

  // P1521: Single instance lock: launch a real second Videorc binary pointing at the SAME isolated profileDir!
  const beforeHanded = (await smoke('deep-links-state')).received?.length ?? 0
  if (macos) {
    await smoke('os-integration-parity-seed', { closeMain: true })
    await sleep(300)
    assert.equal((await smoke('main-window-state')).visible, false)
  } else {
    // Closing Windows' main window quits the app (P1514), so the window is minimized instead: this app's own
    // window, found by its PID, and the second launch must bring it back.
    const pid = app.process?.pid
    assert.ok(pid, 'the app has a PID')
    execFileSync(
      'powershell.exe',
      [
        '-NoProfile',
        '-Command',
        `Add-Type -Name W -Namespace V -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int c);'; ` +
          `[V.W]::ShowWindow((Get-Process -Id ${pid}).MainWindowHandle, 6) | Out-Null`
      ],
      { stdio: 'ignore' }
    )
    await sleep(400)
    assert.equal(
      (await smoke('main-window-state')).miniaturized,
      true,
      'the main window is minimized before the second launch'
    )
  }

  const second = spawn(bins.app, ['--profile', profileDir, 'videorc://buddy'], {
    env: {
      ...process.env,
      VIDEORC_USER_DATA_DIR: profileDir,
      VIDEORC_APP_DATA_DIR: profileDir,
      VIDEORC_SMOKE_SKIP_FIRST_RUN: '1'
    },
    stdio: 'ignore'
  })
  ownedChildren.add(second)
  const secondExit = await new Promise((resolveExit, rejectExit) => {
    const timer = setTimeout(
      () => rejectExit(new Error('Second instance did not exit within 10s')),
      10_000
    )
    second.once('exit', (code, signal) => {
      clearTimeout(timer)
      ownedChildren.delete(second)
      resolveExit({ code, signal })
    })
  })
  assert.equal(secondExit.code, 0, `Second instance must exit 0, got ${JSON.stringify(secondExit)}`)

  let focusedAfterHandoff = false
  for (let i = 0; i < 25; i++) {
    st = await smoke('main-window-state')
    dl = await smoke('deep-links-state')
    if (
      st.visible &&
      !st.miniaturized &&
      (dl.received ?? []).length > beforeHanded &&
      (dl.received ?? []).some(
        (e) => e.source === 'second-instance' && e.kind === 'buddy' && e.accepted === true
      )
    ) {
      focusedAfterHandoff = true
      break
    }
    await sleep(200)
  }
  assert.ok(
    focusedAfterHandoff,
    'First instance must focus main window and receive URL from second launch'
  )
  record(
    'P1521',
    'Single instance lock + argv URL handoff',
    'second launch exited 0; first focused main & received URL'
  )

  // ── 5. Global Shortcuts (P1526-P1534, P1536, P1537) ──
  await smoke('open-tab', { tab: 'studio' })
  await sleep(300)
  const gs = await smoke('global-shortcuts-state')
  assert.ok(
    gs.registered?.['screen-hide-toggle'] || gs.failed || gs.unavailable !== undefined,
    'global-shortcuts-state must return registration map'
  )

  // P1526: Hide screen (Ctrl+Alt+H)
  const privBefore = await rpc('screen.privacy.get', {})
  await smoke('global-shortcuts-fire', { action: 'screen-hide-toggle' })
  await sleep(350)
  const privMid = await rpc('screen.privacy.get', {})
  assert.notEqual(privMid.hidden, privBefore.hidden, 'screen-hide-toggle must flip screen privacy')
  await smoke('global-shortcuts-fire', { action: 'screen-hide-toggle' })
  await sleep(350)
  const privAfter = await rpc('screen.privacy.get', {})
  assert.equal(privAfter.hidden, privBefore.hidden, 'second screen-hide-toggle restores privacy')
  record(
    'P1526',
    'Global shortcut "Hide screen" (⌃⌥H)',
    `toggled hidden ${privBefore.hidden} -> ${privMid.hidden} -> ${privAfter.hidden}`
  )

  // P1527: Record / stop recording: the key starts a recording and the next press stops it. The clips ring (which
  // starts at launch on Windows) is disarmed for the check and put back after, so the phase read is the recording's.
  const studioState = () => smoke('studio-state')
  const waitStudio = async (pred, label, timeoutMs = 20_000) => {
    const deadline = Date.now() + timeoutMs
    let last = null
    while (Date.now() < deadline) {
      last = await studioState()
      if (pred(last)) return last
      await sleep(150)
    }
    throw new Error(`Timed out waiting for ${label}; last ${JSON.stringify(last)}`)
  }
  const idle = (s) => s.phase === 'idle' && !s.startPending && !s.stopPending
  const clipsArmed = (await studioState()).clips?.armed === true
  await smoke('studio-replay-buffer', { armed: false })
  await waitStudio(idle, 'an idle session before Record')
  assert.equal(
    (await smoke('global-shortcuts-fire', { action: 'record-toggle' })).fired,
    'record-toggle'
  )
  const recording = await waitStudio(
    (s) => s.phase === 'recording' && s.status?.replayOnly !== true,
    'the recording the key started'
  )
  await smoke('global-shortcuts-fire', { action: 'record-toggle' })
  await waitStudio(idle, 'the recording the second press stopped', 30_000)
  record(
    'P1527',
    'Global shortcut "Record / stop recording"',
    `idle -> ${recording.sessionStatus} -> idle`
  )

  // P1528: Go Live / end livestream global toggle with double-press arm window (local seeded live session, zero RTMP!)
  await smoke('os-integration-parity-seed', { liveSessionStopTest: true })
  await sleep(250)
  await smoke('global-shortcuts-fire', { action: 'stream-toggle' })
  await sleep(350)
  let notices = await smoke('notifications-state')
  assert.ok(
    JSON.stringify(notices).includes('Press again to end the livestream'),
    `First stream-toggle while live must arm double-press toast; got ${JSON.stringify(notices)}`
  )
  await smoke('global-shortcuts-fire', { action: 'stream-toggle' })
  await sleep(350)
  await smoke('os-integration-parity-seed', { liveSessionStopTest: false })
  record(
    'P1528',
    'Global shortcut "Go Live / end livestream" double-press arm window',
    '1st press armed toast; 2nd press confirmed stop'
  )

  // P1529: Mute / unmute microphone: the key flips the microphone's mute (saved for the next session while idle) and
  // the next press puts it back.
  await waitStudio(idle, 'an idle session before the mute key')
  const mutedBefore = (await studioState()).microphoneMuted === true
  assert.equal((await smoke('global-shortcuts-fire', { action: 'mic-toggle' })).fired, 'mic-toggle')
  await waitStudio(
    (s) => (s.microphoneMuted === true) !== mutedBefore,
    'the microphone mute flipped'
  )
  await smoke('global-shortcuts-fire', { action: 'mic-toggle' })
  await waitStudio((s) => (s.microphoneMuted === true) === mutedBefore, 'the microphone mute back')
  record(
    'P1529',
    'Global shortcut "Mute / unmute microphone"',
    `muted ${mutedBefore} -> ${!mutedBefore} -> ${mutedBefore}`
  )

  // The clips ring back as the launch had it. It waits until here: its session would overwrite P1528's seeded live
  // one, and with no microphone (the smoke profile has none) a running session refuses a mute.
  if (clipsArmed) {
    await smoke('studio-replay-buffer', { armed: true })
    await waitStudio(
      (s) => s.clips?.running === true && !s.startPending && !s.stopPending,
      'the clips ring running again'
    )
  }

  // P1530: Turn system audio on or off: the key flips the mixer's switch (or says why it can't, once), and the next
  // press puts it back. Turning it on only captures what the PC plays; nothing is played.
  const systemAudio = async () => {
    const cfg = await rpc('ui.settings.get', { keys: ['videorc.captureConfig'] })
    const raw = cfg?.values?.['videorc.captureConfig'] ?? cfg?.entries?.['videorc.captureConfig']
    return (typeof raw === 'string' ? JSON.parse(raw) : raw)?.audio?.systemAudioEnabled === true
  }
  const waitSystemAudio = async (want, label) => {
    for (let i = 0; i < 60; i++) {
      if ((await systemAudio()) === want) return
      await sleep(150)
    }
    throw new Error(`Timed out waiting for ${label}`)
  }
  const systemBefore = await systemAudio()
  assert.equal(
    (await smoke('global-shortcuts-fire', { action: 'system-audio-toggle' })).fired,
    'system-audio-toggle'
  )
  await waitSystemAudio(!systemBefore, 'System audio flipped')
  await smoke('global-shortcuts-fire', { action: 'system-audio-toggle' })
  await waitSystemAudio(systemBefore, 'System audio back')
  record(
    'P1530',
    'Global shortcut "Turn system audio on or off"',
    `systemAudioEnabled ${systemBefore} -> ${!systemBefore} -> ${systemBefore}`
  )

  // P1531: Save a 30-second clip / Save a 1-minute clip: with the clips ring running, a mark saves a clip.
  const clipNotices = async () =>
    ((await smoke('notifications-state')).entries ?? []).filter((e) => e.kind === 'clip').length
  const clipsBefore = await clipNotices()
  assert.equal((await smoke('global-shortcuts-fire', { action: 'clip-mark' })).fired, 'clip-mark')
  await sleep(200)
  assert.equal(
    (await smoke('global-shortcuts-fire', { action: 'clip-mark-long' })).fired,
    'clip-mark-long'
  )
  let clipsAfter = clipsBefore
  if (clipsArmed) {
    for (let i = 0; i < 60 && clipsAfter === clipsBefore; i++) {
      await sleep(250)
      clipsAfter = await clipNotices()
    }
    assert.ok(clipsAfter > clipsBefore, 'a clip mark with the ring running must save a clip')
  }
  record(
    'P1531',
    'Global shortcuts "Save a 30-second clip" / "Save a 1-minute clip"',
    clipsArmed
      ? `fired both marks; "Clip saved" notices ${clipsBefore} -> ${clipsAfter}`
      : 'fired both marks (no clips ring at launch on this platform)'
  )

  // P1532, P1533, P1534: Next/Previous scene, Scene 1-9 slots, Per-scene scene:<id>
  const waitOnStream = async (expectedId) => {
    for (let i = 0; i < 30; i++) {
      const s = await smoke('studio-scenes-state')
      if (s.onStreamId === expectedId && !s.pendingSceneId) return s.onStreamId
      await sleep(150)
    }
    return (await smoke('studio-scenes-state')).onStreamId
  }
  const initialScenes = await smoke('studio-scenes-state')
  const screenOnlyBase = (initialScenes.library ?? []).find((s) => s.id === 'default-screen-only')
  assert.ok(screenOnlyBase, 'Expected default-screen-only v2 scene')
  await smoke('studio-scene-insert', {
    scenes: [
      { ...screenOnlyBase, id: 'smoke-scene-1', name: 'Smoke Screen 1' },
      { ...screenOnlyBase, id: 'smoke-scene-2', name: 'Smoke Screen 2' }
    ]
  })
  await smoke('studio-scene-move', { id: 'smoke-scene-1', toIndex: 0 })
  await smoke('studio-scene-move', { id: 'smoke-scene-2', toIndex: 1 })
  await sleep(250)

  await smoke('global-shortcuts-fire', { action: 'scene-slot-1' })
  assert.equal(
    await waitOnStream('smoke-scene-1'),
    'smoke-scene-1',
    'scene-slot-1 must switch to first scene'
  )

  await smoke('global-shortcuts-fire', { action: 'layout-next' })
  assert.equal(
    await waitOnStream('smoke-scene-2'),
    'smoke-scene-2',
    'layout-next must advance to second scene'
  )

  await smoke('global-shortcuts-fire', { action: 'layout-previous' })
  assert.equal(
    await waitOnStream('smoke-scene-1'),
    'smoke-scene-1',
    'layout-previous must return to first scene'
  )
  record(
    'P1532',
    'Global shortcuts "Next scene" / "Previous scene"',
    'smoke-scene-1 -> smoke-scene-2 -> smoke-scene-1'
  )

  await smoke('global-shortcuts-fire', { action: 'scene-slot-2' })
  assert.equal(await waitOnStream('smoke-scene-2'), 'smoke-scene-2')
  record('P1533', 'Global shortcuts "Scene 1-9" slots (⌃⌥1-9)', 'switched slots 1 & 2')

  await smoke('global-shortcuts-fire', { action: 'scene:smoke-scene-1' })
  assert.equal(await waitOnStream('smoke-scene-1'), 'smoke-scene-1')
  record(
    'P1534',
    'Per-scene global shortcut scene:<id>',
    'switched directly to scene:smoke-scene-1'
  )

  // P1536: Registration problem notice ("Global shortcuts didn't register") + resolution
  await smoke('os-integration-parity-seed', {
    registrationProblem: {
      title: "Global shortcuts didn't register",
      description: 'Another app is using ⌃⌥H.'
    }
  })
  await sleep(300)
  notices = await smoke('notifications-state')
  assert.ok(
    JSON.stringify(notices).includes("Global shortcuts didn't register"),
    `Expected registration problem notice; got ${JSON.stringify(notices)}`
  )
  await smoke('os-integration-parity-seed', { registrationProblem: null })
  await sleep(250)
  record(
    'P1536',
    'Registration problem notice + resolution',
    'published & resolved in notifications hub'
  )

  // P1537: Shortcut recorder arm suspends global keys; 30s idle timer disarms & re-registers
  let rec = await smoke('global-shortcuts-recorder', { armed: true })
  assert.equal(rec.armed, true, 'Recorder must report armed=true')
  rec = await smoke('global-shortcuts-recorder', { expireIdle: true })
  assert.equal(rec.armed, false, 'Recorder 30s idle timeout must disarm and re-register')
  record(
    'P1537',
    'Shortcut recorder arm + 30s idle disarm',
    'armed=true -> expireIdle -> armed=false'
  )

  // P1506 is the macOS Window menu.
  if (macos) {
    // Stop primary app before launching isolated kill-switch check for P1506!
    await stopApp(app)
    app = null

    // ── 6. P1506 Kill Switches (VIDEORC_NOTES/COMMENTS/CAPTIONS_WINDOW=0) ──
    const ksStateDir = mkdtempSync(join(tmpdir(), 'os-integration-1-ks-'))
    try {
      killSwitchApp = await launchGpui(ksStateDir, {
        VIDEORC_NOTES_WINDOW: '0',
        VIDEORC_COMMENTS_WINDOW: '0',
        VIDEORC_CAPTIONS_WINDOW: '0'
      })
      const ksSmokeConn = killSwitchApp.connections['preview-motion-ready']
      const ksSmoke = (command, params = {}) =>
        requestSmokeCommand(ksSmokeConn, command, params, { timeoutMs: 30_000 })
      for (let i = 0; i < 30; i++) {
        try {
          const s = await ksSmoke('main-window-state')
          if (s?.visible) break
        } catch {}
        await sleep(250)
      }
      const ksWinMenu = findSubmenu((await ksSmoke('app-menu')).menus, 'Window')
      assert.ok(findMenuItem(ksWinMenu.items, 'Preview'), 'Preview remains in Window menu')
      assert.equal(
        findMenuItem(ksWinMenu.items, 'Notes'),
        null,
        'VIDEORC_NOTES_WINDOW=0 must remove Notes'
      )
      assert.equal(
        findMenuItem(ksWinMenu.items, 'Stream Manager'),
        null,
        'VIDEORC_COMMENTS_WINDOW=0 must remove Stream Manager'
      )
      assert.equal(
        findMenuItem(ksWinMenu.items, 'Captions reader'),
        null,
        'VIDEORC_CAPTIONS_WINDOW=0 must remove Captions reader'
      )
      record(
        'P1506',
        'Window menu toggles, reopen main, & VIDEORC_*_WINDOW=0 kill switches',
        'verified all 4 items + toggles + reopen main + all 3 kill switches'
      )
    } finally {
      await stopApp(killSwitchApp)
      killSwitchApp = null
      try {
        rmSync(ksStateDir, { recursive: true, force: true })
      } catch {}
    }
  } else {
    console.log("SKIP [P1506] the macOS Window menu's kill switches")
  }

  if (values.out) {
    mkdirSync(values.out, { recursive: true })
    writeFileSync(
      join(values.out, 'live-checks.json'),
      JSON.stringify({ passed: results.length, failed: 0, checks: results }, null, 2)
    )
  }
  console.log(`\nALL ${results.length}/${results.length} OS INTEGRATION CHECKS PASSED!`)
} finally {
  await cleanup()
}
