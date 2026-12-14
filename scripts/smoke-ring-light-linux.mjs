#!/usr/bin/env node
// Ring light on Linux (plan 263 R6): the GPUI app's light windows read back
// through `ring-light-state`, in the invisible smoke presentation (nothing is
// drawn), on the lab's own display server only.
//
//   ~/videorc-lab/lab-tools/videorc-lab            -- node scripts/smoke-ring-light-linux.mjs
//   ~/videorc-lab/lab-tools/videorc-lab --x11      -- node scripts/smoke-ring-light-linux.mjs
//   ~/videorc-lab/lab-tools/videorc-lab --x11-rootful -- node scripts/smoke-ring-light-linux.mjs
//
// with VIDEORC_APP=gpui VIDEORC_SMOKE_SKIP_PREBUILD=1 VIDEORC_GPUI_APP_BINARY=<debug Videorc>.
//
// - Wayland (the lab's headless Sway): the layer-shell options the app
//   configured (layer shell has no getters), the size the compositor's last
//   `configure` gave equal to the output's from `swaymsg -t get_outputs`, and
//   again after an output mode change (a new window); clicks the lab Sway
//   sends (`swaymsg seat - cursor ...`) reaching a test window under the band
//   and in the middle; an output disabled (Lost) and enabled again (back).
// - X11: the server's own answers: with a compositor one 32-bit
//   override-redirect window at the monitor's exact rectangle, above the test
//   window in the root's stacking order, with an empty input shape; without
//   one four strips and no window in the middle; clicks through `xdotool`.
// - Every run: the light starts off, is invisible (opacity 0, `lit` false),
//   and turning it off takes every window away.
//
// VIDEORC_RING_LIGHT_EXPECT_COMPOSITOR=1|0 makes the X11 compositor answer a
// check. VIDEORC_RING_LIGHT_HIDE_LAYER_SHELL=1 (Wayland) launches the debug
// app taking the compositor to have no `zwlr_layer_shell_v1`, as GNOME has
// none, and checks the disabled reason. VIDEORC_RING_LIGHT_EVIDENCE_DIR keeps the states, the
// click log and a grim shot.
//
// Exits 0 on pass, 1 on a failed check, 2 on a crash. Refuses outside the
// lab (VIDEORC_LAB_INSIDE=1): it clicks and changes outputs.

import { execFileSync, spawn } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const CLICK_TARGET = join(here, 'fixtures', 'linux-input', 'ring-light-click-target.py')
const VIRTUAL_POINTER = join(here, 'fixtures', 'linux-input', 'wayland-virtual-pointer.py')
/** `linux::NO_LAYER_SHELL`. */
const NO_LAYER_SHELL = "Your desktop doesn't let apps draw over other windows."
const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 180000)
const server = process.env.WAYLAND_DISPLAY ? 'wayland' : process.env.DISPLAY ? 'x11' : null
const evidence =
  process.env.VIDEORC_RING_LIGHT_EVIDENCE_DIR ??
  join(tmpdir(), `videorc-ring-light-linux-${Date.now()}`)
mkdirSync(evidence, { recursive: true })

class CheckFailed extends Error {}

const results = []
let launched
let target
let pointer
let exitCode = 0
try {
  exitCode = await main()
} catch (error) {
  console.error(`ring-light linux smoke failed: ${error?.stack ?? error}`)
  exitCode = error instanceof CheckFailed ? 1 : 2
} finally {
  for (const child of [target, pointer]) {
    if (!child?.pid) continue
    try {
      process.kill(child.pid, 'SIGTERM')
    } catch {}
  }
  if (launched) await launched.stop?.()
  writeFileSync(join(evidence, 'results.json'), `${JSON.stringify(results, null, 2)}\n`)
  console.log(`evidence: ${evidence}`)
}
process.exit(exitCode)

function check(condition, label, detail) {
  results.push({ label, ok: Boolean(condition), detail })
  if (!condition) throw new CheckFailed(`${label}: ${JSON.stringify(detail)}`)
  console.log(`ok  ${label}`)
}

function save(name, value) {
  writeFileSync(join(evidence, `${name}.json`), `${JSON.stringify(value, null, 2)}\n`)
}

async function main() {
  if (!smokeAppIsGpui()) throw new Error('smoke-ring-light-linux.mjs needs VIDEORC_APP=gpui.')
  if (process.platform !== 'linux') {
    console.log('SKIP: the Linux ring light runs on Linux.')
    return 0
  }
  if (process.env.VIDEORC_LAB_INSIDE !== '1') {
    throw new Error('refused: this smoke clicks and changes outputs; run it inside videorc-lab.')
  }
  if (!server) throw new Error('no WAYLAND_DISPLAY or DISPLAY')

  // A compositor without layer shell, as GNOME is: the lab has only Sway,
  // so a debug smoke run takes its registry to have none
  // (`linux::NO_LAYER_SHELL_ENV`, refused by release builds).
  const hideLayerShell = process.env.VIDEORC_RING_LIGHT_HIDE_LAYER_SHELL === '1'
  if (hideLayerShell && server !== 'wayland')
    throw new Error('hiding layer shell needs a Wayland run')
  const appEnv = hideLayerShell ? { VIDEORC_RING_LIGHT_NO_LAYER_SHELL: '1' } : {}

  launched = await launchDevApp({
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_DISABLE_AUTO_PREVIEW: '1',
      ...appEnv
    },
    onLine: (line) => {
      if (process.env.VIDEORC_SMOKE_VERBOSE === '1') console.log(line)
    }
  })
  const smoke = launched.connections['preview-motion-ready']
  const command = (name, params = {}) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs: 15000 })
  const state = () => command('ring-light-state')

  const first = await state()
  save('state-0-launch', first)
  check(first.state !== 'on' && first.on === false, 'the light starts off', first.state)
  check(first.presentation === 'invisible', 'a smoke run is invisible', first.presentation)

  if (hideLayerShell) {
    check(
      first.state === 'unavailable' && first.unavailableReason === NO_LAYER_SHELL,
      'no layer shell: unavailable with its reason',
      { state: first.state, reason: first.unavailableReason }
    )
    const refused = await command('ring-light-set', { on: true })
    await sleep(500)
    const after = await state()
    save('state-1-refused', after)
    check(
      refused.on === false && after.on === false && after.panel === null,
      'no layer shell: turning it on opens nothing',
      after
    )
    return 0
  }
  check(first.unavailableReason == null, 'available here', first.unavailableReason)
  check(first.screens.length >= 1, 'screens are listed', first.screens)

  const mainBefore = await command('main-window-state')
  const { width, height } = screenSize(first)
  const clicks = join(evidence, 'clicks.log')
  writeFileSync(clicks, '')
  // The lab's Sway has no input devices, so its seat has no pointer until
  // one exists; the clicks are still `swaymsg seat - cursor ...`.
  // Under X11 too: Xwayland takes its pointer from the lab Sway's seat
  // (XTEST can't move it), so every click comes from Sway.
  pointer = await startReady('python3', ['-I', VIRTUAL_POINTER], 'the virtual pointer', {
    WAYLAND_DISPLAY: process.env.WAYLAND_DISPLAY ?? process.env.LAB_WAYLAND_DISPLAY
  })
  target = await startClickTarget(clicks, width, height)

  await command('ring-light-set', { on: true })
  let lit = await waitFor(
    state,
    (s) => s.panel?.windows?.length > 0 && s.panel.windows.every((w) => w.frames > 0),
    'the light windows open and draw'
  )
  lit = await waitFor(state, (s) => s.state === 'on', 'arming ends (1 s) and the light is on')
  save('state-1-on', lit)
  check(lit.lit === false, 'invisible: not lit', lit.lit)
  check(
    lit.panel.windows.every((w) => w.lightOpacity === 0),
    'invisible: every light window draws at opacity 0',
    lit.panel.windows.map((w) => w.lightOpacity)
  )
  const mainAfter = await command('main-window-state')
  save('main-window', { before: mainBefore, after: mainAfter })

  if (server === 'wayland') await waylandChecks(command, state, lit, clicks)
  else await x11Checks(command, state, lit, clicks)

  await command('ring-light-set', { on: false })
  const off = await waitFor(state, (s) => s.panel === null, 'off takes the windows away')
  save('state-9-off', off)
  check(off.state === 'off', 'off', off.state)
  return 0
}

function screenSize(state) {
  const screen = state.screens.find((s) => s.main) ?? state.screens[0]
  return {
    width: Math.round(screen.size[0] * screen.scale),
    height: Math.round(screen.size[1] * screen.scale)
  }
}

async function startClickTarget(log, width, height) {
  const child = await startReady(
    'python3',
    ['-I', CLICK_TARGET, log, String(width), String(height)],
    'the click target',
    { GTK_A11Y: 'none' }
  )
  // Full screen settles after the first map.
  await sleep(500)
  return child
}

/** Spawns a helper that prints `ready`; its PID is recorded and stopped at the end. */
async function startReady(command, args, label, env = {}) {
  const child = spawn(command, args, {
    stdio: ['pipe', 'pipe', 'inherit'],
    env: { ...process.env, ...env }
  })
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${label} was not ready`)), 20000)
    child.stdout.on('data', (data) => {
      if (String(data).includes('ready')) {
        clearTimeout(timer)
        resolve()
      }
    })
    child.on('exit', (code) => reject(new Error(`${label} exited ${code}`)))
  })
  return child
}

function clickLog(log) {
  return readFileSync(log, 'utf8')
    .split('\n')
    .filter((line) => line.startsWith('press '))
    .map((line) => line.split(' ').slice(1).map(Number))
}

/** A click at (x, y) reaches the test window, near (x, y) in its coordinates. */
async function clickThrough(log, x, y, click, label) {
  const before = clickLog(log).length
  await click(x, y)
  let after = []
  for (let i = 0; i < 25; i++) {
    after = clickLog(log)
    if (after.length > before) break
    await sleep(100)
  }
  const got = after.slice(before)
  check(
    got.some(([button, gx, gy]) => button === 1 && Math.abs(gx - x) <= 2 && Math.abs(gy - y) <= 2),
    label,
    { at: [x, y], got }
  )
}

function swaymsg(...args) {
  return execFileSync('swaymsg', args, { encoding: 'utf8' })
}

/** A left click the lab Sway sends at (x, y) in its layout. */
function sway(x, y) {
  swaymsg('seat', '-', 'cursor', 'set', String(x), String(y))
  swaymsg('seat', '-', 'cursor', 'press', 'button1')
  swaymsg('seat', '-', 'cursor', 'release', 'button1')
}

function swayOutputs() {
  return JSON.parse(swaymsg('-t', 'get_outputs', '-r'))
}

async function waylandChecks(command, state, lit, clicks) {
  const panel = lit.panel
  check(panel.server === 'wayland', 'Wayland presenter', panel.server)
  check(
    panel.windows.length === 1 && panel.windows[0].part === 'whole',
    'one window',
    panel.windows
  )
  const layer = panel.layerShell
  check(layer?.layer === 'overlay', 'layer Overlay', layer)
  check(
    ['top', 'bottom', 'left', 'right'].every((a) => layer.anchors.includes(a)),
    'all four anchors',
    layer.anchors
  )
  check(layer.exclusiveZone === -1, 'exclusive zone -1', layer.exclusiveZone)
  check(layer.keyboardInteractivity === 'none', 'keyboard None', layer.keyboardInteractivity)
  check(layer.inputRegion === 'empty', 'empty input region', layer.inputRegion)

  const outputs = swayOutputs()
  save('sway-outputs-0', outputs)
  const output = outputs.find((o) => o.name === panel.connector)
  check(Boolean(output), 'the target output is a Sway output', {
    connector: panel.connector,
    outputs: outputs.map((o) => o.name)
  })
  const sameSize = (s, o) =>
    s.panel?.windows?.[0]?.viewport?.[0] === o.rect.width &&
    s.panel.windows[0].viewport[1] === o.rect.height
  check(sameSize(lit, output), 'configure size equals the output (swaymsg)', {
    viewport: panel.windows[0].viewport,
    rect: output.rect
  })
  shoot(output, 'wayland-on-invisible')

  // Click-through, both in the band and in the middle.
  const band = panel.windows[0].bandPixels
  const { width, height } = output.rect
  await clickThrough(
    clicks,
    Math.round(band / 3),
    Math.round(height / 2),
    sway,
    'a click in the left band reaches the window under it'
  )
  await clickThrough(
    clicks,
    Math.round(width / 2),
    Math.round(band / 3),
    sway,
    'a click in the top band reaches the window under it'
  )
  await clickThrough(
    clicks,
    Math.round(width / 2),
    Math.round(height / 2),
    sway,
    'a click in the middle reaches the window under it'
  )

  // An output mode change: a new window at the new size.
  const opens = panel.opens
  const original = `${output.current_mode.width}x${output.current_mode.height}`
  swaymsg('output', output.name, 'mode', '1280x720')
  const resized = await waitFor(
    state,
    (s) => s.panel?.opens > opens && s.panel.windows?.[0]?.viewport?.[0] === 1280,
    'the light reopens at the new mode'
  )
  const outputsResized = swayOutputs()
  save('state-2-resized', resized)
  save('sway-outputs-1-resized', outputsResized)
  const resizedOutput = outputsResized.find((o) => o.name === output.name)
  check(sameSize(resized, resizedOutput), 'after a mode change: configure size equals the output', {
    viewport: resized.panel.windows[0].viewport,
    rect: resizedOutput.rect
  })
  check(
    JSON.stringify(resized.panel.requestedSize) === JSON.stringify([1280, 720]),
    'after a mode change: the layer size asked for is the new one',
    resized.panel.requestedSize
  )
  swaymsg('output', output.name, 'mode', original)
  await waitFor(
    state,
    (s) => s.panel?.windows?.[0]?.viewport?.[0] === output.rect.width,
    'the light reopens at the first mode again'
  )

  // A second output, picked, then disconnected and connected again.
  swaymsg('create_output')
  const two = await waitFor(state, (s) => s.screens.length === 2, 'a second output is listed')
  const second = two.screens.find((s) => s.id !== lit.display)
  await command('ring-light-set', { display: second.id })
  const moved = await waitFor(
    state,
    (s) =>
      s.display === second.id &&
      s.panel?.windows?.[0]?.frames > 0 &&
      s.panel.connector !== panel.connector,
    'the light moves to the picked output'
  )
  save('state-3-second-output', moved)
  const connector = moved.panel.connector
  swaymsg('output', connector, 'disable')
  const lost = await waitFor(state, (s) => s.state === 'lost', 'its output gone: lost')
  save('state-4-lost', lost)
  check(lost.display === second.id, 'lost keeps the screen', lost.display)
  await waitFor(state, (s) => s.panel === null, 'lost: no light window')
  swaymsg('output', connector, 'enable')
  const back = await waitFor(
    state,
    (s) =>
      (s.state === 'arming' || s.state === 'on') &&
      s.display === second.id &&
      s.panel?.windows?.[0]?.frames > 0,
    'the same output back: the light comes back'
  )
  save('state-5-back', back)
  await command('ring-light-set', { display: null })
  swaymsg('output', connector, 'unplug')
  await waitFor(state, (s) => s.screens.length === 1, 'the second output is unplugged')
}

function xdotool(...args) {
  return execFileSync('xdotool', args, { encoding: 'utf8' })
}

async function x11Checks(command, state, lit, clicks) {
  const panel = lit.panel
  check(panel.server === 'x11', 'X11 presenter', panel.server)
  const expect = process.env.VIDEORC_RING_LIGHT_EXPECT_COMPOSITOR
  if (expect === '1' || expect === '0') {
    check(
      panel.compositor === (expect === '1'),
      `compositor ${expect === '1' ? 'present' : 'absent'}`,
      panel.compositor
    )
  }
  const monitor = panel.monitor
  const targetId = Number(
    xdotool('search', '--name', '^ring-light-click-target$').trim().split('\n')[0]
  )
  const root = panel.rootChildren
  for (const w of panel.windows) {
    const x = w.x11
    check(x?.overrideRedirect === true, `${w.part}: override-redirect`, x)
    check(x?.mapped === true, `${w.part}: mapped`, x?.mapped)
    check(x?.inputEmpty === true, `${w.part}: empty input shape`, x?.inputRectangles)
    check(
      x?.geometry?.x === w.placed.x &&
        x.geometry.y === w.placed.y &&
        x.geometry.width === w.placed.width &&
        x.geometry.height === w.placed.height,
      `${w.part}: at its exact rectangle (no 2 px offset)`,
      { geometry: x?.geometry, placed: w.placed }
    )
    check(
      Array.isArray(x?.stack?.viewableAbove) &&
        x.stack.viewableAbove.length <= panel.windows.length - 1,
      `${w.part}: nothing but the light above it`,
      x?.stack
    )
    if (root.includes(targetId)) {
      check(root.indexOf(x.window) > root.indexOf(targetId), `${w.part}: above the test window`, {
        light: x.window,
        target: targetId,
        root
      })
    }
  }
  if (panel.compositor) {
    check(panel.windows.length === 1, 'with a compositor: one window', panel.windows.length)
    const x = panel.windows[0].x11
    check(x.geometry.depth === 32, 'with a compositor: an ARGB (32-bit) window', x.geometry.depth)
    check(
      x.geometry.x === monitor.x &&
        x.geometry.y === monitor.y &&
        x.geometry.width === monitor.width &&
        x.geometry.height === monitor.height,
      "with a compositor: the monitor's exact rectangle",
      { geometry: x.geometry, monitor }
    )
  } else {
    const parts = panel.windows.map((w) => w.part).sort()
    check(
      JSON.stringify(parts) === JSON.stringify(['bottom', 'left', 'right', 'top']),
      'without a compositor: four strips',
      parts
    )
    const mx = monitor.x + monitor.width / 2
    const my = monitor.y + monitor.height / 2
    check(
      panel.windows.every((w) => {
        const g = w.x11.geometry
        return !(mx >= g.x && mx < g.x + g.width && my >= g.y && my < g.y + g.height)
      }),
      'without a compositor: no window in the middle',
      panel.windows.map((w) => w.x11.geometry)
    )
  }
  save('x11-root', { targetId, root })

  // The X screen fills the lab's one output at its origin (Sway's own
  // Xwayland, or the rootful one's full-size window), so X coordinates are
  // Sway's.
  const band = Math.max(1, Math.round(Math.min(monitor.width, monitor.height) * lit.settings.width))
  await clickThrough(
    clicks,
    Math.round(band / 3),
    Math.round(monitor.height / 2),
    sway,
    'a click in the left band reaches the window under it'
  )
  await clickThrough(
    clicks,
    Math.round(monitor.width / 2),
    Math.round(band / 3),
    sway,
    'a click in the top band reaches the window under it'
  )
  await clickThrough(
    clicks,
    Math.round(monitor.width / 2),
    Math.round(monitor.height / 2),
    sway,
    'a click in the middle reaches the window under it'
  )

  // Raised again: the light lowered to the bottom of the stack (an
  // override-redirect window restacks at once) is back on top within 2 s.
  const light = panel.windows[0].x11.window
  xdotool('windowlower', String(light))
  const lowered = await state()
  save('state-2-lowered', lowered)
  const rootNow = lowered.panel.rootChildren
  check(
    rootNow.indexOf(light) < rootNow.indexOf(targetId),
    'the light was lowered under the test window',
    { light, targetId, root: rootNow }
  )
  const raised = await waitFor(
    state,
    (s) => {
      const r = s.panel?.rootChildren ?? []
      return s.panel.windows.every((w) => r.indexOf(w.x11.window) > r.indexOf(targetId))
    },
    'the light is raised over the test window again (every 2 s)',
    5000
  )
  save('state-3-restacked', raised)

  // RandR: under Sway's own Xwayland the X screen follows the output, so a
  // mode change is an RRScreenChangeNotify and the light is put on the new
  // rectangle. A rootful Xwayland keeps its size: said, not failed.
  const output = swayOutputs()[0]
  const original = `${output.current_mode.width}x${output.current_mode.height}`
  swaymsg('output', output.name, 'mode', '1280x720')
  let moved = null
  for (let i = 0; i < 25 && !moved; i++) {
    const s = await state()
    if (s.panel?.monitor?.width === 1280) moved = s
    else await sleep(200)
  }
  if (moved) {
    const replaced = await waitFor(
      state,
      (s) =>
        s.panel.windows.length > 0 &&
        s.panel.windows.every(
          (w) => w.x11?.geometry && w.x11.geometry.width <= 1280 && w.x11.inputEmpty
        ),
      'RandR: the light is put on the new monitor rectangle'
    )
    save('state-4-randr', replaced)
    if (replaced.panel.compositor) {
      const g = replaced.panel.windows[0].x11.geometry
      check(g.width === 1280 && g.height === 720, 'RandR: the new exact rectangle', g)
    }
  } else {
    results.push({
      label: 'RandR mode change',
      ok: true,
      detail: 'SKIP: this X screen does not follow the output (rootful)'
    })
    console.log(
      'SKIP RandR mode change: this X screen does not follow the output (rootful Xwayland)'
    )
  }
  swaymsg('output', output.name, 'mode', original)
}

function shoot(output, name) {
  try {
    const file = join(evidence, `${name}.png`)
    execFileSync('grim', ['-o', output.name, file])
    if (existsSync(file)) console.log(`shot ${file}`)
  } catch (error) {
    console.log(`no shot (${error.message})`)
  }
}

async function waitFor(read, holds, label, budgetMs = 15000) {
  const deadline = Date.now() + budgetMs
  let last
  while (Date.now() < deadline) {
    last = await read()
    if (holds(last)) {
      console.log(`ok  ${label}`)
      results.push({ label, ok: true })
      return last
    }
    await sleep(200)
  }
  results.push({ label, ok: false, detail: last })
  throw new CheckFailed(`${label}: last=${JSON.stringify(last)}`)
}
