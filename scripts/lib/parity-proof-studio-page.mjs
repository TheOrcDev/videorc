// Windows parity proof of the Studio page shell (P111-P114, P116-P119, P122, P123, #2786; P120 is in
// parity-proof-health-recorder.mjs, which fakes the recorder missing at launch).
//
// Every key and press is checked by what it did. Fake data only: Space's Record runs against a refused
// `session.start` and its Stop against a held `session.stop`, the recording it stops is a `recording.status` event,
// the live session is the debug `os-integration-parity-seed`, the degraded Preview is a pushed `diagnostics.stats`,
// and the talk-show room is the debug gallery room (`gallery-seed-show-stage`, no LiveKit, no network) with a pushed
// `cloud.state`. The destinations switched off for the blocked Go Live are switched on again. Nothing records, goes
// live or plays a sound: no digit is typed on the Studio page (a digit presses a soundboard pad), and Space only
// ever lands on the page, a dialog's field or a radio that is already checked.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area studio-page \
//     --scenarios scripts/lib/parity-proof-studio-page.mjs --rows scripts/lib/parity-proof-studio-page.mjs

import { push, room } from './parity-proof-show-stage.mjs'

const STUDIO = { tab: 'studio' }
const HEALTH = { tab: 'diagnostics' }
const ESC = { key: 'Escape', wait: 300 }
const GALLERY = { width: 1280, height: 800 }
const STATE = (fields) => ({ check: { cmd: ['main-window-state'], fields } })
const FIND = (selector, element) => ({ check: { cmd: ['ui-find', selector], fields: { element } } })
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })
const LACKS = (...lacks) => ({ check: { lacks, timeoutMs: 1500 } })
const RECORD = { label: 'Record', role: 'button' }
// A click leaves the focus on what it pressed, and opening the open Studio page again doesn't give the page the
// focus back: another page first, so the next look's Space reaches the page.
const LEAVE_STUDIO = { cmd: ['open-tab', HEALTH], wait: 600 }
// The page's own focus for Space, whatever the state before left focused.
const PAGE_FOCUS = [LEAVE_STUDIO, { cmd: ['open-tab', STUDIO], wait: 900 }]

const REFUSE_START = {
  mitm: {
    'session.start': {
      ok: false,
      error: { code: 'proof', message: 'Proof: Space pressed Record; nothing was recorded.' }
    }
  },
  wait: 200
}
const REFUSED = "Couldn't start recording"
const CLEAR = { mitmClear: true, wait: 200 }

const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-studio-page',
    startedAt: '2026-12-10T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }

// A degraded Preview: the compositor on its CPU fallback, as the backend's own stats would say it. Pushed twice, in
// case the backend's own stats land between; an empty push takes it away again.
const DEGRADED = [
  { event: 'diagnostics.stats', payload: { compositorBackend: 'cpu-fallback' }, wait: 1500 },
  { event: 'diagnostics.stats', payload: { compositorBackend: 'cpu-fallback' }, wait: 600 }
]
const HEALED = { event: 'diagnostics.stats', payload: {}, wait: 800 }

// The proof profile's three destinations (rust-ui-baseline-profile.mjs), switched on the Destinations page.
const DESTINATIONS = ['YouTube', 'Twitch', 'Custom RTMP']
export const NO_DESTINATION = 'Turn on a destination in Destinations before you go live.'
const SWITCH = (name) => ({ label: `Enable ${name}`, role: 'switch' })
// Each switch is pressed and checked, from the top of the page: Custom RTMP sits under the window, and a click
// that scrolled the page down for it made the next round's presses miss.
export const SWITCH_ALL = (checked) => [
  { cmd: ['open-tab', { tab: 'live' }], wait: 1500 },
  ...DESTINATIONS.flatMap((name) => [
    { scroll: { dy: -5000 }, wait: 400 },
    { click: { name: `Enable ${name}`, role: 'switch' }, wait: 1000 },
    FIND(SWITCH(name), { checked })
  ]),
  { scroll: { dy: -5000 }, wait: 300 }
]

const seed = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 2000 })
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 800 }
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
const SHUT_PREVIEW = [
  { click: { name: 'Close Preview', role: 'button' }, opt: true, wait: 1500 },
  { click: { name: 'Close', role: 'button' }, opt: true, wait: 1500 }
]

export const SCENARIOS = [
  // P113, P114, P116: wide at the gallery's 1280×800, the transport heading the right column with the Session
  // inspector under it; the closed Preview has its title.
  {
    id: 'sp-open',
    open: STUDIO,
    steps: [
      FIND(RECORD, { bounds: { x: { min: 800 }, y: { max: 120 } } }),
      FIND({ label: 'Preview', role: 'heading' }, { bounds: { x: { max: 300 } } })
    ]
  },
  // P113: still wide at the window's narrowest (960 wide: the page is 752, over the 720 breakpoint, as in Electron).
  {
    id: 'sp-min-width',
    open: STUDIO,
    steps: [
      { cmd: ['main-window-set-bounds', { width: 600, height: 660 }], wait: 1200 },
      STATE({ bounds: { width: { min: 959, max: 961 } } }),
      FIND(RECORD, { bounds: { x: { min: 560, max: 720 }, y: { max: 120 } } })
    ],
    close: [{ cmd: ['main-window-set-bounds', GALLERY], wait: 800 }],
    finally: [{ cmd: ['main-window-set-bounds', GALLERY], optional: true }]
  },
  // P116: docked, the Preview is the pane, with no title.
  {
    id: 'sp-docked',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      { click: { name: 'Show here', role: 'button' }, wait: 2500 },
      HAS({ role: 'button', label: 'Pop out' }),
      LACKS({ role: 'heading', label: 'Preview' })
    ],
    close: SHUT_PREVIEW,
    finally: SHUT_PREVIEW
  },
  // P111: Space at idle presses Record (refused here, so nothing records) ...
  {
    id: 'sp-space-record',
    open: STUDIO,
    steps: [...PAGE_FOCUS, REFUSE_START, { key: 'Space', wait: 1500 }, HAS(REFUSED)],
    close: [{ click: { name: 'Dismiss' }, opt: true }, CLEAR, LEAVE_STUDIO],
    finally: [{ mitmClear: true }]
  },
  // ... stops a recording (the stop is held, so the button says so) ...
  {
    id: 'sp-space-stop',
    open: STUDIO,
    steps: [
      ...PAGE_FOCUS,
      {
        mitm: {
          'session.stop': {
            ok: false,
            error: { code: 'proof', message: 'Proof: Space pressed Stop; nothing was running.' },
            delayMs: 6000
          }
        },
        wait: 200
      },
      RECORDING,
      HAS({ role: 'button', label: 'Stop recording' }),
      { key: 'Space', wait: 800 },
      HAS({ role: 'button', label: 'Stopping…' })
    ],
    close: [
      { ...CLEAR, wait: 6000 },
      IDLE,
      { click: { name: 'Dismiss' }, opt: true },
      LEAVE_STUDIO
    ],
    finally: [{ mitmClear: true }, IDLE]
  },
  // ... and while live asks End livestream first.
  {
    id: 'sp-space-live',
    open: STUDIO,
    steps: [
      ...PAGE_FOCUS,
      LIVE_ON,
      { key: 'Space', wait: 1200 },
      HAS({ role: 'dialog', label: 'End livestream?' })
    ],
    close: [
      { click: { name: 'Keep streaming' }, opt: true },
      { ...LIVE_OFF, wait: 1500 },
      LEAVE_STUDIO
    ],
    finally: [LIVE_OFF]
  },
  // P112: Space yields to an open dialog's field ...
  {
    id: 'sp-space-dialog',
    open: STUDIO,
    steps: [
      REFUSE_START,
      {
        group: [
          { click: { name: 'Search', role: 'button' }, wait: 900 },
          HAS({ role: 'dialog', label: 'Search' })
        ]
      },
      { key: 'Space', wait: 1500 },
      LACKS(REFUSED),
      HAS({ role: 'dialog', label: 'Search' })
    ],
    close: [ESC, CLEAR, LEAVE_STUDIO],
    finally: [{ mitmClear: true }]
  },
  // ... and to a focused control (the orientation radio already checked, so its own Space changes nothing).
  {
    id: 'sp-space-control',
    open: STUDIO,
    steps: [
      REFUSE_START,
      SCROLL_TOP,
      { cmd: ['ui-focus', { label: 'Horizontal studio (16:9)', role: 'radio-button' }], wait: 400 },
      { key: 'Space', wait: 1500 },
      LACKS(REFUSED),
      FIND({ label: 'Horizontal studio (16:9)', role: 'radio-button' }, { checked: true })
    ],
    close: [CLEAR, LEAVE_STUDIO],
    finally: [{ mitmClear: true }]
  },
  // P117, P118: the degraded Preview's alert, Retry preview and Open Health ...
  {
    id: 'sp-degraded',
    open: STUDIO,
    steps: [...DEGRADED, HAS({ role: 'alert', label: 'Degraded' })],
    close: [HEALED, LACKS({ role: 'alert', label: 'Degraded' })],
    finally: [HEALED]
  },
  // ... which opens Health.
  {
    id: 'sp-degraded-health',
    open: STUDIO,
    steps: [
      ...DEGRADED,
      { click: { name: 'Open Health', role: 'button' }, wait: 1200 },
      STATE({ page: 'Diagnostics' })
    ],
    close: [HEALED],
    finally: [HEALED]
  },
  // P119: with no destination on, Go Live waits and the row under the buttons is one step from the fix: Open
  // Destinations, with the reason as its description. Pressed in close, then the destinations go on again.
  {
    id: 'sp-blocked-destinations',
    open: STUDIO,
    steps: [
      ...SWITCH_ALL(false),
      { cmd: ['open-tab', STUDIO], wait: 1200 },
      FIND(
        { id: 'session-blocked-jump' },
        { label: 'Open Destinations', description: NO_DESTINATION }
      )
    ],
    close: [
      { click: { id: 'session-blocked-jump' }, wait: 1200 },
      STATE({ page: 'Live' }),
      ...SWITCH_ALL(true)
    ]
  },
  // P122: an open talk-show room replaces the Preview with the Show stage.
  {
    id: 'sp-room',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      HAS('Room view'),
      LACKS({ role: 'heading', label: 'Preview' })
    ],
    close: [UNSEED],
    finally: [UNSEED]
  },
  // P123: with the room open, Record and Go Live are the room's: its cloud recording and its live legs.
  {
    id: 'sp-room-outputs',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      ...push({
        ...room({ live: true }),
        recording: { active: true, since: '2026-12-10T10:00:00.000Z', seconds: 30 }
      }),
      HAS({ role: 'button', label: 'Stop recording' }, { role: 'button', label: 'End livestream' })
    ],
    close: [UNSEED],
    finally: [UNSEED]
  }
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

export const ROWS = [
  text(
    'P111',
    'Space presses Record (refused: nothing records)',
    ['sp-space-record'],
    `^${REFUSED}$`
  ),
  text('P111', 'Space stops a recording: "Stopping…"', ['sp-space-stop'], '^Stopping…$', 'button'),
  text('P111', 'Space while live asks first', ['sp-space-live'], '^End livestream\\?$', 'dialog'),
  text(
    'P112',
    "Space in a dialog's field stays the field's (checked by the state)",
    ['sp-space-dialog'],
    '^Search$',
    'dialog'
  ),
  control(
    'P112',
    'Space on a focused control stays the control’s (checked by the state)',
    ['sp-space-control'],
    '^Horizontal studio \\(16:9\\)$',
    'radio-button'
  ),
  control(
    'P113',
    'Wide: the transport beside the preview (bounds checked by the state)',
    ['sp-open'],
    '^Record$',
    'button'
  ),
  control(
    'P113',
    'Still wide at the narrowest window (bounds checked by the state)',
    ['sp-min-width'],
    '^Record$',
    'button'
  ),
  text(
    'P114',
    'The "Session inspector" aside',
    ['sp-open'],
    '^Session inspector$',
    'complementary'
  ),
  text('P116', 'The closed Preview\'s title "Preview"', ['sp-open'], '^Preview$', 'heading'),
  control(
    'P116',
    'Docked: the pane, untitled (checked by the state)',
    ['sp-docked'],
    '^Pop out$',
    'button'
  ),
  text('P117', "The degraded Preview's alert", ['sp-degraded'], '^Degraded$', 'alert'),
  text(
    'P117',
    'Its words',
    ['sp-degraded'],
    '^The preview may not match your recording\\. Videorc is drawing it without the graphics card, so it can stutter\\.$'
  ),
  control('P117', '"Retry preview"', ['sp-degraded'], '^Retry preview$', 'button'),
  control('P118', '"Open Health"', ['sp-degraded'], '^Open Health$', 'button'),
  text('P118', 'It opens Health', ['sp-degraded-health'], '^Health – Videorc$', 'window'),
  control(
    'P119',
    'Blocked Go Live: "Open Destinations" (opens the page in close)',
    ['sp-blocked-destinations'],
    '^Open Destinations$',
    'button',
    {
      description: `^${NO_DESTINATION}$`
    }
  ),
  text('P122', "The Show stage in the Preview's place", ['sp-room'], '^Room view$'),
  control(
    'P123',
    "Record stops the room's cloud recording",
    ['sp-room-outputs'],
    '^Stop recording$',
    'button'
  ),
  control(
    'P123',
    "Go Live ends the room's livestream",
    ['sp-room-outputs'],
    '^End livestream$',
    'button'
  )
]
