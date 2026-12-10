// Windows parity proof for the Captions page's plan lock (docs/gpui/parity.md P629): signed out,
// cloud captions are a Premium feature, the controls are off, and "View Premium" offers the plan.
// It is never pressed (it opens the web). The unlocked page is `parity-proof-captions.mjs`.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area captions-locked \
//     --scenarios scripts/lib/parity-proof-captions-locked.mjs \
//     --rows scripts/lib/parity-proof-captions-locked.mjs

export const SCENARIOS = [
  {
    id: 'cap-locked',
    open: { tab: 'captions' },
    steps: [],
    expect: [/is a Videorc Premium feature/, 'View Premium'],
    close: []
  }
]

export const ROWS = [
  {
    row: 'P629',
    title: 'Lock alert',
    kind: 'text',
    states: ['cap-locked'],
    label: 'is a Videorc Premium feature',
    role: null
  },
  {
    row: 'P629',
    title: '"View Premium"',
    kind: 'control',
    states: ['cap-locked'],
    label: '^View Premium$',
    role: 'button'
  }
]
