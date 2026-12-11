// Windows parity proof for the Studio's Vertical stream panel (docs/gpui/parity.md P334-P339) and the dashboard's
// bottom row (P272, P273): the panel beside an armed vertical destination, its Ready and On air badge, the line under
// the title, the "Vertical stream layout" select, the line that says why some layouts are off, Fill / Fit with its
// line, Scenes off while a room is open, and Scenes, Soundboard and Vertical stream in that order.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area vertical-stream \
//     --scenarios scripts/lib/parity-proof-vertical-stream.mjs \
//     --rows scripts/lib/parity-proof-vertical-stream.mjs
//
// Fake data only. The vertical destination is a loopback TikTok target written with `studio-capture-configure` beside
// a 16:9 studio, and put back after. On air is a pushed `recording.status`, put back to idle after; nothing starts and
// nothing goes live. The room is the debug `gallery-seed-show-stage` open room (no LiveKit, no network), closed after.
// The proof profile has no camera or screen chosen, so the camera and screen layouts are off and the reason line
// shows. No layout or framing is changed, and the Studio's keys (digits press sounds, Space records) are never typed:
// the walk is Tab only.

const STUDIO = { tab: 'studio' }
const DOWN = { scroll: { dy: 3000 }, wait: 400 }
const UP = { scroll: { dy: -5000 }, wait: 300 }
const TIKTOK = {
  id: 'vs-tiktok',
  platform: 'tiktok',
  label: 'TikTok',
  enabled: true,
  authMode: 'manual-rtmp',
  serverUrl: 'rtmp://127.0.0.1/live',
  streamKeyPresent: true,
  outputOrientation: 'vertical'
}
const ARM = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streamEnabled: true,
        streaming: {
          enabled: true,
          mode: 'multi',
          targets: [TIKTOK],
          enabledTargetIds: [TIKTOK.id]
        }
      }
    }
  ],
  wait: 1000
}
const DISARM = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streamEnabled: false,
        streaming: { enabled: false, mode: 'single', enabledTargetIds: [], targets: [] }
      }
    }
  ],
  optional: true,
  wait: 600
}
const LIVE = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-vertical-stream',
    startedAt: '2026-12-11T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const PANEL = { check: { has: [{ role: 'heading', label: 'Vertical stream' }], timeoutMs: 5000 } }

const ROOM_ON = { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 2000 }
const ROOM_OFF = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], optional: true, wait: 800 }

export const SCENARIOS = [
  // P334-P339: armed, before a stream (Ready).
  { id: 'vs-ready', open: STUDIO, steps: [ARM, PANEL, DOWN], close: [], finally: [UP, DISARM] },
  // P272: a room open turns Scenes off (the notice); P273 keeps the row's order.
  {
    id: 'vs-room',
    open: STUDIO,
    steps: [ARM, PANEL, ROOM_ON, DOWN],
    close: [],
    finally: [ROOM_OFF, UP, DISARM]
  },
  // P335, P336: the stream running (On air).
  {
    id: 'vs-on-air',
    open: STUDIO,
    steps: [ARM, PANEL, LIVE, DOWN],
    close: [],
    finally: [IDLE, UP, DISARM]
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

const READY = ['vs-ready']
const ON_AIR = ['vs-on-air']

export const ROWS = [
  text('P334', 'Panel "Vertical stream"', READY, '^Vertical stream$', 'heading'),
  text('P335', '"Ready"', READY, '^Ready$'),
  text('P335', '"On air"', ON_AIR, '^On air$'),
  text(
    'P336',
    'Before a stream',
    READY,
    '^Goes live beside your horizontal stream when you start\\.$'
  ),
  text(
    'P336',
    'While live',
    ON_AIR,
    "^Changes here go live on the vertical stream only\\. Your horizontal stream isn't touched\\.$"
  ),
  text('P337', 'Its label "Layout"', READY, '^Layout$'),
  control('P337', '"Vertical stream layout"', READY, '^Vertical stream layout$', 'combo-box'),
  text('P338', 'Why layouts are off', READY, '^Camera is off\\. Choose one in Sources to use '),
  text('P339', 'Its label "Screen"', READY, '^Screen$'),
  control('P339', '"Fill"', READY, '^Fill$', 'radio-button'),
  control('P339', '"Fit"', READY, '^Fit$', 'radio-button'),
  text(
    'P272',
    'Scenes off while the room is open',
    ['vs-room'],
    '^Scenes are off while the room is open\\. Pick a layout on the Show stage\\.$'
  ),
  text('P273', 'Section "Scenes"', READY, '^Scenes$', 'heading'),
  text('P273', 'Section "Soundboard"', READY, '^Soundboard$', 'heading')
]
