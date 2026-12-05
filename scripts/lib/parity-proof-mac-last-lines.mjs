// Parity proof scenarios and rows for the last macOS screen lines (plan 260, Mac switch):
// - P365 the host's circle (the circle inscribed in the tile) and a portrait camera drawn whole over its blurred fill
// - P686 the Destinations failure banner's "End livestream" opens the End livestream question
// - P803 "Couldn't read your chat commands." + "Try again", which reads the list again
//
//   pnpm proof:parity --mitm --build <dir> --scenarios scripts/lib/parity-proof-mac-last-lines.mjs \
//     --rows scripts/lib/parity-proof-mac-last-lines.mjs --out <records dir>
//
// Fake data only. `gallery-seed-show-stage kind=host-circle` opens a synthetic room (no network). The live session and
// its failed destination are events the backend proxy pushes (`--mitm`), with `recording.status` answered as streaming
// while the state is on screen: nothing streams, and the question is cancelled, never answered. The chat commands read
// fails from the first frame (`LAUNCH.initOverrides`) and the override is cleared before "Try again".

const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }

const STARTED_AT = new Date(Date.now() - 5 * 60_000).toISOString()
const STREAMING = {
  state: 'streaming',
  sessionId: 'proof-last-lines',
  streamUrl: 'rtmp://127.0.0.1:1/live',
  startedAt: STARTED_AT,
  durationMs: 300_000
}
const IDLE = { state: 'idle' }
// Chat commands sit below the fold in the left column: scroll at the window's centre (in that column) to the top,
// then a fixed amount down, so every look lands in the same place.
const TO_CHAT_COMMANDS = [
  { scroll: { dy: -5000 }, wait: 400 },
  { scroll: { dy: 800 }, wait: 800 }
]
const TARGETS = {
  targets: [
    { targetId: 'custom', label: 'Custom RTMP', state: 'live' },
    {
      targetId: 'twitch',
      label: 'Twitch',
      state: 'failed',
      message: 'Proof: the server closed the connection.'
    }
  ]
}
const LIVE_WITH_A_FAILURE = [
  { mitm: { 'recording.status': { ok: true, payload: STREAMING } }, wait: 100 },
  { event: 'recording.status', payload: STREAMING, wait: 400 },
  { event: 'stream.targets', payload: TARGETS, wait: 1200 }
]
const NOT_LIVE = [
  { mitmClear: true, wait: 100 },
  { event: 'stream.targets', payload: { targets: [] }, wait: 100 },
  { event: 'recording.status', payload: IDLE, wait: 800 }
]

// Read once at launch, so in place from the first frame.
export const LAUNCH = {
  initOverrides: {
    'chatCommands.list': { ok: false, error: { code: 'io', message: 'Proof failure.' } }
  }
}

export const SCENARIOS = [
  {
    id: 'show-stage-host-circle',
    open: { tab: 'studio' },
    steps: [{ cmd: ['gallery-seed-show-stage', { kind: 'host-circle' }], wait: 2500 }],
    close: [UNSEED],
    finally: [UNSEED]
  },
  {
    // Before any override is cleared: the launch read failed.
    id: 'chat-commands-error',
    open: { tab: 'live' },
    steps: TO_CHAT_COMMANDS,
    close: []
  },
  {
    id: 'chat-commands-try-again',
    open: { tab: 'live' },
    steps: [
      { mitmClear: true, wait: 200 },
      ...TO_CHAT_COMMANDS,
      // Steps run once per look: from the second look on, the list is already back.
      { click: { name: 'Try again', role: 'button' }, wait: 1500, opt: true }
    ],
    close: []
  },
  {
    id: 'destinations-failure-banner',
    open: { tab: 'live' },
    steps: LIVE_WITH_A_FAILURE,
    close: [],
    finally: NOT_LIVE
  },
  {
    id: 'destinations-end-livestream',
    open: { tab: 'live' },
    steps: [
      ...LIVE_WITH_A_FAILURE,
      { click: { name: 'End livestream', role: 'button' }, wait: 1200 }
    ],
    // Cancel: the question is never answered.
    close: [{ key: 'Escape' }],
    finally: NOT_LIVE
  }
]

export const ROWS = [
  {
    row: 'P365',
    title: 'Show stage portrait camera drawn whole over its blurred fill (host drawn as a circle)',
    kind: 'text',
    states: ['show-stage-host-circle'],
    label: '^Ada: upright camera, drawn whole$',
    id: 'show-stage-portrait-fill-g_ada'
  },
  {
    row: 'P686',
    title: 'Failure banner with "End livestream"',
    kind: 'control',
    states: ['destinations-failure-banner'],
    label: '^End livestream$',
    role: 'button'
  },
  {
    row: 'P686',
    title: '"End livestream" opens the End livestream question',
    kind: 'text',
    states: ['destinations-end-livestream'],
    label: '^End livestream\\?$'
  },
  {
    row: 'P803',
    title: '"Couldn\'t read your chat commands."',
    kind: 'text',
    states: ['chat-commands-error'],
    label: '^Couldn.t read your chat commands\\.$'
  },
  {
    row: 'P803',
    title: '"Try again"',
    kind: 'control',
    states: ['chat-commands-error'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P803',
    title: '"Try again" reads the list again: the list shows',
    kind: 'text',
    states: ['chat-commands-try-again'],
    label: '.',
    id: 'chat-commands-list'
  }
]
