// Linux proof of the Schedule dialog's start time (P864, plan 260 Linux
// switch): "Date and time" and the summary under it, typed into as a person
// does. The dialog opens from Destinations → Upcoming with no account (the
// YouTube form); nothing is scheduled: the dialog is cancelled.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/schedule.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const START = { name: 'Date and time', role: 'text-input' }

/** The start field's value and the lines under it (summary or error). */
async function startField(ui) {
  const raw = await ui.tree()
  let field = null
  const walk = (node, parent) => {
    if (!node || typeof node !== 'object') return
    if (!field && node.role === 'text-input' && node.label === 'Date and time') {
      field = { input: node, siblings: parent?.children ?? [] }
    }
    for (const child of node.children ?? []) walk(child, node)
  }
  walk(raw?.root ?? raw, null)
  const words = (node) => [node.label, node.value].filter(Boolean).join(' ')
  const lines = (field?.siblings ?? [])
    .filter((n) => n !== field?.input)
    .map(words)
    .filter((w) => w && w !== 'Date and time')
  const text = (field?.input?.children ?? []).map(words).join('')
  return { value: field?.input?.value ?? text, lines, all: collectNodes(raw) }
}

async function openSchedule(ui, sleep) {
  await ui.openTab('live')
  await sleep(600)
  await ui.click({ name: 'Upcoming', role: 'tab' })
  await sleep(600)
  await ui.click({ id: 'schedule-on-youtube' })
  await sleep(900)
}

const close = [{ command: 'ui-key', params: { key: 'Escape' } }]

export const scenarios = [
  {
    id: 'p864-start-and-summary',
    rows: [
      { row: 'P864', title: '"Date and time" + summary', verb: 'force-state' },
      { row: 'P864', title: 'A typed start changes the summary', verb: 'keyboard' }
    ],
    act: async (_h, { ui, sleep }) => {
      await openSchedule(ui, sleep)
      const before = await startField(ui)
      const shown = check(
        'P864',
        before.value && before.lines.length > 0,
        `the default start "${before.value}"; under it: ${before.lines.map((l) => `"${l}"`).join(', ') || 'nothing'}`
      )
      // The same format one day later (YYYY-MM-DDTHH:MM, datetime-local's).
      const at = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})$/.exec(before.value ?? '')
      if (!at) {
        return {
          checks: [
            shown,
            check('P864', false, `the start "${before.value}" is not YYYY-MM-DDTHH:MM`)
          ]
        }
      }
      const next = new Date(Date.UTC(+at[1], +at[2] - 1, +at[3] + 1, +at[4], +at[5]))
      const typed = `${next.toISOString().slice(0, 10)}T${at[4]}:${at[5]}`
      await ui.type(START, typed)
      await sleep(700)
      const after = await startField(ui)
      return {
        checks: [
          shown,
          check(
            'P864',
            after.value === typed &&
              after.lines.length > 0 &&
              after.lines.join() !== before.lines.join(),
            `typed "${typed}": the summary ${before.lines.map((l) => `"${l}"`).join(', ')} -> ${after.lines.map((l) => `"${l}"`).join(', ')}`
          )
        ]
      }
    },
    cleanup: close
  },
  {
    id: 'p864-invalid-start',
    rows: [{ row: 'P864', title: 'A start that is not a time says so', verb: 'keyboard' }],
    act: async (_h, { ui, sleep }) => {
      await openSchedule(ui, sleep)
      await ui.type(START, 'not a time')
      await sleep(700)
      const after = await startField(ui)
      return {
        checks: [
          check(
            'P864',
            after.value === 'not a time' && after.lines.length > 0,
            `typed "not a time": under it ${after.lines.map((l) => `"${l}"`).join(', ') || 'nothing'}`
          )
        ]
      }
    },
    cleanup: close
  }
]
