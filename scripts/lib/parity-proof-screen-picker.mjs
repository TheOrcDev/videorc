// Windows parity proof for the Sources Screen / window picker (docs/gpui/parity.md P413, P422): searchable, with
// "Off" when a scene may have no screen (the Camera's and Microphone's word, the UI audit's U9; "None" before); the
// search field is named "Search Screen / window" and its placeholder is "Search screens and windows…" (the shots), as
// Electron's `device-picker.tsx`.
//
//   node scripts/parity-proof.mjs --build target/debug --area screen-picker \
//     --scenarios scripts/lib/parity-proof-screen-picker.mjs \
//     --rows scripts/lib/parity-proof-screen-picker.mjs --out <records dir>
//
// The picker is opened, searched and closed with Escape: nothing is picked. This Windows build lists screens only
// ("Display 1", "Display 2"), no windows, so there is no Screens / Windows split to show (it needs both, as Electron's
// `groupByKind`) and no window title is recorded. Silent.

const SOURCES = { tab: 'sources' }
const OPEN = { click: { name: 'Screen / window', role: 'combo-box' }, wait: 1200 }
// The list's own "Off", never the Camera's or Microphone's picker on the same page.
const OFF_OPTION = { role: 'list-box-option', label: 'Off' }
const CLOSE = [{ key: 'Escape', wait: 400 }]
const SEARCH = (value) => ({ cmd: ['ui-set-value', { role: 'text-input', value }], wait: 600 })

export const SCENARIOS = [
  {
    // P413: open, with its search field and Off.
    id: 'picker-open',
    open: SOURCES,
    steps: [OPEN, { check: { has: [OFF_OPTION, 'Display 1', 'Display 2'] } }],
    close: CLOSE,
    finally: CLOSE
  },
  {
    // P413: the search narrows the list.
    id: 'picker-search',
    open: SOURCES,
    steps: [
      OPEN,
      SEARCH('Display 2'),
      { check: { has: ['Display 2'], lacks: ['Display 1', OFF_OPTION] } }
    ],
    close: CLOSE,
    finally: CLOSE
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P413',
    title: '"Screen / window" picker',
    kind: 'control',
    states: ['picker-open'],
    label: '^Screen / window$',
    role: 'combo-box'
  },
  {
    row: 'P413',
    title: 'Picker option "Off"',
    kind: 'text',
    states: ['picker-open'],
    label: '^Off$',
    role: 'list-box-option'
  },
  {
    row: 'P422',
    title: 'The search field is "Search Screen / window"',
    kind: 'control',
    states: ['picker-open'],
    label: '^Search Screen / window$',
    role: 'text-input'
  },
  {
    row: 'P413',
    title: 'Search narrows to "Display 2"',
    kind: 'text',
    states: ['picker-search'],
    label: '^Display 2$',
    role: 'list-box-option'
  }
]
