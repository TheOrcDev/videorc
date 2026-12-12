// Windows parity proof for the Stream Manager's Sidekick command cards (docs/gpui/parity.md P993, P995): a command
// waiting for a yes ("Show this comment on stream?" with Show, "Remember this?" with Save, "Sidekick asks first" with
// Yes, each with Cancel), and the window keys that answer the topmost card (Enter its first button; Esc, Backspace and
// Delete its Cancel).
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sm-confirm \
//     --scenarios scripts/lib/parity-proof-sm-confirm.mjs \
//     --rows scripts/lib/parity-proof-sm-confirm.mjs
//
// The cards are the debug `stream-manager-cards-composer-seed` (Sidekick live, its `confirmCommand` in the chooser's
// place). A key's answer goes to the backend proxy (`--mitm`), which answers only the method that key must call with
// the command closed, so the card goes only if the key called the right method (anything else reaches the real backend,
// which knows no such command, and the card stays). The digit keys that choose on a chooser are not pressed: nothing
// here may press a sound, and `cards::card_key_answer`'s unit tests cover them. Nothing goes live.

const OPEN_SM_WIDE = [
  { cmd: ['comments-window-open'], wait: 350 },
  { cmd: ['comments-window-set-bounds', { x: 100, y: 80, width: 1120, height: 700 }], wait: 300 }
]
const CLEAR_SM = [
  { mitmClear: true },
  { cmd: ['stream-manager-cards-composer-seed', { clear: true }], optional: true, wait: 250 }
]
const SEED = (kind) => ({
  cmd: [
    'stream-manager-cards-composer-seed',
    {
      clear: true,
      rightPane: 'sidekick',
      sidekick: { status: 'listening', live: true, cards: true, confirmCommand: kind }
    }
  ],
  wait: 600
})
// The state the backend sends once the command is answered: the same command, `done` or `cancelled`, newer than the
// card's (a state without a command keeps the open one: `apply_cohost_state`).
const answered = (status) => ({
  ok: true,
  payload: {
    sessionId: 'seed-session-1',
    status: 'listening',
    command: {
      id: 'seed-cmd-2',
      heard: 'show the comment from coders',
      kind: 'highlight',
      status,
      message: '',
      at: '2099-01-01T00:00:00.000Z'
    }
  }
})
const HIGHLIGHT = 'Show this comment on stream?'

const look = (id, kind) => ({
  id,
  window: 'stream-manager',
  steps: [...OPEN_SM_WIDE, SEED(kind)],
  close: [],
  finally: CLEAR_SM
})
// `key` answers the card through `method` and nothing else.
// The keys go to the Stream Manager window (`windowSteps`); the main window waits on Output, where none of them acts.
const answer = (id, key, method, status) => ({
  id,
  open: { tab: 'recording' },
  window: 'stream-manager',
  // Opened afresh each look, so the window itself has the keyboard (the Tab walk leaves it on a control, where only
  // Esc answers a card).
  steps: [
    { cmd: ['comments-window-close'], optional: true, wait: 500 },
    ...OPEN_SM_WIDE,
    SEED('highlight')
  ],
  windowSteps: [
    { check: { has: [HIGHLIGHT], timeoutMs: 3000 }, wait: 0 },
    { mitm: { [method]: answered(status) }, wait: 100 },
    { key, wait: 300 },
    { check: { lacks: [HIGHLIGHT], timeoutMs: 3000 }, wait: 0 }
  ],
  close: [],
  finally: CLEAR_SM
})

export const SCENARIOS = [
  look('smc-highlight', 'highlight'),
  look('smc-remember', 'remember'),
  look('smc-act', 'act'),
  answer('smc-enter', 'Enter', 'cohost.command.confirm', 'done'),
  answer('smc-escape', 'Escape', 'cohost.command.cancel', 'cancelled'),
  answer('smc-backspace', 'Backspace', 'cohost.command.cancel', 'cancelled'),
  answer('smc-delete', 'Delete', 'cohost.command.cancel', 'cancelled')
]

const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})
const control = (row, title, states, label) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role: 'button'
})

export const ROWS = [
  text(
    'P995',
    'Show this comment on stream?',
    ['smc-highlight'],
    '^Show this comment on stream\\?$'
  ),
  text('P995', 'Its question', ['smc-highlight'], "^Show coders_x's comment\\?$"),
  control('P995', '"Show"', ['smc-highlight'], '^Show$'),
  control('P995', '"Cancel"', ['smc-highlight', 'smc-remember', 'smc-act'], '^Cancel$'),
  text('P995', 'Remember this?', ['smc-remember'], '^Remember this\\?$'),
  control('P995', '"Save"', ['smc-remember'], '^Save$'),
  text('P995', 'Sidekick asks first', ['smc-act'], '^Sidekick asks first$'),
  control('P995', '"Yes"', ['smc-act'], '^Yes$'),
  // Each key's state is reached only once the command card is gone; the removal card under it stays, so the key
  // went to the topmost card (the command) and nowhere else.
  ...[
    ['smc-enter', 'Enter answers its Show'],
    ['smc-escape', 'Esc answers its Cancel'],
    ['smc-backspace', 'Backspace answers its Cancel'],
    ['smc-delete', 'Delete answers its Cancel']
  ].map(([state, title]) =>
    text('P993', title, [state], "^Remove quinn_x's message from Twitch\\?$")
  )
]
