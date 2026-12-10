// Parity proof scenarios and rows for the Studio's Preview stage (P124-P147, the lines not proved yet on Windows):
// the closed card and its two homes, the Preview shortcut, the docked row (Pop out, Close), the floating card (Show
// here, Bring to front, Close Preview, Keep on top of other apps) and the Show stage's card while the room is open.
//
//   pnpm proof:parity --mitm --build <dir> --area preview-stage \
//     --scenarios scripts/lib/parity-proof-preview-stage.mjs \
//     --rows scripts/lib/parity-proof-preview-stage.mjs --out <records dir>
//
// The Preview is the proof profile's own: closed (the proof launch keeps it closed). Each state shows it here, opens it
// with the Preview shortcut or in its own window, or opens a synthetic room (the debug `gallery-seed-show-stage`: no
// LiveKit, no network), and closes it again. Bring to front and Keep on top are never pressed: the floating window
// opens beside the main one and closes again.

const STUDIO = { tab: 'studio' }
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
// With nothing focused the shell's keys don't arrive (the window has no focused element to dispatch from): Tab first.
const KEY = [
  { key: 'Tab', wait: 400 },
  { key: 'p', mods: ['cmd'], wait: 2500 }
]
const click = (name, role = 'button', wait = 2500) => ({ click: { name, role }, wait })
const opt = (name, role = 'button', wait = 1500) => ({ click: { name, role }, opt: true, wait })
// Back to closed, from wherever the state left it.
const SHUT = [opt('Close Preview'), opt('Close'), SCROLL_TOP]
const seed = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 2000 })
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 800 }
const state = (id, steps, close = SHUT, fin = SHUT) => ({
  id,
  open: STUDIO,
  steps: [SCROLL_TOP, ...steps],
  close,
  finally: fin
})

export const SCENARIOS = [
  // P124-P126: closed.
  state('ps-closed', [], [], []),
  // P134, P139, P140: Show here docks it.
  state('ps-docked', [click('Show here')]),
  // P127: the Preview shortcut opens the Preview where it was (docked), and closes it.
  state('ps-key-opens', KEY),
  state('ps-key-closes', [click('Show here'), ...KEY], [], SHUT),
  // P128-P132: Open in its own window, the floating card.
  state('ps-floating', [click('Open in its own window', 'button', 3500)]),
  // P147: the room is open; the Show stage replaces the Preview.
  state('ps-room', [seed('open')], [], [UNSEED])
]

const control = (row, title, states, label, role, extra = {}) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role,
  ...extra
})
const text = (row, title, states, label, role = null, extra = {}) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role,
  ...extra
})
const CLOSED = ['ps-closed']
const DOCKED = ['ps-docked']
const FLOATING = ['ps-floating']

export const ROWS = [
  text('P124', '"Preview is closed"', CLOSED, '^Preview is closed$'),
  text('P124', 'Detail', CLOSED, '^Show it here or in its own window'),
  control('P125', '"Show here"', CLOSED, '^Show here', 'button'),
  control('P126', '"Open in its own window"', CLOSED, '^Open in its own window', 'button'),
  text('P127', 'Ctrl+P closes', ['ps-key-closes'], '^Preview is closed$'),
  control('P127', 'Ctrl+P opens again: "Pop out"', ['ps-key-opens'], '^Pop out$', 'button'),
  text(
    'P128',
    '"Preview is open in its own window"',
    FLOATING,
    '^Preview is open in its own window$'
  ),
  control('P129', '"Show here"', FLOATING, '^Show here$', 'button'),
  control('P130', '"Bring to front"', FLOATING, '^Bring to front$', 'button'),
  control('P131', '"Close Preview"', FLOATING, '^Close Preview$', 'button'),
  control('P132', '"Keep on top of other apps"', FLOATING, '^Keep on top of other apps$', 'switch'),
  control('P139', '"Pop out"', DOCKED, '^Pop out$', 'button'),
  control('P140', '"Close"', DOCKED, '^Close$', 'button'),
  text(
    'P147',
    '"The Show stage replaces the Preview…"',
    ['ps-room'],
    '^The Show stage replaces the Preview while the room is open\\.$'
  ),
  control('P147', '"Close the room"', ['ps-room'], '^Close the room$', 'button')
]
