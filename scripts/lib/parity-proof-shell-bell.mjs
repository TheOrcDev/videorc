// Windows parity proof for the main window's status bar and its notification centre (docs/gpui/parity.md P036-P042,
// P1026-P1034): the session state with its clock and "Open Health" tooltip, the Search, Preview, Notes and Stream
// Manager hints (pressed while their window is open), the bell and Ctrl+Shift+B, the centre's header and Clear all,
// its empty state, the Now and Earlier groups, an entry's row, actions and Clear, and the arrow and Delete keys.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area shell-bell \
//     --scenarios scripts/lib/parity-proof-shell-bell.mjs --rows scripts/lib/parity-proof-shell-bell.mjs
//
// Fake data only. The entries are the debug `studio-watchdog-seed` (an open alert: Now) and pushed `replay.saved` and
// `replay.saveFailed` events (finished work: Earlier); the recording is a pushed `recording.status` (`--mitm`), so
// nothing records. No entry action is pressed (Reconnect, Open Health and Show in Explorer would act); Delete clears
// one fake entry. The Stream Manager is opened and closed by the debug window commands.

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 500 }
// With nothing focused the shell's keys don't arrive: Tab first (see the Preview stage section in parity.md).
const KEY = (key, mods = ['cmd']) => [
  { key: 'Tab', wait: 300 },
  { key, mods, wait: 1200 }
]
const BELL = { cmd: ['ui-click', { id: 'notification-bell' }], wait: 1200 }
const CLEAR_ALL = { click: { name: 'Clear all', role: 'button' }, opt: true, wait: 800 }

const ALERT = {
  id: 'proof-watchdog-cloud',
  check: 'destination-down',
  severity: 'critical',
  state: 'open',
  since: '2026-12-11T06:00:00Z',
  title: 'YouTube stream stopped',
  detail: 'No video reached YouTube for 20s.',
  source: 'cloud',
  platform: 'youtube',
  targetId: 'target-yt-proof',
  fixes: [
    { kind: 'reconnect-destination', label: 'Reconnect' },
    { kind: 'open-health', label: 'Open Health' }
  ]
}
const WATCHDOG = { cmd: ['studio-watchdog-seed', { alerts: [ALERT] }], wait: 800 }
const UNWATCHDOG = { cmd: ['studio-watchdog-seed', { alerts: [] }], optional: true, wait: 600 }
const SAVED = {
  event: 'replay.saved',
  payload: {
    saveId: 'proof-save-1',
    sessionId: 'proof-session',
    replaySessionId: 'proof-replay',
    path: 'C:/proof/clip.mp4',
    seconds: 30,
    coveredSeconds: 30,
    complete: true
  },
  wait: 600
}
const FAILED = {
  event: 'replay.saveFailed',
  payload: {
    saveId: 'proof-save-2',
    reason: 'disk',
    message: 'The disk is full.'
  },
  wait: 600
}
const ENTRIES = [WATCHDOG, SAVED, FAILED]
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-shell',
    startedAt: '2026-12-11T06:00:00.000Z',
    durationMs: 0
  },
  wait: 1500
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const SM_OPEN = { cmd: ['comments-window-open'], wait: 1200 }
const SM_CLOSE = { cmd: ['comments-window-close'], optional: true, wait: 600 }

const state = (id, steps, close = [], fin = []) => ({
  id,
  open: STUDIO,
  steps,
  close,
  finally: fin
})
// The centre open on the fake entries; the clear afterwards empties it for the next state.
const withEntries = (id, steps, extra = {}) => ({
  ...state(
    id,
    [...ENTRIES, ...steps],
    [ESC],
    [ESC, UNWATCHDOG, { ...BELL, unless: 'Clear all' }, CLEAR_ALL, ESC]
  ),
  ...extra
})

export const SCENARIOS = [
  // P036, P038-P042: the status bar idle.
  state('sb-idle', []),
  // P037: the session state's tooltip.
  state('sb-tooltip', [{ hover: { id: 'open-health' }, wait: 1500 }]),
  // P036: recording, with its clock.
  state('sb-recording', [RECORDING], [IDLE], [IDLE]),
  // P041: the Stream Manager open, so its hint is pressed.
  state('sb-stream-manager', [SM_OPEN], [SM_CLOSE], [SM_CLOSE]),
  // P1027, P1028, P1029: Ctrl+Shift+B opens the centre, emptied first.
  state('nb-empty', [BELL, CLEAR_ALL, ESC, ...KEY('b', ['cmd', 'shift'])], [ESC], [ESC]),
  // P1026, P1028, P1030-P1033: the entries, Now and Earlier.
  withEntries('nb-entries', [BELL]),
  // P1034: ↓ moves to the next entry (the newer finished work); Delete clears the focused one.
  withEntries('nb-keys', [
    // Delete takes the focused row away, so the Escape after the look before can find nothing focused and leave the
    // centre open: the bell is pressed only while the centre is closed (it toggles).
    { ...BELL, unless: 'Clear all' },
    { cmd: ['ui-focus', { label: 'YouTube stream stopped', role: 'list-item' }], wait: 500 },
    { key: 'ArrowDown', wait: 500 },
    { check: { focused: "list-item Couldn't save the clip" } },
    { key: 'Delete', wait: 800 },
    { check: { lacks: [{ role: 'list-item', label: "Couldn't save the clip" }] } }
  ])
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
const IDLES = ['sb-idle']
const ENTRY = ['nb-entries']

export const ROWS = [
  control('P036', 'Session state "Ready"', IDLES, '^Ready$', 'button'),
  control('P036', 'Session state "Recording"', ['sb-recording'], '^Recording$', 'button'),
  text('P036', 'Its clock', ['sb-recording'], '^\\d+:\\d\\d(:\\d\\d)?$'),
  text('P037', 'Tooltip "Open Health"', ['sb-tooltip'], '^Open Health$'),
  control('P038', '"Search" hint', IDLES, '^Search$', null),
  control('P039', '"Preview" hint', IDLES, '^Preview$', null),
  control('P040', '"Notes" hint', IDLES, '^Notes$', null),
  control('P041', '"Stream Manager" hint', IDLES, '^Stream Manager$', null),
  control('P041', 'Pressed while open', ['sb-stream-manager'], '^Stream Manager$', null),
  control('P042', 'Bell', IDLES, '^Notifications', null),
  control('P1026', 'Bell with its unread count', ENTRY, '^Notifications, \\d+ unread', null),
  text('P1027', 'Ctrl+Shift+B opened the centre', ['nb-empty'], '^No notifications$'),
  text('P1028', 'Header "Notifications"', ENTRY, '^Notifications$'),
  control('P1028', '"Clear all"', ENTRY, '^Clear all$', 'button'),
  text('P1029', '"No notifications"', ['nb-empty'], '^No notifications$'),
  text('P1029', 'Its line', ['nb-empty'], '^Problems and finished work show up here\\.$'),
  text('P1030', '"Now"', ENTRY, '^Now$'),
  text('P1030', '"Earlier"', ENTRY, '^Earlier$'),
  control(
    'P1031',
    'Entry "YouTube stream stopped"',
    ENTRY,
    '^YouTube stream stopped$',
    'list-item'
  ),
  control('P1031', 'Entry "Clip saved"', ENTRY, '^Clip saved$', 'list-item'),
  control('P1032', 'Action "Reconnect"', ENTRY, '^Reconnect$', 'button'),
  control('P1032', 'Action "Show in Explorer"', ENTRY, '^Show in Explorer$', 'button'),
  control('P1033', '"Clear Clip saved"', ENTRY, '^Clear Clip saved$', 'button'),
  control(
    'P1034',
    '↓ then Delete cleared the newer entry',
    ['nb-keys'],
    '^Clip saved$',
    'list-item'
  )
]
