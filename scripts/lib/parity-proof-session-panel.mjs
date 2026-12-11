// Windows parity proof of the Studio Session transport and the Session panel rows (P148-P163, P165-P170, #2786;
// P164 is in parity-proof-session-sidekick.mjs).
//
// Fake data only. Every recording, stop and live session is a `recording.status` event or the debug
// `os-integration-parity-seed` live session; a stop is held (`session.stop` answered late, refused) so nothing stops,
// and a start is refused at the proxy (`session.start`), so nothing records. The destinations' runtime states are a
// pushed `stream.targets`, the agents a pushed `agents.status`, the watchdog card the debug `studio-watchdog-seed`, the
// runtime notice the debug `studio-notices-seed`, the shared camera a pushed `diagnostics.stats`, and the room the debug
// gallery room (no LiveKit, no network). Go Live runs against the profile's destinations (fake canary keys): the proxy
// answers the validation that opens the dialog and holds then refuses the confirmation's own, so no platform is asked
// and nothing starts. The destinations switched off for the blocked Go Live are switched on again. Nothing plays a
// sound: no digit is typed and Space is never pressed here.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area session-panel \
//     --scenarios scripts/lib/parity-proof-session-panel.mjs --rows scripts/lib/parity-proof-session-panel.mjs

import { push, room } from './parity-proof-show-stage.mjs'
import { NO_DESTINATION, SWITCH_ALL } from './parity-proof-studio-page.mjs'

const STUDIO = { tab: 'studio' }
const NOW = '2026-12-10T10:00:00.000Z'
const FIND = (selector, element) => ({ check: { cmd: ['ui-find', selector], fields: { element } } })
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })
const LACKS = (...lacks) => ({ check: { lacks, timeoutMs: 1500 } })
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
const CLEAR = { mitmClear: true, wait: 200 }

const status = (state, extra = {}) => ({
  event: 'recording.status',
  payload: { state, sessionId: 'proof-session-panel', startedAt: NOW, durationMs: 0, ...extra },
  wait: 1000
})
const RECORDING = status('recording')
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = {
  cmd: ['os-integration-parity-seed', { clear: true }],
  optional: true,
  wait: 1200
}

const REFUSED_MESSAGE = 'Proof: the start was refused; nothing was recorded.'
const REFUSE_START = {
  mitm: { 'session.start': { ok: false, error: { code: 'proof', message: REFUSED_MESSAGE } } },
  wait: 200
}
const HOLD_STOP = {
  mitm: {
    'session.stop': {
      ok: false,
      error: { code: 'proof', message: 'Proof: the stop was held; nothing was running.' },
      delayMs: 6000
    }
  },
  wait: 200
}

// A destination that went live and one that failed, while the proxy answers the session as streaming.
const STREAMING = {
  state: 'streaming',
  sessionId: 'proof-session-panel',
  streamUrl: 'rtmp://127.0.0.1:1/live',
  startedAt: NOW,
  durationMs: 0
}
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
  { event: 'recording.status', payload: { state: 'idle' }, wait: 800 }
]

// The stop that overran: the backend's own health event while the session stops.
const OVERRUN = {
  event: 'health.event',
  payload: {
    id: 'proof-stop-overrun',
    sessionId: 'proof-session-panel',
    level: 'warn',
    code: 'recording-stop-finalize-overrun',
    message: 'Proof: finishing the recording is taking longer than expected.',
    permissionPane: null,
    createdAt: NOW
  },
  wait: 1000
}

const seedRoom = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 2000 })
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 800 }

const AGENTS_ON = {
  event: 'agents.status',
  payload: {
    enabled: true,
    agents: [{ id: 'proof-agent', name: 'Claude Desktop', connected: true, lastUsedAt: NOW }],
    bindErrorKind: null
  },
  wait: 800
}
const AGENTS_OFF = {
  event: 'agents.status',
  payload: { enabled: false, agents: [] },
  wait: 600
}

const WATCHDOG = {
  cmd: [
    'studio-watchdog-seed',
    {
      alerts: [
        {
          id: 'proof-watchdog-mic',
          check: 'mic-muted',
          severity: 'warning',
          state: 'open',
          since: NOW,
          title: 'Microphone is muted',
          detail: 'You have been muted for 30s.',
          source: 'desktop',
          fixes: [{ kind: 'unmute', label: 'Unmute' }]
        }
      ]
    }
  ],
  wait: 1200
}
const WATCHDOG_OFF = { cmd: ['studio-watchdog-seed', { alerts: [] }], optional: true, wait: 400 }

const CAMERA_MESSAGE = 'Proof: Preview and your recording both have the camera open.'
const CAMERA_SHARED = [
  status('recording', { message: CAMERA_MESSAGE }),
  ...[1500, 600].map((wait) => ({
    event: 'diagnostics.stats',
    payload: { sessionId: 'proof-session-panel', duplicateCaptureSources: ['camera:proof'] },
    wait
  }))
]
const STATS_OFF = { event: 'diagnostics.stats', payload: {}, wait: 600 }

const NOTICE = {
  cmd: ['studio-notices-seed', { clear: true, runtimeNotice: 'failed' }],
  wait: 1200
}
const NOTICE_OFF = { cmd: ['studio-notices-seed', { clear: true }], optional: true, wait: 600 }

// Go Live with the profile's own destinations (their keys are the seed's fake canary). The proxy answers the first
// validation, so the dialog opens, and holds then refuses the confirmation's own, so nothing after it runs: no platform
// is asked, nothing starts. The title the dialog asks for is the debug draft seed's, cleared after.
const custom = { id: 'custom', label: 'Custom RTMP' }
const STREAM_ON = {
  cmd: ['studio-capture-configure', { config: { streamEnabled: true } }],
  wait: 1000
}
const STREAM_OFF = {
  cmd: ['studio-capture-configure', { config: { streamEnabled: false } }],
  optional: true,
  wait: 800
}
const TITLE = {
  cmd: ['studio-destinations-parity-seed', { clear: true, draftTitle: 'Proof show' }],
  wait: 400
}
const UNTITLE = {
  cmd: ['studio-destinations-parity-seed', { clear: true }],
  optional: true,
  wait: 300
}
const PREFLIGHT = {
  valid: true,
  destinations: [
    {
      targetId: custom.id,
      platform: 'custom',
      label: custom.label,
      authMode: 'manual-rtmp',
      ready: true,
      message: '',
      chatRead: 'unavailable',
      chatWrite: 'unavailable',
      chatMessage: ''
    }
  ],
  issues: []
}
const PROXY_GO_LIVE = (validateDelayMs = 0) => ({
  mitm: {
    'streamTargets.confirmation.validate': {
      ok: true,
      payload: PREFLIGHT,
      delayMs: validateDelayMs
    }
  },
  wait: 200
})
// The confirmation's validation, held and refused: Go live reads "Checking…" and stops there.
const HOLD_CONFIRM = {
  mitm: {
    'streamTargets.confirmation.validate': {
      ok: false,
      error: { code: 'proof', message: 'Proof: the confirmation stopped at its check.' },
      delayMs: 8000
    }
  },
  wait: 200
}
const CANCEL_GO_LIVE = [
  { key: 'Escape', wait: 400 },
  { cmd: ['studio-go-live', { action: 'cancel' }], optional: true, wait: 400 }
]
const GO_LIVE = { label: 'Go Live', role: 'button' }

export const SCENARIOS = [
  // P148, P150, P159, P160: idle, Record (with its Space chip) and Go Live; the Livestream and Output rows.
  { id: 'ss-idle', open: STUDIO, steps: [SCROLL_TOP, HAS(GO_LIVE)] },
  // P159: the Livestream row opens Destinations.
  {
    id: 'ss-livestream-opens',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      { click: { id: 'livestream' }, wait: 1200 },
      { check: { cmd: ['main-window-state'], fields: { page: 'Live' } } }
    ]
  },
  // P160: the Output row opens Recording settings.
  {
    id: 'ss-output-opens',
    open: STUDIO,
    steps: [SCROLL_TOP, { click: { id: 'output' }, wait: 1500 }],
    close: [{ key: 'Escape', wait: 400 }]
  },
  // P149, P152: recording, Record reads Stop recording and Go Live is gone ...
  {
    id: 'ss-recording',
    open: STUDIO,
    steps: [RECORDING, HAS({ label: 'Stop recording', role: 'button' }), LACKS(GO_LIVE)],
    close: [IDLE],
    finally: [IDLE]
  },
  // ... Stopping… while the stop is out ...
  {
    id: 'ss-stopping',
    open: STUDIO,
    steps: [
      HOLD_STOP,
      RECORDING,
      { click: { name: 'Stop recording', role: 'button' }, wait: 800 },
      HAS({ label: 'Stopping…', role: 'button' })
    ],
    close: [{ ...CLEAR, wait: 6000 }, IDLE, { click: { name: 'Dismiss' }, opt: true }],
    finally: [{ mitmClear: true }, IDLE]
  },
  // ... Force stop while the backend stops, with P156's overrun alert once the stop overruns ...
  {
    id: 'ss-force-stop',
    open: STUDIO,
    steps: [
      RECORDING,
      status('stopping'),
      OVERRUN,
      HAS({ label: 'Force stop', role: 'button' }, 'Stopping is taking longer than expected')
    ],
    close: [IDLE],
    finally: [IDLE]
  },
  // ... Cancel livestream while a livestream starts ...
  {
    id: 'ss-cancel-livestream',
    open: STUDIO,
    steps: [
      STREAM_ON,
      status('starting', { streamUrl: 'rtmp://127.0.0.1:1/live' }),
      HAS({ label: 'Cancel livestream', role: 'button' })
    ],
    close: [IDLE, STREAM_OFF],
    finally: [IDLE, STREAM_OFF]
  },
  // ... and End livestream on air, with P154's note (the live session records too).
  {
    id: 'ss-live',
    open: STUDIO,
    steps: [LIVE_ON, HAS({ label: 'End livestream', role: 'button' })],
    close: [LIVE_OFF],
    finally: [LIVE_OFF]
  },
  // P157: End livestream asks first; Keep streaming answers.
  {
    id: 'ss-end-question',
    open: STUDIO,
    steps: [
      LIVE_ON,
      { click: { name: 'End livestream', role: 'button' }, wait: 1200 },
      HAS({ role: 'dialog', label: 'End livestream?' })
    ],
    close: [{ click: { name: 'Keep streaming' }, opt: true, wait: 600 }, LIVE_OFF],
    finally: [LIVE_OFF]
  },
  // P161, P162, P163: on air, the Destinations row, the failed destination's row and the Stream row.
  {
    id: 'ss-live-rows',
    open: STUDIO,
    steps: LIVE_WITH_A_FAILURE,
    close: NOT_LIVE,
    finally: NOT_LIVE
  },
  // P151: the room live, Go Live ends the room's livestream.
  {
    id: 'ss-room-live',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seedRoom('open'),
      ...push(room({ live: true })),
      HAS({ role: 'button', label: 'End livestream' })
    ],
    close: [UNSEED],
    finally: [UNSEED]
  },
  // P165: the room open, the Guests row.
  {
    id: 'ss-guests',
    open: STUDIO,
    steps: [SCROLL_TOP, seedRoom('open'), HAS({ id: 'guests' })],
    close: [UNSEED],
    finally: [UNSEED]
  },
  // P166: an agent connected, its line and Stop (not pressed).
  {
    id: 'ss-agents',
    open: STUDIO,
    steps: [AGENTS_ON, HAS({ id: 'session-agents-stop' })],
    close: [AGENTS_OFF],
    finally: [AGENTS_OFF]
  },
  // P167: an open watchdog problem's card.
  {
    id: 'ss-watchdog',
    open: STUDIO,
    steps: [WATCHDOG, HAS('Microphone is muted')],
    close: [WATCHDOG_OFF],
    finally: [WATCHDOG_OFF]
  },
  // P168: a refused start, its reason, Retry and Dismiss (pressed in close).
  {
    id: 'ss-start-failure',
    open: STUDIO,
    steps: [
      REFUSE_START,
      SCROLL_TOP,
      { click: { name: 'Record', role: 'button' }, wait: 1500 },
      HAS({ id: 'session-start-retry' })
    ],
    close: [
      { click: { id: 'session-start-dismiss' }, opt: true, wait: 800 },
      LACKS({ id: 'session-start-retry' }),
      CLEAR
    ],
    finally: [{ mitmClear: true }]
  },
  // P169: the running session shares the camera.
  {
    id: 'ss-camera-shared',
    open: STUDIO,
    steps: [...CAMERA_SHARED, HAS('Camera opened twice')],
    close: [STATS_OFF, IDLE],
    finally: [STATS_OFF, IDLE]
  },
  // P170: the session's runtime notice.
  {
    id: 'ss-runtime-notice',
    open: STUDIO,
    steps: [NOTICE, HAS({ id: 'session-runtime-dismiss' })],
    close: [NOTICE_OFF],
    finally: [NOTICE_OFF]
  },
  // P153, P155: no destination on (switched off on the Destinations page, and on again in close): Go Live is off with
  // its reason on hover and as its description, and the row under the buttons is the jump to Destinations.
  {
    id: 'ss-blocked',
    open: STUDIO,
    steps: [
      ...SWITCH_ALL(false),
      { cmd: ['open-tab', STUDIO], wait: 1200 },
      SCROLL_TOP,
      FIND(GO_LIVE, { enabled: false, description: NO_DESTINATION }),
      { hover: GO_LIVE, wait: 1200 }
    ],
    close: SWITCH_ALL(true)
  },
  // P150: Checking… while the validation is out (answered late by the proxy).
  {
    id: 'ss-checking',
    open: STUDIO,
    steps: [
      PROXY_GO_LIVE(6000),
      SCROLL_TOP,
      { click: { name: 'Go Live', role: 'button' }, wait: 600 },
      HAS({ label: 'Checking…', role: 'button' })
    ],
    close: [{ ...CLEAR, wait: 6500 }, ...CANCEL_GO_LIVE],
    finally: [{ mitmClear: true }, ...CANCEL_GO_LIVE]
  },
  // P158: Go Live opens the confirmation ...
  {
    id: 'ss-go-live-dialog',
    open: STUDIO,
    steps: [
      TITLE,
      PROXY_GO_LIVE(),
      SCROLL_TOP,
      { click: { name: 'Go Live', role: 'button' }, wait: 2500 },
      FIND({ id: 'go-live-confirm' }, { enabled: true })
    ],
    close: [...CANCEL_GO_LIVE, CLEAR, UNTITLE],
    finally: [{ mitmClear: true }, ...CANCEL_GO_LIVE, UNTITLE]
  },
  // ... and Ctrl+Enter, from the title field, is its primary: it asks the privacy step first (the profile's YouTube is
  // private). Change privacy answers it, so nothing confirms; the proxy would hold then refuse a confirmation anyway.
  {
    id: 'ss-go-live-confirm',
    open: STUDIO,
    steps: [
      TITLE,
      PROXY_GO_LIVE(),
      SCROLL_TOP,
      { click: { name: 'Go Live', role: 'button' }, wait: 2500 },
      FIND({ id: 'go-live-confirm' }, { enabled: true }),
      HOLD_CONFIRM,
      { key: 'Enter', mods: ['cmd'], wait: 1000 },
      HAS({ role: 'dialog', label: 'Go live private?' })
    ],
    close: [
      { click: { name: 'Change privacy', role: 'button' }, opt: true, wait: 500 },
      CLEAR,
      ...CANCEL_GO_LIVE,
      UNTITLE
    ],
    finally: [{ mitmClear: true }, ...CANCEL_GO_LIVE, UNTITLE]
  },
  // Not a row: the profile's three destinations are on again after the Go Live states.
  {
    id: 'ss-restored',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      HAS({ id: 'livestream' }),
      { check: { has: [{ label: 'Livestream, 3 destinations', role: 'button' }] } }
    ]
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
  control('P148', '"Record"', ['ss-idle'], '^Record$', 'button'),
  control('P149', '"Stop recording"', ['ss-recording'], '^Stop recording$', 'button'),
  control('P149', '"Stopping…"', ['ss-stopping'], '^Stopping…$', 'button'),
  control('P149', '"Force stop"', ['ss-force-stop'], '^Force stop$', 'button'),
  control('P149', '"Cancel livestream"', ['ss-cancel-livestream'], '^Cancel livestream$', 'button'),
  control('P149', '"End livestream"', ['ss-live'], '^End livestream$', 'button'),
  control('P150', '"Go Live"', ['ss-idle'], '^Go Live$', 'button'),
  text('P150', '"Checking…" (busy, so off)', ['ss-checking'], '^Checking…$', 'button', {
    disabled: true
  }),
  control(
    'P151',
    'The room live: "End livestream"',
    ['ss-room-live'],
    '^End livestream$',
    'button'
  ),
  control(
    'P152',
    'Go Live hidden while recording (checked by the state)',
    ['ss-recording'],
    '^Stop recording$',
    'button'
  ),
  text(
    'P153',
    'Go Live off, its reason on hover and as its description',
    ['ss-blocked'],
    '^Go Live$',
    'button',
    { disabled: true, description: `^${NO_DESTINATION}$` }
  ),
  text('P154', '"Your recording stops too."', ['ss-live'], '^Your recording stops too\\.$'),
  control(
    'P155',
    'The blocked reason as one jump: "Open Destinations"',
    ['ss-blocked'],
    '^Open Destinations$',
    'button',
    { description: `^${NO_DESTINATION}$` }
  ),
  text(
    'P156',
    '"Stopping is taking longer than expected"',
    ['ss-force-stop'],
    '^Stopping is taking longer than expected$'
  ),
  text(
    'P157',
    'The "End livestream?" dialog',
    ['ss-end-question'],
    '^End livestream\\?$',
    'dialog'
  ),
  control('P157', '"Keep streaming"', ['ss-end-question'], '^Keep streaming$', 'button'),
  control('P158', 'Go Live opens the confirmation', ['ss-go-live-dialog'], '.', 'button', {
    id: 'go-live-confirm'
  }),
  text(
    'P158',
    'Ctrl+Enter from the title field asks the privacy step',
    ['ss-go-live-confirm'],
    '^Go live private\\?$',
    'dialog'
  ),
  control('P159', 'The "Livestream" row', ['ss-idle'], '^Livestream', 'button', {
    id: 'livestream'
  }),
  text(
    'P159',
    'It opens Destinations',
    ['ss-livestream-opens'],
    '^Destinations – Videorc$',
    'window'
  ),
  control('P160', 'The "Output" row', ['ss-idle'], '^Output', 'button', { id: 'output' }),
  control(
    'P161',
    'The "Destinations" row on air',
    ['ss-live-rows'],
    '^Destinations, 1 of 2 on air$',
    'button'
  ),
  control('P162', "The failed destination's row", ['ss-live-rows'], '^Twitch, Failed$', 'button'),
  control('P163', 'The "Stream" health row', ['ss-live-rows'], '^Stream', 'button', {
    id: 'stream'
  }),
  control('P165', 'The "Guests" row', ['ss-guests'], '^Guests', 'button', { id: 'guests' }),
  text('P166', '"Claude Desktop connected"', ['ss-agents'], '^Claude Desktop connected'),
  control('P166', 'Its "Stop"', ['ss-agents'], '.', 'button', { id: 'session-agents-stop' }),
  text('P167', "The watchdog problem's card", ['ss-watchdog'], '^Microphone is muted$'),
  text('P168', '"Couldn\'t start …"', ['ss-start-failure'], "^Couldn't start"),
  text('P168', 'The reason', ['ss-start-failure'], `^${REFUSED_MESSAGE.replace(/[.;]/g, '\\$&')}$`),
  control('P168', '"Retry"', ['ss-start-failure'], '^Retry$', 'button'),
  control('P168', '"Dismiss"', ['ss-start-failure'], '^Dismiss$', 'button'),
  text('P169', '"Camera opened twice"', ['ss-camera-shared'], '^Camera opened twice$'),
  text('P169', 'Its words', ['ss-camera-shared'], `^${CAMERA_MESSAGE.replace(/[.]/g, '\\.')}$`),
  control('P170', "The runtime notice's Dismiss", ['ss-runtime-notice'], '^Dismiss$', 'button')
]
