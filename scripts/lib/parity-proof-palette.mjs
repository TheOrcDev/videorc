// Windows parity proof for the ⌘K command palette (docs/gpui/parity.md P085 to P110): the search
// field and its empty line, the footer, each group's heading and a row from each group.
//
// Fake data only: the live session is the debug `os-integration-parity-seed`
// (`liveSessionStopTest`), the recording is a `recording.status` event, and nothing records or
// goes live. The rows that play sound ("Play sound: …", "Stop all sounds") are only read, and the walk presses Tab and
// Shift+Tab, never Enter. Four rows are run by a click, each from the Library page (no key there plays a sound): Edit
// scene, Upcoming events and Discord announcements land on their page or tab, and Connect an agent… opens its dialog,
// which is closed unanswered.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area palette \
//     --scenarios scripts/lib/parity-proof-palette.mjs --rows scripts/lib/parity-proof-palette.mjs

const STUDIO = { tab: 'studio' }
// With nothing focused the shell's keys never reach the app, so Tab gives it the focus first.
const OPEN = [
  { key: 'Tab', wait: 300 },
  { key: 'k', mods: ['cmd'], wait: 1200 }
]
const ESC = { key: 'Escape', wait: 400 }
// Letters only: on the Studio page a digit would press a soundboard pad.
const SEARCH = (text) => ({ group: [...text].map((key) => ({ key, wait: 60 })) })
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }
// A recording, as the backend's status event says it (no session runs; nothing is recorded).
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-palette',
    startedAt: '2026-12-10T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const LIBRARY = { tab: 'library' }
// A row run by a click from the Library page, and what it did. The search (letters typed into the open palette; the
// Library takes no plain letter) brings the row into the list's view first: a click lands only on a row in view.
const PAGE = (page) => ({ cmd: ['main-window-state', {}], fields: { page } })
const RUN = (id, row, words, did, close = []) => ({
  id,
  open: LIBRARY,
  steps: [
    ...OPEN,
    // Only once the palette is open: letters only (no digit or Space), into its search.
    { check: { has: [{ role: 'dialog', label: 'Search' }] } },
    SEARCH(words),
    { click: { id: row }, wait: 1500 },
    ...[did].flat().map((check) => ({ check: { ...check, timeoutMs: 6000 } }))
  ],
  close,
  finally: [ESC, ...close]
})

export const SCENARIOS = [
  {
    id: 'pal-open',
    open: STUDIO,
    steps: OPEN,
    expect: ['Start recording', 'Go live…', 'Open notifications', 'Chat in Studio'],
    close: [ESC],
    finally: [ESC]
  },
  {
    // P085: a search with no match.
    id: 'pal-none',
    open: STUDIO,
    steps: [...OPEN, SEARCH('zzzq')],
    expect: ['No results found.'],
    absent: ['Start recording'],
    close: [ESC],
    finally: [ESC]
  },
  {
    // P087 and P093: a (fake) live session offers End livestream and the clip rows.
    id: 'pal-live',
    open: STUDIO,
    steps: [LIVE_ON, ...OPEN],
    expect: ['End livestream'],
    close: [ESC],
    finally: [ESC, LIVE_OFF]
  },
  {
    // P087: while recording, the transport's row is Stop recording.
    id: 'pal-recording',
    open: STUDIO,
    steps: [RECORDING, ...OPEN],
    expect: ['Stop recording'],
    absent: ['Start recording'],
    close: [ESC],
    finally: [ESC, IDLE]
  },
  // P096: Edit scene opens the Scene page.
  RUN('pal-run-edit-scene', 'edit-scene', 'edit', PAGE('Layouts')),
  // P097: Upcoming events and Discord announcements open Destinations on their tab.
  RUN('pal-run-upcoming', 'destinations-upcoming', 'upcoming', [
    PAGE('Live'),
    {
      cmd: ['ui-find', { role: 'tab', label: 'Upcoming' }],
      fields: { element: { selected: true } }
    }
  ]),
  RUN('pal-run-discord', 'destinations-discord', 'discord', [
    PAGE('Live'),
    { cmd: ['ui-find', { role: 'tab', label: 'Discord' }], fields: { element: { selected: true } } }
  ]),
  // P107: Connect an agent… opens Settings → Remote with its dialog.
  RUN(
    'pal-run-connect-agent',
    'connect-agent',
    'agent',
    { has: [{ role: 'dialog', label: 'Connect an agent' }] },
    [ESC]
  )
]

const option = (row, title, states, label, id) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role: 'button',
  id
})
const heading = (row, title, states, group) => ({
  row,
  title,
  kind: 'text',
  states,
  label: `^${group}$`,
  role: null,
  id: `command-group:${group}`
})

export const ROWS = [
  {
    row: 'P085',
    title: 'Input "Search commands…" / "No results found."',
    kind: 'text',
    states: ['pal-none'],
    label: '^No results found\\.$',
    role: null,
    id: 'command-empty'
  },
  {
    row: 'P086',
    title: 'Footer (selected item + ↵)',
    kind: 'text',
    states: ['pal-open'],
    label: '^Start recording$',
    role: null,
    id: 'command-palette-footer'
  },
  option(
    'P087',
    'Group "Session": "Start recording" / "Go live…" / "Stop recording" / "End livestream"',
    ['pal-live'],
    '^End livestream$'
  ),
  option('P087', 'Session: "Stop recording"', ['pal-recording'], '^Stop recording$', 'stop'),
  option('P087', 'Session: "Start recording"', ['pal-open'], '^Start recording$', 'record'),
  heading('P087', 'Group "Session" heading', ['pal-open'], 'Session'),
  option('P092', 'Session: "Mute microphone"', ['pal-open'], '^(Mute|Unmute) microphone$', 'mic'),
  option(
    'P093',
    'Session: "Save a 30-second clip" / "Save a 1-minute clip"',
    ['pal-live'],
    '^Save a (30-second|1-minute) clip$'
  ),
  heading('P095', 'Group "Pages" heading', ['pal-open'], 'Pages'),
  option('P095', 'Pages: "Health"', ['pal-open'], '^Health$', 'page-diagnostics'),
  option('P096', 'Pages: "Edit scene"', ['pal-open'], '^Edit scene$', 'edit-scene'),
  option(
    'P097',
    'Pages: "Upcoming events"',
    ['pal-open'],
    '^Upcoming events$',
    'destinations-upcoming'
  ),
  option(
    'P097',
    'Pages: "Discord announcements"',
    ['pal-open'],
    '^Discord announcements$',
    'destinations-discord'
  ),
  option(
    'P107',
    'Settings: "Connect an agent…"',
    ['pal-open'],
    '^Connect an agent…$',
    'connect-agent'
  ),
  option(
    'P096',
    'Pages: "Background settings"',
    ['pal-open'],
    '^Background settings$',
    'scene-background'
  ),
  option(
    'P098',
    'Pages: "Open notifications"',
    ['pal-open'],
    '^Open notifications$',
    'notifications'
  ),
  heading('P099', 'Group "Windows" heading', ['pal-open'], 'Windows'),
  option('P099', 'Windows: "Open Notes"', ['pal-open'], '^Open Notes$', 'notes'),
  heading('P101', 'Group "Scenes" heading', ['pal-open'], 'Scenes'),
  option('P101', 'Scenes: "Add scene…"', ['pal-open'], '^Add scene…$', 'add-scene'),
  heading('P103', 'Group "Sounds" heading', ['pal-open'], 'Sounds'),
  option(
    'P103',
    'Sounds: "Stop all sounds" (read, never run)',
    ['pal-open'],
    '^Stop all sounds$',
    'stop-sounds'
  ),
  heading('P104', 'Group "Avatar" heading', ['pal-open'], 'Avatar'),
  option('P104', 'Avatar: "Greetings"', ['pal-open'], '^Greetings$', 'avatar-greetings'),
  heading('P105', 'Group "Sidekick" heading', ['pal-open'], 'Sidekick'),
  option('P105', 'Sidekick: "Clean cut"', ['pal-open'], '^Clean cut$', 'sidekick-clean-cut'),
  heading('P106', 'Group "Settings" heading', ['pal-open'], 'Settings'),
  option('P106', 'Settings: "Shortcuts"', ['pal-open'], '^Shortcuts$', 'settings-shortcuts'),
  option('P108', 'Settings: "Run setup again…"', ['pal-open'], '^Run setup again…$', 'setup'),
  heading('P109', 'Group "Appearance" heading', ['pal-open'], 'Appearance'),
  option('P109', 'Appearance: "System" (checked)', ['pal-open'], '^System$', 'theme-system'),
  option('P110', 'Appearance: "Chat in Studio"', ['pal-open'], '^Chat in Studio$', 'chat')
]
