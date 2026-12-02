// Linux launch check of the GPUI app (plan 260 L5, plan 257 S21): the first
// run on a fresh profile, on Wayland or on X11, then every page in dark and
// light, then a clean quit.
//
//   VIDEORC_APP=gpui VIDEORC_GPUI_APP_BINARY=<Videorc> \
//     node scripts/smoke-gpui-linux-launch.mjs
//
//   VIDEORC_LAUNCH_SESSION        label for the evidence: wayland (default) or x11
//   VIDEORC_LAUNCH_SHOTS_DIR      window-only PNGs (needs `swaymsg` and `grim`; none are taken without them)
//   VIDEORC_LAUNCH_WINDOW_PID     the pid whose sway window is shot (default: the app's; set it to the
//                                 Xwayland server's pid for an X11 run in a rootful Xwayland window)
//   VIDEORC_SMOKE_OUTPUT_DIR      report.json, the per-page ui trees and the profile
//
// Fresh profile: the app's own user-data and app-data folders live under the
// output directory, so nothing of the owner's is read or written.

import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

import { launchDevApp } from './lib/app-launcher.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const PAGES = [
  'studio',
  'sources',
  'layout',
  'captions',
  'recording',
  'streaming',
  'guests',
  'avatar',
  'ai',
  'assets',
  'sounds',
  'library',
  'settings',
  'diagnostics'
]
const THEMES = ['dark', 'light']
const MIN_SHOT = { width: 1650, height: 962 }

const session = process.env.VIDEORC_LAUNCH_SESSION === 'x11' ? 'x11' : 'wayland'
const outputDirectory = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
    mkdtempSync(join(tmpdir(), `gpui-linux-launch-${session}-`))
)
const shotsDirectory = process.env.VIDEORC_LAUNCH_SHOTS_DIR
  ? resolve(process.env.VIDEORC_LAUNCH_SHOTS_DIR)
  : null
mkdirSync(outputDirectory, { recursive: true })
if (shotsDirectory) mkdirSync(shotsDirectory, { recursive: true })

const report = {
  session,
  startedAt: new Date().toISOString(),
  steps: [],
  screenshots: [],
  verdict: 'FAIL'
}
const save = () =>
  writeFileSync(join(outputDirectory, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)

let app = null

/** The window-only shot of the sway window that belongs to `pid`, or null. */
function capture(label, pid) {
  if (!shotsDirectory) return null
  let tree
  try {
    tree = JSON.parse(execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' }))
  } catch {
    return null
  }
  const windows = []
  const walk = (node) => {
    if (node.pid === pid && node.rect?.width > 500) windows.push(node)
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) walk(child)
  }
  walk(tree)
  const window = windows.sort(
    (a, b) => b.rect.width * b.rect.height - a.rect.width * a.rect.height
  )[0]
  if (!window) throw new Error(`no window of pid ${pid} for the shot ${label}`)
  const { x, y, width, height } = window.rect
  if (width < MIN_SHOT.width || height < MIN_SHOT.height) {
    throw new Error(`the window is ${width}x${height}, under ${MIN_SHOT.width}x${MIN_SHOT.height}`)
  }
  const path = join(shotsDirectory, `${session}-${label}.png`)
  execFileSync('grim', ['-g', `${x},${y} ${width}x${height}`, path])
  report.screenshots.push({ label, path, width, height })
  save()
  return path
}

try {
  app = await launchDevApp({
    env: {
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_USER_DATA_DIR: join(outputDirectory, 'profile'),
      VIDEORC_APP_DATA_DIR: join(outputDirectory, 'app-data')
    },
    timeoutMs: Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 180_000),
    requiredMarkers: ['preview-motion-ready', 'backend-ready'],
    onLine: (line) => console.log(line.startsWith('[smoke]') ? '[smoke] readiness marker' : line)
  })
  report.appPid = app.process.pid
  report.backendReady = true
  save()
  const shotPid = Number(process.env.VIDEORC_LAUNCH_WINDOW_PID ?? app.process.pid)
  const command = (name, params = {}) =>
    requestSmokeCommand(app.connections['preview-motion-ready'], name, params, {
      timeoutMs: 30_000
    })

  await delay(1500)
  capture('00-main-open', shotPid)
  const isolation = await command('inspect-backend-state-isolation')
  if (!isolation.isolated) throw new Error('the backend did not use the isolated profile')
  report.isolation = isolation

  for (const theme of THEMES) {
    const appearance = await command('ui-appearance', { theme })
    if (appearance.theme !== theme) throw new Error(`the ${theme} theme did not apply`)
    await delay(250)
    for (const tab of PAGES) {
      const startedAt = Date.now()
      const opened = await command('open-tab', { tab })
      if (opened.activeTab !== tab) throw new Error(`open-tab ${tab} answered ${opened.activeTab}`)
      await delay(500)
      const tree = await command('ui-tree', { depth: 7 })
      writeFileSync(join(outputDirectory, `${theme}-${tab}-tree.json`), JSON.stringify(tree))
      const shot = capture(`${theme}-${tab}`, shotPid)
      report.steps.push({ theme, tab, verdict: 'PASS', durationMs: Date.now() - startedAt, shot })
      save()
      console.log(`[launch-check] ${session} ${theme} ${tab} PASS`)
    }
  }
  capture('99-before-quit', shotPid)

  const exited = new Promise((resolveExit) =>
    app.process.once('exit', (code, signal) => resolveExit({ code, signal }))
  )
  await command('app-quit')
  const exit = await Promise.race([exited, delay(15_000).then(() => null)])
  if (!exit) throw new Error('app-quit did not exit within 15 s')
  report.quit = exit
  if (exit.code !== 0 || exit.signal) {
    throw new Error(`the app did not quit cleanly: ${JSON.stringify(exit)}`)
  }
  report.verdict = 'PASS'
  console.log(
    `GPUI Linux launch check PASS (${session}, ${report.steps.length} page views); evidence in ${outputDirectory}`
  )
} catch (error) {
  report.error = String(error?.stack ?? error)
  console.error(`GPUI Linux launch check FAILED (${session}): ${error?.message ?? error}`)
  process.exitCode = 1
} finally {
  await app?.stop().catch(() => {})
  report.finishedAt = new Date().toISOString()
  save()
}
