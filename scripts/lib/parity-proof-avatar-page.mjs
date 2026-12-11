// Windows parity proof for the Avatar page's shell (docs/gpui/parity.md P1049-P1054), its Name and personality
// section (P1094-P1101), Reactions (P1127, P1128) and Motion (P1130-P1132): the page key, the Profile and Greetings
// tabs, the status row (the avatar's name and where viewers see it), Place on Scene with its key, the "isn't on stream
// yet" note, the Alive creator taking Profile's place while it is open; the name, Start over with its question, the
// bubble style with its zoom, Personality and About you, and a refused save's alert; the reaction lists and selects;
// and the Motion slider with its ticks, Sleep after and Breathing.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area avatar-page \
//     --scenarios scripts/lib/parity-proof-avatar-page.mjs \
//     --rows scripts/lib/parity-proof-avatar-page.mjs
//
// Profile only: Greetings plays sounds and is never opened. The note's state is the backend proxy's answer to
// `overlays.layout.get` with the avatar off stream, read again on a pushed `account.changed`, and read for real again
// after. The creator is the debug `studio-avatar-parity-seed`, cleared after. Start over and the bubble zoom are opened
// and closed with Escape. Place on Scene, Try (P1129), the ticks and the other avatar controls are never pressed,
// nothing is typed, and nothing is made, saved or spent.

const AVATAR = { tab: 'avatar' }
const ESC = { key: 'Escape', wait: 400 }
const REREAD = { event: 'account.changed', payload: {}, wait: 1500 }
const SEED = 'studio-avatar-parity-seed'
const CLEAR_SEED = { cmd: [SEED, { clear: true }], optional: true, wait: 300 }
const OFF_STREAM = {
  mitm: {
    'overlays.layout.get': { patch: { buddy: { showOnStream: false, showInRecording: true } } }
  }
}
const READY_GATE = {
  signedIn: true,
  entitled: true,
  consented: true,
  capabilities: {
    cohost: {
      avatar: { enabled: true, remainingToday: 12 },
      pet: { enabled: true, creationsRemainingThisMonth: 2, monthlyLimit: 3 },
      buddyLibrary: { limit: 10, count: 1 }
    }
  }
}

export const SCENARIOS = [
  // P1049: the page key, from Settings. The proof profile has no Guests row, so Avatar is the seventh page (Ctrl+7;
  // Ctrl+8 while Guests has its row). The page key puts the focus on the page's title.
  {
    id: 'av-key',
    open: { tab: 'settings' },
    steps: [
      { key: '7', mods: ['cmd'], wait: 1000 },
      { check: { focused: 'heading Avatar', timeoutMs: 4000 } }
    ],
    close: [],
    finally: []
  },
  // P1050-P1052: Profile as the proof profile has it.
  { id: 'av-profile', open: AVATAR, steps: [], close: [], finally: [] },
  // P1101: a save the backend refuses shows the section's alert. The proxy answers `cohost.settings.set`, so nothing is
  // written; the typed letter is taken back after.
  {
    id: 'av-save-error',
    open: AVATAR,
    steps: [
      {
        mitm: {
          'cohost.settings.set': {
            ok: false,
            error: { code: 'io', message: 'Proof: the store refused.' }
          }
        }
      },
      { type: { selector: { name: 'Name', role: 'text-input' }, text: 'x' }, wait: 300 },
      { key: 'Enter', wait: 1200 }
    ],
    close: [],
    finally: [
      { mitmClear: true, wait: 100 },
      { cmd: ['ui-focus', { label: 'Name', role: 'text-input' }], optional: true, wait: 200 },
      { key: 'End', wait: 100 },
      { key: 'Backspace', wait: 200 },
      { key: 'Enter', wait: 800 }
    ]
  },
  // P1096: Start over asks first (kept).
  {
    id: 'av-start-over',
    open: AVATAR,
    steps: [{ click: { id: 'avatar-start-over', role: 'button' }, wait: 600 }],
    close: [ESC],
    finally: [ESC]
  },
  // P1098: Zoom in on the bubble opens the larger Bubble picker.
  {
    id: 'av-bubble-zoom',
    open: AVATAR,
    steps: [{ click: { name: 'Zoom in on the bubble', role: 'button' }, wait: 600 }],
    close: [ESC],
    finally: [ESC]
  },
  // P1127, P1128, P1130-P1132: Reactions and Motion, at the page's foot.
  {
    id: 'av-motion',
    open: AVATAR,
    steps: [{ scroll: { dy: 6000 }, wait: 600 }],
    close: [],
    finally: [{ scroll: { dy: -6000 }, wait: 300 }]
  },
  // P1053: the avatar off stream: the note under the row.
  {
    id: 'av-off-stream',
    open: AVATAR,
    steps: [OFF_STREAM, REREAD],
    close: [],
    finally: [{ mitmClear: true }, REREAD]
  },
  // P1054: the Alive creator over Profile; the status row is gone while it is open.
  {
    id: 'av-creator',
    open: AVATAR,
    steps: [
      { cmd: [SEED, { ...READY_GATE, creator: { open: true, reference: 'persona' } }], wait: 500 },
      { check: { lacks: ['Place on Scene'], timeoutMs: 4000 } }
    ],
    close: [],
    finally: [CLEAR_SEED]
  }
]

const control = (row, title, states, label, role) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

const PROFILE = ['av-profile']
const MOTION = ['av-motion']

export const ROWS = [
  text('P1049', 'Ctrl+8 opens Avatar', ['av-key'], '^Avatar$', 'heading'),
  control('P1050', 'Tab "Profile"', PROFILE, '^Profile$', 'tab'),
  control('P1050', 'Tab "Greetings"', PROFILE, '^Greetings$', 'tab'),
  text('P1051', "The avatar's name", PROFILE, '^Flint$', 'label'),
  text('P1051', 'Where viewers see it', PROFILE, '^(On stream|In recordings|Not on stream)'),
  control('P1052', '"Place on Scene"', PROFILE, '^Place on Scene', 'button'),
  text('P1052', 'Its key', PROFILE, '^Ctrl\\+3$'),
  text(
    'P1053',
    'The note',
    ['av-off-stream'],
    " isn't on stream yet\\. In Stream Manager, turn on "
  ),
  text('P1054', 'The creator in its place', ['av-creator'], '^Create an Alive avatar$', 'label'),
  text('P1094', 'Section "Name and personality"', PROFILE, '^Name and personality$', 'heading'),
  text('P1094', 'Its line', PROFILE, '^Name it, give it a personality and tell it about you\\.'),
  control('P1095', '"Name"', PROFILE, '^Name$', 'text-input'),
  text('P1101', 'Save error alert', ['av-save-error'], '^Couldn.t save', 'alert'),
  control('P1096', '"Start over"', PROFILE, '^Start over$', 'button'),
  text('P1096', 'The question', ['av-start-over'], '^Start over with a new avatar\\?$', 'dialog'),
  control('P1096', 'Its "Keep …"', ['av-start-over'], '^Keep ', 'button'),
  control('P1096', 'Its "Start over"', ['av-start-over'], '^Start over$', 'button'),
  text('P1097', 'Its label "Bubble"', PROFILE, '^Bubble$'),
  control('P1097', '"Speech"', PROFILE, '^Speech$', 'radio-button'),
  control('P1097', '"Thought"', PROFILE, '^Thought$', 'radio-button'),
  control('P1097', '"Shout"', PROFILE, '^Shout$', 'radio-button'),
  control('P1098', '"Zoom in on the bubble"', PROFILE, '^Zoom in on the bubble$', 'button'),
  text('P1098', 'The "Bubble" dialog', ['av-bubble-zoom'], '^Bubble$', 'dialog'),
  control('P1099', '"Personality"', PROFILE, '^Personality$', 'multiline-text-input'),
  text('P1099', 'Its line', PROFILE, ' Its answers and remarks are written in this voice\\.$'),
  text('P1099', 'Its counter', PROFILE, '^\\d+/\\d+$'),
  control('P1099', 'An example chip', PROFILE, '^Cheerful goblin merchant$', 'button'),
  control('P1100', '"About you"', PROFILE, '^About you$', 'multiline-text-input'),
  text('P1100', 'Its line', PROFILE, "^Sidekick answers viewers' questions from this\\.$"),
  text('P1127', 'Section "Reactions"', MOTION, '^Reactions$', 'heading'),
  text(
    'P1127',
    'Its line',
    MOTION,
    ' does on stream when something happens\\. Try plays it here\\.$'
  ),
  text('P1127', 'The list "Viewers"', MOTION, '^Viewers$'),
  text('P1127', 'The list "Regulars"', MOTION, '^Regulars$'),
  text('P1127', 'The list "Your stream"', MOTION, '^Your stream$'),
  control('P1128', '"Follow reaction"', MOTION, '^Follow reaction$', 'combo-box'),
  control('P1128', '"Sub reaction"', MOTION, '^Sub reaction$', 'combo-box'),
  control('P1128', '"Gifted subs reaction"', MOTION, '^Gifted subs reaction$', 'combo-box'),
  text('P1130', 'Section "Motion"', MOTION, '^Motion$', 'heading'),
  text(
    'P1130',
    'Its line',
    MOTION,
    ' moves on stream and here\\. Off keeps its poses and drops the bounce\\.$'
  ),
  control('P1130', 'The "Motion" slider', MOTION, '^Motion$', 'slider'),
  text('P1130', 'Its value', MOTION, '^\\d+%$'),
  control('P1130', '"Off"', MOTION, '^Off$', 'button'),
  control('P1130', '"Calm"', MOTION, '^Calm$', 'button'),
  control('P1130', '"Lively"', MOTION, '^Lively$', 'button'),
  control('P1131', '"Sleep after"', MOTION, '^Sleep after$', 'combo-box'),
  text(
    'P1131',
    'Its line',
    MOTION,
    '^With no chat, activity or lines for this long\\. Anything wakes it\\.$'
  ),
  control('P1132', '"Breathing"', MOTION, '^Breathing$', 'switch'),
  text('P1132', 'Its line', MOTION, '^A slow breath between events, so it never looks frozen\\.$')
]
