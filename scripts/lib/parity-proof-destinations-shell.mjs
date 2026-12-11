// Windows parity proof for the Destinations page shell (docs/gpui/parity.md P681, P682, P684, P685, P687-P691): the
// Setup / Upcoming / Discord view strip and its memory, the lazy views' loading lines, the Livestreaming lock, the
// "Some destinations aren't on air" banner and its Continue streaming, the session lock, a destination tied to a
// scheduled event with "Use instant broadcast", the Destinations section with its cap notice, and a destination opened
// by name from the Go Live panel.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area destinations-shell \
//     --scenarios scripts/lib/parity-proof-destinations-shell.mjs \
//     --rows scripts/lib/parity-proof-destinations-shell.mjs
//
// Fake data only. The destinations are capture-config edits on loopback stream keys, put back after each state. A
// running session is a pushed `recording.status` and the destinations' runtime states a pushed `stream.targets`:
// nothing records and nothing goes live, and End livestream is never pressed. The plan lock is the debug
// `studio-destinations-parity-seed` (`livestreamingLocked`), the loading views the debug Upcoming and Discord seeds.
// Nothing plays a sound: the Studio page is never opened by a step, and no digit or Space is typed.

const DESTINATIONS = { tab: 'streaming' }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 300 }
const configure = (config) => ({ cmd: ['studio-capture-configure', { config }], wait: 800 })

const loopback = (id, platform, label, extra = {}) => ({
  id,
  platform,
  label,
  enabled: true,
  authMode: 'manual-rtmp',
  serverUrl: 'rtmp://127.0.0.1/live',
  streamKeyPresent: true,
  ...extra
})
const CUSTOM = [loopback('custom-proof', 'custom', 'Custom RTMP')]
const TWO = [loopback('twitch-proof', 'twitch', 'Twitch'), loopback('kick-proof', 'kick', 'Kick')]
// Five on: the most at once on every plan.
const FIVE = [
  loopback('cap-youtube', 'youtube', 'YouTube'),
  loopback('cap-twitch', 'twitch', 'Twitch'),
  loopback('cap-kick', 'kick', 'Kick'),
  loopback('cap-custom-1', 'custom', 'Custom RTMP 1'),
  loopback('cap-custom-2', 'custom', 'Custom RTMP 2')
]
const EVENT_TITLE = 'Proof Friday stream'
const SCHEDULED = [
  loopback('sched-youtube', 'youtube', 'YouTube', {
    scheduledEventId: 'proof-event-1',
    scheduledEventTitle: EVENT_TITLE
  })
]
// YouTube by sign-in with no account (it needs setup) beside a ready Twitch key.
const NEEDS_SETUP = [
  { id: 'open-youtube', platform: 'youtube', label: 'YouTube', enabled: true, authMode: 'oauth' },
  loopback('open-twitch', 'twitch', 'Twitch')
]
const RESTORE = configure({ streaming: { targets: CUSTOM } })

const NOW = '2026-12-11T10:00:00.000Z'
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-destinations-shell',
    startedAt: NOW,
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const RUNTIMES = {
  event: 'stream.targets',
  payload: {
    targets: [
      {
        targetId: 'twitch-proof',
        label: 'Twitch',
        state: 'failed',
        message: 'Proof: the ingest refused the stream key.'
      },
      {
        targetId: 'kick-proof',
        label: 'Kick',
        state: 'reconnecting',
        message: 'Proof: the ingest dropped the connection; reconnecting.'
      }
    ]
  },
  wait: 900
}
const NO_RUNTIME = { event: 'stream.targets', payload: { targets: [] }, wait: 400 }

const seed = (params) => ({ cmd: ['studio-destinations-parity-seed', params], wait: 600 })
const LOCK_REASON = 'Livestreaming is part of Premium. Proof: this plan has it off.'
const UNSEED = seed({ clear: true, livestreamingLocked: null })

const OPEN_TAB = (name) => ({ click: { name, role: 'tab' }, wait: 400 })
const SETUP_TAB = OPEN_TAB('Setup')
const CLEAR_UPCOMING = {
  cmd: ['destinations-upcoming-parity-seed', { clear: true }],
  optional: true,
  wait: 200
}
const CLEAR_DISCORD = {
  cmd: ['studio-discord-parity-seed', { clear: true }],
  optional: true,
  wait: 250
}

const state = (id, steps, close = [], fin = []) => ({
  id,
  open: DESTINATIONS,
  steps: [SCROLL_TOP, ...steps],
  close,
  finally: [...fin, SETUP_TAB, RESTORE, SCROLL_TOP]
})
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })
const LACKS = (...lacks) => ({ check: { lacks, timeoutMs: 3000 } })

const FAILURE_TITLE = 'Some destinations aren’t on air'
const SESSION_LOCK =
  "Destinations, stream quality, Videorc Cloud and stream details are locked while you're recording or live. " +
  'Changes apply the next time you record or go live.'
const CAP = '5 destinations are on, the most at once. Turn one off to add another.'

export const SCENARIOS = [
  // P681, P690: the view strip on Setup, the Destinations section.
  state('ds-setup', [SETUP_TAB, configure({ streaming: { targets: TWO } })]),
  // P681: Discord, then away to Output and back; Destinations reopens on Discord.
  state('ds-reopen', [
    OPEN_TAB('Discord'),
    { cmd: ['open-tab', { tab: 'recording' }], wait: 1200 },
    { cmd: ['open-tab', { tab: 'streaming' }], wait: 1500 },
    HAS({ role: 'label', label: 'Discord announcements' })
  ]),
  // P682: Upcoming before its list is read.
  state(
    'ds-loading-upcoming',
    [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          { loaded: false, refreshing: false, error: null, events: [] }
        ],
        wait: 350
      },
      OPEN_TAB('Upcoming')
    ],
    [],
    [CLEAR_UPCOMING]
  ),
  // P682: Discord before its settings are read.
  state(
    'ds-loading-discord',
    [OPEN_TAB('Discord'), { cmd: ['studio-discord-parity-seed', { loading: true }], wait: 350 }],
    [],
    [CLEAR_DISCORD]
  ),
  // P684: the plan has livestreaming off.
  state('ds-locked', [seed({ livestreamingLocked: LOCK_REASON })], [], [UNSEED]),
  // P685, P687, P688: recording with one destination failed and one reconnecting.
  state(
    'ds-live',
    [configure({ streaming: { targets: TWO } }), RECORDING, RUNTIMES],
    [],
    [NO_RUNTIME, IDLE]
  ),
  // P687: Continue streaming puts this set of problems away.
  state(
    'ds-continue',
    [
      configure({ streaming: { targets: TWO } }),
      RECORDING,
      RUNTIMES,
      { click: { name: 'Continue streaming', role: 'button' }, opt: true, wait: 700 },
      LACKS({ role: 'label', label: FAILURE_TITLE })
    ],
    [],
    [NO_RUNTIME, IDLE]
  ),
  // P689: a destination tied to a scheduled event.
  state('ds-scheduled', [configure({ streaming: { targets: SCHEDULED } })]),
  // P689: Use instant broadcast drops the event.
  state('ds-instant', [
    configure({ streaming: { targets: SCHEDULED } }),
    { click: { name: 'Use instant broadcast', role: 'button' }, opt: true, wait: 900 },
    LACKS({ role: 'button', label: 'Use instant broadcast' })
  ]),
  // P690: five destinations on.
  state('ds-cap', [configure({ streaming: { targets: FIVE } })]),
  // P691: YouTube needs setup; the Go Live panel's Open brings its card into view and focuses it.
  state('ds-open', [
    configure({ streaming: { targets: NEEDS_SETUP } }),
    { click: { id: 'ready-open-open-youtube', role: 'button' }, wait: 900 },
    {
      check: {
        has: [{ role: 'group', label: 'YouTube destination' }],
        focused: 'group YouTube destination',
        timeoutMs: 4000
      }
    }
  ])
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
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

export const ROWS = [
  control('P681', 'View "Setup"', ['ds-setup'], '^Setup$', 'tab'),
  control('P681', 'View "Upcoming"', ['ds-setup'], '^Upcoming$', 'tab'),
  control('P681', 'View "Discord"', ['ds-setup'], '^Discord$', 'tab'),
  text('P681', 'Reopens on the last view (Discord)', ['ds-reopen'], '^Discord announcements$'),
  text(
    'P682',
    '"Loading upcoming streams…"',
    ['ds-loading-upcoming'],
    '^Loading upcoming streams…$'
  ),
  text(
    'P682',
    '"Loading Discord settings…"',
    ['ds-loading-discord'],
    '^Loading Discord settings…$'
  ),
  text('P684', 'Livestreaming lock', ['ds-locked'], `^${esc(LOCK_REASON)}$`),
  control('P684', 'Its "View Premium"', ['ds-locked'], '^View Premium$', 'button'),
  text('P685', '"Some destinations aren’t on air"', ['ds-live'], `^${FAILURE_TITLE}$`),
  text('P685', 'The failed and reconnecting destinations', ['ds-live'], 'Twitch[^]*Kick'),
  control('P687', '"Continue streaming"', ['ds-live'], '^Continue streaming$', 'button'),
  text('P688', 'Session lock', ['ds-live'], `^${esc(SESSION_LOCK)}$`),
  text('P689', 'Scheduled-event alert', ['ds-scheduled'], `^YouTube: ${EVENT_TITLE}$`),
  control('P689', '"Use instant broadcast"', ['ds-scheduled'], '^Use instant broadcast$', 'button'),
  text('P690', 'Section "Destinations"', ['ds-setup'], '^Destinations$', 'heading'),
  text('P690', 'Cap notice', ['ds-cap'], `^${esc(CAP)}$`),
  text('P691', 'The opened card', ['ds-open'], '^YouTube destination$', 'group')
]
