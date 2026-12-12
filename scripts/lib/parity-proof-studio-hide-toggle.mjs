// Windows parity proof for the Studio's Hide screen toggle (docs/gpui/parity.md P330): Hide screen becomes Show screen
// once the backend answers hidden, Show screen puts it back, and a refused hide says so in a toast.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area studio-hide-toggle \
//     --scenarios scripts/lib/parity-proof-studio-hide-toggle.mjs \
//     --rows scripts/lib/parity-proof-studio-hide-toggle.mjs
//
// The backend proxy (`--mitm`) answers `screen.hide`, `screen.show` and `screen.privacy.get`, so the screen is never
// really hidden; nothing records or goes live.

const HIDDEN = { hidden: true, generation: 1, since: '2026-12-11T07:00:00.000Z', reason: 'you' }
const SHOWN = { hidden: false, generation: 2 }
const answer = (payload) => ({ ok: true, payload })
const HIDE = { click: { name: 'Hide screen', role: 'button' }, wait: 900 }
const SHOW = { click: { name: 'Show screen', role: 'button' }, wait: 900 }
const answerHidden = {
  mitm: { 'screen.hide': answer(HIDDEN), 'screen.privacy.get': answer(HIDDEN) },
  wait: 100
}
const answerShown = {
  mitm: { 'screen.show': answer(SHOWN), 'screen.privacy.get': answer(SHOWN) },
  wait: 100
}
const CLEAR = [
  { mitmClear: true, wait: 100 },
  { cmd: ['studio-screen-privacy-seed', { clear: true }], optional: true, wait: 400 }
]

export const SCENARIOS = [
  {
    id: 'hs-hidden',
    open: { tab: 'studio' },
    steps: [answerHidden, HIDE, { check: { has: [{ role: 'button', label: 'Show screen' }] } }],
    close: [answerShown, SHOW],
    finally: CLEAR
  },
  {
    id: 'hs-shown-again',
    open: { tab: 'studio' },
    steps: [
      answerHidden,
      HIDE,
      { check: { has: [{ role: 'button', label: 'Show screen' }] } },
      answerShown,
      SHOW,
      { check: { has: [{ role: 'button', label: 'Hide screen' }] } }
    ],
    close: [],
    finally: CLEAR
  },
  {
    id: 'hs-refused',
    open: { tab: 'studio' },
    steps: [
      {
        mitm: {
          'screen.hide': {
            ok: false,
            error: { code: 'proof', message: 'Proof: the hide was refused.' }
          }
        },
        wait: 100
      },
      { click: { name: 'Hide screen', role: 'button' }, wait: 200 }
    ],
    close: [],
    finally: CLEAR,
    // The toast leaves after a few seconds.
    settleMs: 300
  }
]

const text = (title, states, label, role = null) => ({
  row: 'P330',
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

export const ROWS = [
  text('Hidden: "Show screen"', ['hs-hidden'], '^Show screen$', 'button'),
  text('Shown again: "Hide screen"', ['hs-shown-again'], '^Hide screen$', 'button'),
  text('A refused hide toasts', ['hs-refused'], '^Couldn.t hide your screen')
]
