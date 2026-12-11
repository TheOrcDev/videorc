// Linux proof of P422: while the device list is still on its way, the
// Sources page's screen picker says "Finding screens and windows…" (the
// launch's `devices.list` answered 25 s late through backend-mitm: run with
// --mitm).
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/sources-finding.mjs --out <dir>
//
// The check reads the window's accessibility tree.

import { collectNodes } from '../../lib/parity-proof.mjs'

const FINDING = 'Finding screens and windows…'

export const launch = { initOverrides: { 'devices.list': { delayMs: 25000 } } }

export const scenarios = [
  {
    id: 'p422-finding-screens',
    rows: [{ row: 'P422', title: 'Picker finding text', verb: 'force-state' }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('sources')
      await sleep(800)
      const nodes = collectNodes(await ui.tree()).filter((n) => n.label === FINDING)
      return {
        checks: [
          {
            row: 'P422',
            pass: nodes.length > 0,
            detail: `the device list still on its way: ${nodes.map((n) => `${n.role} "${n.label}"`).join(', ') || 'no node'}`
          }
        ]
      }
    }
  }
]
