// Windows parity proof for first-run setup's offline alert (docs/gpui/parity.md P1486): on Where you stream, while
// the engine reconnects, setup says so and its sign-in controls are off.
//
//   node scripts/parity-proof.mjs --build target/debug --area first-run-offline \
//     --scenarios scripts/lib/parity-proof-first-run-offline.mjs \
//     --rows scripts/lib/parity-proof-first-run-offline.mjs --out <records dir>
//
// The engine is never stopped: the debug `open-tab {dialog: "first-run", offline: true}` draws setup as if it were
// reconnecting, over a connected backend. X's Sign in (the one row this build can sign in) is off, and on again once
// back online; it is never pressed. Setup is left with Skip setup. Silent.

const STUDIO = { tab: 'studio' }
const OPEN = (offline) => ({
  cmd: [
    'open-tab',
    { ...STUDIO, dialog: 'first-run', step: 'destinations', goal: 'stream', offline }
  ],
  wait: 1200
})
const ALERT = 'Videorc is reconnecting. These controls come back in a moment.'
const LEAVE = [
  OPEN(false),
  { click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 400 },
  { cmd: ['open-tab', STUDIO], optional: true, wait: 300 }
]

export const SCENARIOS = [
  {
    // P1486: reconnecting, so the alert shows and the rows' sign-ins are off.
    id: 'fr-offline',
    open: STUDIO,
    steps: [OPEN(true), { check: { has: [ALERT], disabled: ['X: Sign in…'] } }],
    close: LEAVE,
    finally: LEAVE
  },
  {
    // P1486: back online, the alert is gone.
    id: 'fr-online',
    open: STUDIO,
    steps: [OPEN(false), { check: { lacks: [ALERT], enabled: ['X: Sign in…'] } }],
    close: LEAVE,
    finally: LEAVE
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P1486',
    title: 'Offline alert',
    kind: 'text',
    states: ['fr-offline'],
    label: '^Videorc is reconnecting\\. These controls come back in a moment\\.$'
  }
]
