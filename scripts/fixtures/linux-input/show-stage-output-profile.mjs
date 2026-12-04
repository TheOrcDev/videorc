// Linux proof of P394: the Show stage's output profile chips, what each
// cloud output sends as the room reported it, with the whole sentence on
// hover. The show is the harness-only `gallery-seed-show-stage program`
// fixture (no LiveKit, no cloud, no account).
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/show-stage-output-profile.mjs --out <dir>

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const CHIPS = { id: 'show-stage-output-profile' }

export const scenarios = [
  {
    id: 'p394-output-profile-chips',
    rows: [{ row: 'P394', title: 'Output profile chips (tooltip)', verb: 'hover' }],
    setup: [{ command: 'gallery-seed-show-stage', params: { kind: 'program' }, settleMs: 2500 }],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(500)
      const nodes = collectNodes(await ui.tree())
      const group = nodes.find((n) => String(n.id ?? '').includes('show-stage-output-profile'))
      const chips = nodes
        .filter((n) => /^\d+×\d+ · \d+ fps · [\d.]+ Mbps$/.test(n.label ?? ''))
        .map((n) => n.label)
      const tip = await h.hoverTooltip(CHIPS)
      return {
        checks: [
          check(
            'P394',
            group?.role === 'group' && chips.length === 2 && tip.shown && tip.text === group.label,
            `group "${group?.label ?? 'missing'}"; chips [${chips.join(', ')}]; hover: ${tip.shown ? `"${tip.text}"` : 'no tooltip'}`
          )
        ]
      }
    },
    restore: (h) => h.hoverTooltip(CHIPS),
    cleanup: [{ command: 'gallery-seed-show-stage', params: { kind: 'none' } }]
  }
]
