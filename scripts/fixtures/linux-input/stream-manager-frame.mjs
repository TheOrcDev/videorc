// Linux proof of P941: the Stream Manager opens at 1120×720; a saved frame
// of the old default (420×640, no layoutVersion) is migrated once to
// 1120×720 and saved with layoutVersion 2; its minimum width is 320 (the
// window's size hints, which a window manager holds a resize to). Window frames are saved and restored only outside smoke runs, so this
// run blanks VIDEORC_SMOKE_OUTPUT_DIR (the runner's evidence still lands in
// --out). Run the lab in X11 with floating windows (a tiled window takes the
// tiling's size, and Wayland lets no client place its window):
//
//   VIDEORC_LAB_FLOATING=1 videorc-lab --x11 -- pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/stream-manager-frame.mjs --out <dir>
//
// Sizes are read from the app (comments-window-state), the saved file, the
// lab Sway's own tree and the window's X11 size hints. Acts only inside the
// lab (`labOnlyProblem`).

import { execFileSync } from 'node:child_process'
import { readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

import { labOnlyProblem } from '../../lib/linux-headless-lab-guard.mjs'

let prefsPath = null

export function setup({ profileDir, env }) {
  // Saved frames are used only when no smoke output dir is set.
  env.VIDEORC_SMOKE_OUTPUT_DIR = ''
  prefsPath = join(profileDir, 'comments-window.json')
  writeFileSync(prefsPath, JSON.stringify({ frame: { x: 40, y: 60, width: 420, height: 640 } }))
}

const readPrefs = () => {
  try {
    return JSON.parse(readFileSync(prefsPath, 'utf8'))
  } catch {
    return null
  }
}

/** The lab Sway's Stream Manager window rect, or null. */
function swayRect() {
  const tree = JSON.parse(execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' }))
  let found = null
  const walk = (node) => {
    if (!node || found) return
    if (node.pid && node.name === 'Stream Manager') found = node.rect
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) walk(child)
  }
  walk(tree)
  return found
}

/** The window's X11 minimum size hint (WM_NORMAL_HINTS), or null. */
function x11MinSize() {
  try {
    const out = execFileSync('xprop', ['-name', 'Stream Manager', 'WM_NORMAL_HINTS'], {
      encoding: 'utf8',
      timeout: 5000
    })
    const match = /minimum size: (\d+) by (\d+)/.exec(out)
    return match ? { width: Number(match[1]), height: Number(match[2]) } : null
  } catch {
    return null
  }
}

const size = (b) => (b ? `${Math.round(b.width)}×${Math.round(b.height)}` : 'none')

export const scenarios = [
  {
    id: 'p941-stream-manager-frame',
    window: 'stream-manager',
    rows: [
      {
        row: 'P941',
        title: 'Stream Manager 1120×720; a 420×640 frame migrated once; min width 320',
        verb: 'force-state'
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      // 1. The old default, saved without layoutVersion: migrated.
      await command('comments-window-open')
      await sleep(2500)
      const migrated = await command('comments-window-state')
      const migratedSway = swayRect()
      const saved = readPrefs()
      // 2. No saved frame at all: the default.
      await command('comments-window-close')
      await sleep(1000)
      rmSync(prefsPath, { force: true })
      await command('comments-window-open')
      await sleep(2500)
      const fresh = await command('comments-window-state')
      // 3. The minimum: the window's size hints say 320 wide (what a window
      // manager holds a person's resize to). A client's own resize request
      // is not held by Sway, so a 200-wide request is recorded, not judged.
      const hint = x11MinSize()
      await command('comments-window-set-bounds', { width: 200 }).catch(() => null)
      await sleep(1500)
      const narrow = await command('comments-window-state')
      const narrowSway = swayRect()
      await command('comments-window-set-bounds', { width: 1120, height: 720 }).catch(() => null)
      // The window's tree for the record (a reopened window's first frame
      // takes a few seconds to reach the driver).
      let treeArrived = false
      for (let i = 0; i < 15 && !treeArrived; i += 1) {
        await sleep(800)
        treeArrived = await ui
          .tree({ window: 'stream-manager' })
          .then(() => true)
          .catch(() => false)
      }
      const widthOf = (state) => state?.contentBounds?.width ?? state?.bounds?.width
      const heightOf = (state) => state?.contentBounds?.height ?? state?.bounds?.height
      const isDefault = (state) =>
        Math.round(widthOf(state)) === 1120 && Math.round(heightOf(state)) === 720
      return {
        checks: [
          {
            row: 'P941',
            pass:
              isDefault(migrated) &&
              saved?.layoutVersion === 2 &&
              saved?.frame?.width === 1120 &&
              saved?.frame?.height === 720 &&
              isDefault(fresh) &&
              hint?.width === 320,
            detail: `saved 420×640 (no layoutVersion): opens ${size(migrated?.contentBounds ?? migrated?.bounds)} (Sway ${size(migratedSway)}), file now ${JSON.stringify(saved)}; no saved frame: ${size(fresh?.contentBounds ?? fresh?.bounds)}; X11 minimum size ${size(hint)}; (a client request for width 200: ${size(narrow?.contentBounds ?? narrow?.bounds)}, Sway ${size(narrowSway)}); its tree ${treeArrived ? 'arrived' : 'never arrived'}`
          }
        ]
      }
    }
  }
]
