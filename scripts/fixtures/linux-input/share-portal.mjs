// Linux proof that "Share a screen" says why the desktop portal's entries
// can't be picked when no portal can share the screen (the lab's session bus
// has none): both entries listed and off, with the backend's reason under
// them. The room is the harness-only `gallery-seed-show-stage` fixture.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/share-portal.mjs --out <dir>

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')

export const scenarios = [
  {
    id: 'share-portal-unavailable',
    rows: [{ row: 'SHARE-PORTAL', title: 'Portal entries off, with why', verb: 'click' }],
    setup: [{ command: 'gallery-seed-show-stage', params: { kind: 'open' }, settleMs: 2500 }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(500)
      await ui.click({ id: 'show-stage-share' })
      await sleep(2000)
      const nodes = collectNodes(await ui.tree())
      const entries = nodes.filter(
        (n) => n.role === 'button' && /^(Screen|Window) \(portal\)$/.test(n.label ?? '')
      )
      const reason = nodes.find((n) => n.role === 'status' && /portal/i.test(n.label ?? ''))
      const empty = nodes.find((n) => /^Nothing to share/.test(n.label ?? ''))
      return {
        checks: [
          check(
            'SHARE-PORTAL',
            entries.length === 2 && entries.every((n) => n.enabled === false) && reason && !empty,
            `entries [${entries.map((n) => `${n.label}${n.enabled === false ? ' (off)' : ''}`).join(', ')}]; ${said(reason)}; empty line ${said(empty)}`
          )
        ]
      }
    },
    cleanup: [
      { command: 'ui-key', params: { key: 'Escape' } },
      { command: 'gallery-seed-show-stage', params: { kind: 'none' } }
    ]
  }
]
