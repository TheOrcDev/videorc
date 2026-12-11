// Linux proof of what the app reads once at launch (plan 260, Linux
// switch): P454 a scene library from a newer Videorc is read-only ("Update
// Videorc to change your scenes."), P456 the Scene list's library error line,
// and P206 the microphone's takeover hold hint (a screen takeover is up when
// the app starts). Both are launch reads, answered through backend-mitm: run
// with --mitm.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/scenes-readonly-takeover.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)
const READ_ONLY = 'Update Videorc to change your scenes.'
const NEWER = 'Update Videorc to open these scenes. Your saved data is preserved.'
const HOLD_HINT = 'Your microphone comes back on when the takeover ends.'

export const launch = {
  initOverrides: {
    // A library written by a newer Videorc (version 3).
    'ui.settings.get': {
      patch: { entries: { 'videorc.scenes.v2': JSON.stringify({ version: 3, scenes: [] }) } }
    },
    // A screen takeover is up as the app starts.
    'screens.active': {
      ok: true,
      payload: {
        id: 'lab-takeover',
        name: 'Be right back',
        imagePath: '/nonexistent/lab-takeover.png',
        thumbnailPath: null,
        sortOrder: 0,
        status: 'ready',
        createdAt: '2026-12-05T10:00:00Z',
        updatedAt: '2026-12-05T10:00:00Z'
      }
    }
  }
}

export const scenarios = [
  {
    id: 'p206-takeover-hold-hint',
    rows: [{ row: 'P206', title: 'Takeover hold hint', verb: 'force-state' }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(1500)
      const tree = await ui.tree()
      const hint = find(tree, (n) => n.label === HOLD_HINT)
      const badge = find(tree, (n) => n.label === 'Muted for takeover')
      return {
        checks: [
          check('P206', hint, `a takeover up at launch: ${said(hint)}; header ${said(badge)}`)
        ]
      }
    }
  },
  {
    id: 'p454-p456-read-only-library',
    rows: [
      {
        row: 'P454',
        title: 'Disabled reason "Update Videorc to change your scenes."',
        verb: 'hover'
      },
      { row: 'P456', title: 'Scene library error line', verb: 'force-state' }
    ],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('layout')
      await sleep(1500)
      const tree = await ui.tree()
      const error = find(tree, (n) => n.label === NEWER)
      const add = find(tree, (n) => n.label === 'Add scene…')
      let tip = await h.hoverTooltip({ name: 'Add scene…', role: 'button' }, { timeoutMs: 4000 })
      if (!tip.shown) {
        await ui.openTab('studio')
        await sleep(1200)
        tip = await h.hoverTooltip({ id: 'scene-add-reason' }, { timeoutMs: 4000 })
      }
      return {
        checks: [
          check(
            'P454',
            tip.text === READ_ONLY,
            `${said(add)} (${add?.enabled ? 'enabled' : 'disabled'}); tooltip ${tip.shown ? `"${tip.text}"` : 'none'}`
          ),
          check('P456', error, `a version 3 library: ${said(error)}`)
        ]
      }
    },
    restore: async (h, { ui }) => {
      await ui.openTab('layout')
      await h.hoverTooltip({ name: 'Add scene…', role: 'button' }, { timeoutMs: 3000 })
    }
  }
]
