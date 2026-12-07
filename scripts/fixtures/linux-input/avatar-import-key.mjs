// Linux proof of P1108: in the Alive look, the I key imports moves: the
// folder picker opens (the portal's "Open Folder") and the button reads "Importing…"
// until it closes. The picker is the desktop portal's: run the lab with its
// own xdg-desktop-portal (portal-lab.sh: the GTK backend on the lab's D-Bus
// and Wayland, so the chooser opens inside the lab's Sway, never the
// desktop). The chooser is closed (cancelled), nothing is imported. Fails
// closed: it acts only inside the lab; the chooser is read from the lab's
// own Sway, and shot window-only.
//
//   videorc-lab --size 1920x2800 -- portal-lab.sh <out> pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/avatar-import-key.mjs --out <dir>

import { execFileSync } from 'node:child_process'
import { join } from 'node:path'

import { collectNodes } from '../../lib/parity-proof.mjs'
import { labOnlyProblem } from '../../lib/linux-headless-lab-guard.mjs'

const outDir = (() => {
  const at = process.argv.indexOf('--out')
  return at > 0 ? process.argv[at + 1] : null
})()
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)

/** The lab Sway's windows' titles, for a failure's record. */
function swayTitles() {
  const tree = JSON.parse(execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' }))
  const out = []
  const walk = (node) => {
    if (!node) return
    if (node.pid) out.push(`${node.name} (${node.app_id ?? node.window_properties?.class ?? '?'})`)
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) walk(child)
  }
  walk(tree)
  return out
}

/** The lab Sway's window of app `appId` (its rect), or null. */
function swayWindow(appId) {
  const tree = JSON.parse(execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8' }))
  let found = null
  const walk = (node) => {
    if (!node || found) return
    if (node.pid && node.app_id === appId) found = node
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) walk(child)
  }
  walk(tree)
  return found
}

export const scenarios = [
  {
    id: 'p1108-import-key',
    rows: [{ row: 'P1108', title: 'Key "I" in the Alive view imports moves', verb: 'press' }],
    act: async (_h, { ui, sleep, command }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      await ui.openTab('library')
      await sleep(400)
      await ui.openTab('avatar', { subTab: 'profile' })
      await sleep(1500)
      let tree = await ui.tree()
      const alive = find(tree, (n) => n.role === 'radio-button' && n.label === 'Alive')
      const importButton = find(tree, (n) => n.label === 'Import moves…')
      // Focus inside the Look's body, then I, as a person types it.
      await command('ui-focus', { label: 'Avatar preview', role: 'button' })
      await sleep(300)
      await command('ui-key', { key: 'i' })
      let chooser = null
      for (let i = 0; i < 20 && !chooser; i += 1) {
        await sleep(500)
        // The portal's GTK chooser ("Open Folder").
        chooser = swayWindow('xdg-desktop-portal-gtk')
      }
      const windows = swayTitles()
      tree = await ui.tree()
      const importing = find(tree, (n) => n.label === 'Importing…')
      let shot = null
      if (chooser && outDir) {
        const { x, y, width, height } = chooser.rect
        shot = join(outDir, 'p1108-import-chooser.png')
        execFileSync('grim', ['-g', `${x},${y} ${width}x${height}`, shot], { timeout: 10_000 })
      }
      // Cancel: the chooser closed (the lab Sway closes it, as its close
      // button does); the portal answers cancelled.
      if (chooser) {
        execFileSync('swaymsg', ['[app_id="xdg-desktop-portal-gtk"]', 'kill'], { timeout: 5000 })
      }
      let back = null
      for (let i = 0; i < 20 && !back; i += 1) {
        await sleep(500)
        back = find(await ui.tree(), (n) => n.label === 'Import moves…' && n.enabled)
      }
      return {
        checks: [
          {
            row: 'P1108',
            pass: Boolean(alive && importButton && chooser && importing && back),
            detail: `look ${said(alive)}, ${said(importButton)}; I pressed: chooser ${chooser ? `"${chooser.name}" ${chooser.rect.width}×${chooser.rect.height}` : 'none'}, ${said(importing)}; cancelled: ${said(back)}${shot ? '; shot p1108-import-chooser.png' : ''}; lab windows: ${windows.join(', ')}`
          }
        ]
      }
    }
  }
]
