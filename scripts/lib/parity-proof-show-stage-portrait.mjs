// Parity proof scenarios and rows for the Show stage's portrait camera (slice R):
// - P365 a phone held upright is drawn whole over a blurred fill of itself
//
//   pnpm proof:parity --build <dir> --scenarios scripts/lib/parity-proof-show-stage-portrait.mjs \
//     --rows scripts/lib/parity-proof-show-stage-portrait.mjs --out <records dir>
//
// Fake data only: `gallery-seed-show-stage kind=portrait` opens a synthetic
// room in which Ada sends a synthetic 720×1280 camera (no network, no room).

const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }

export const SCENARIOS = [
  {
    id: 'show-stage-portrait',
    open: { tab: 'studio' },
    steps: [{ cmd: ['gallery-seed-show-stage', { kind: 'portrait' }], wait: 2500 }],
    close: [UNSEED],
    finally: [UNSEED]
  }
]

export const ROWS = [
  {
    row: 'P365',
    title: 'Show stage portrait camera drawn whole over its blurred fill',
    kind: 'text',
    states: ['show-stage-portrait'],
    label: '^Ada: upright camera, drawn whole$',
    id: 'show-stage-portrait-fill-g_ada'
  }
]
