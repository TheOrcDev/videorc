// Linux proof of P1301's drop: an image file dragged in from another desktop
// app onto Images → Takeovers imports it as a takeover, as "Import images…"
// does. Real X11 drag and drop (XDND) between two windows of the lab's own
// Xwayland: `x11-drag.py source` is a GTK window offering the file as
// text/uri-list, and `x11-drag.py drag` presses, moves and releases the
// pointer through XTEST on that display only. The file is a fixture PNG the
// run writes; nothing outside the run's profile changes. Acts only inside the
// lab (`labOnlyProblem`, and the helper refuses any display but the lab's).
//
//   videorc-lab --x11 --size 2800x2800 -- pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/takeover-drop.mjs --out <dir>
//
// The takeover's row is read from the window's accessibility tree.

import { execFileSync, spawn } from 'node:child_process'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { labOnlyProblem } from '../../lib/linux-headless-lab-guard.mjs'

const HELPER = fileURLToPath(new URL('./x11-drag.py', import.meta.url))
const FILE_STEM = 'lab-takeover-drop'
const outDir = (() => {
  const at = process.argv.indexOf('--out')
  return at > 0 ? process.argv[at + 1] : null
})()

/** Every node of the raw tree (with bounds). */
function rawNodes(tree) {
  const out = []
  const walk = (node) => {
    if (!node || typeof node !== 'object') return
    out.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return out
}

/** The lab Sway's X11 window whose title includes `title`: where its content starts. */
function swayWindow(title) {
  const tree = JSON.parse(execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' }))
  let found = null
  const walk = (node) => {
    if (!node || found) return
    if (node.pid && String(node.name ?? '').includes(title)) found = node
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) walk(child)
  }
  walk(tree)
  if (!found) return null
  const { rect, window_rect: inner } = found
  return { x: rect.x + inner.x, y: rect.y + inner.y, width: inner.width, height: inner.height }
}

// A takeover's row: its name is drawn text with no node of its own, so a
// row is counted by its own "Delete takeover" button (the shot shows the
// name, "Lab Takeover Drop").
const takeoverRows = (tree) =>
  rawNodes(tree).filter((n) => n.role === 'button' && n.label === 'Delete takeover')

export const scenarios = [
  {
    id: 'p1301-drop-from-desktop',
    rows: [
      {
        row: 'P1301',
        title: 'Takeovers: an image file dragged in from the desktop imports',
        verb: 'drag'
      }
    ],
    act: async (_h, { ui, sleep }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      if (!process.env.DISPLAY || !process.env.LAB_X_NUM)
        throw new Error('refused: run the lab with --x11 (the drag is XDND on its Xwayland)')
      const file = join(outDir, `${FILE_STEM}.png`)
      execFileSync('python3', ['-I', HELPER, 'png', file])
      await ui.openTab('library')
      await sleep(400)
      await ui.openTab('assets')
      await sleep(2000)
      let tree = await ui.tree()
      const before = takeoverRows(tree).length
      const importButton = rawNodes(tree).find(
        (n) => n.role === 'button' && /^Import images/.test(n.label ?? '')
      )
      const section = rawNodes(tree).find((n) => n.label === 'Takeovers' && n.bounds)
      const app = swayWindow('Videorc')
      // The other desktop app, holding the file.
      const source = spawn('python3', ['-I', HELPER, 'source', file], {
        stdio: ['ignore', 'pipe', 'pipe']
      })
      let sourceLog = ''
      source.stdout.on('data', (chunk) => (sourceLog += chunk))
      source.stderr.on('data', (chunk) => (sourceLog += chunk))
      let from = null
      for (let i = 0; i < 40 && !from; i += 1) {
        await sleep(250)
        if (sourceLog.includes('source ready')) from = swayWindow('Lab drag source')
      }
      // Sway retiles when the source opens: the app's place, again.
      const appNow = swayWindow('Videorc')
      tree = await ui.tree()
      const target = importButton
        ? rawNodes(tree).find((n) => n.role === 'button' && /^Import images/.test(n.label ?? ''))
        : null
      const at =
        appNow && target?.bounds
          ? {
              x: appNow.x + target.bounds.x - 160,
              y: appNow.y + target.bounds.y + target.bounds.height / 2
            }
          : null
      let dropped = ''
      if (from && at) {
        dropped = execFileSync(
          'python3',
          [
            '-I',
            HELPER,
            'drag',
            String(from.x + from.width / 2),
            String(from.y + from.height / 2),
            String(at.x),
            String(at.y)
          ],
          { encoding: 'utf8', timeout: 30_000 }
        ).trim()
      }
      let rows = []
      for (let i = 0; i < 30 && rows.length <= before; i += 1) {
        await sleep(500)
        rows = takeoverRows(await ui.tree())
      }
      source.kill('SIGTERM')
      const imported = rows.length > before
      return {
        checks: [
          {
            row: 'P1301',
            pass: Boolean(importButton && section && from && at && imported),
            detail: `Takeovers ${section ? 'shown' : 'not found'}, ${importButton ? `"${importButton.label}"` : 'no import button'}; the app at ${JSON.stringify(app)} then ${JSON.stringify(appNow)}; the drag source at ${JSON.stringify(from)}; ${dropped || 'no drag'} (beside "Import images…" in Takeovers' header); takeover rows: ${before} before the drop, ${rows.length} after (the new one is "Lab Takeover Drop" in the shot); source: ${sourceLog.trim().split('\n').join(' / ')}`
          }
        ]
      }
    }
  }
]
