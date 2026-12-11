// Windows parity proof for the Studio's Audio lines (docs/gpui/parity.md P200-P208, P209-P214, P217-P219): the
// Microphone strip (title, the Muted chip, the mute key's chip, the mute toggle, the picker, the level meter, Gain and
// "Level unavailable"), the System audio strip (switch, chip, meter or Clips-off line, Gain, the echo alert and its
// Resume), Ctrl+↑/↓ between the strips and the notice's "Open Audio" landing on the picker.
//
//   VIDEORC_CAPTION_CONTRACT_TEST=1 pnpm proof:parity --mitm --keywalk --build target/debug --area studio-audio \
//     --scenarios scripts/lib/parity-proof-studio-audio.mjs --rows scripts/lib/parity-proof-studio-audio.mjs
//
// Fake data only. The microphone is the debug build's synthetic one (`VIDEORC_CAPTION_CONTRACT_TEST=1`,
// `microphone:coreaudio:4294967295`): it sends silence, nothing is read from a real device and nothing plays. The
// echo alert is a pushed `health.event` for the session that runs; Resume is never pressed. The Studio's keys (digits
// press sounds, Space records) are never typed: the walk is Tab only, plus Ctrl+↑/↓.

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 300 }
const TEST_MIC = 'microphone:coreaudio:4294967295'

const pickMic = {
  cmd: ['select-microphone-device', { microphoneId: TEST_MIC, settleMs: 1500 }],
  wait: 500
}
const micOff = { cmd: ['select-microphone-device', { off: true }], wait: 500 }
const audio = (patch) => ({
  cmd: ['studio-capture-configure', { config: { audio: patch } }],
  wait: 800
})
const mute = (muted) => ({ cmd: ['studio-microphone-mute', { muted }], wait: 800 })
const ok = (payload) => ({ ok: true, payload })
// A takeover on air, as the backend reports it: only the app hears it (backend-mitm), so nothing switches on air.
const TAKEOVER = {
  id: 'proof-takeover',
  name: 'Be Right Back',
  imagePath: 'C:/proof/takeover.png',
  thumbnailPath: null,
  sortOrder: 0,
  status: 'ready',
  createdAt: '2026-12-11T10:00:00Z',
  updatedAt: '2026-12-11T10:00:00Z'
}
const TAKEOVER_ON = [
  { mitm: { 'screens.active': ok(TAKEOVER) }, wait: 100 },
  { event: 'screens.active.changed', payload: TAKEOVER, wait: 1500 }
]
const TAKEOVER_OFF = [
  { mitm: { 'screens.active': ok(null) }, wait: 100 },
  { event: 'screens.active.changed', payload: null, wait: 1500 },
  { mitmClear: true }
]
const MIC_ALERT = {
  id: 'proof-watchdog-mic',
  check: 'mic-muted',
  severity: 'warning',
  state: 'open',
  since: '2026-12-11T10:00:05Z',
  title: 'Microphone is muted',
  detail: 'You have been muted for 30s.',
  source: 'desktop',
  fixes: [
    { kind: 'unmute', label: 'Unmute' },
    { kind: 'open-audio', label: 'Open Audio' }
  ]
}
// A pushed live session (`recording.status` streaming): only the app hears it, so nothing records or streams.
const SESSION = 'audio-proof-live'
const LIVE = {
  event: 'recording.status',
  payload: {
    state: 'streaming',
    sessionId: SESSION,
    streamUrl: 'rtmp://127.0.0.1/live/proof',
    startedAt: '2026-12-11T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const ECHO = {
  event: 'health.event',
  payload: {
    id: 'audio-proof-echo',
    sessionId: SESSION,
    level: 'warn',
    code: 'system-audio-echo-paused',
    message: 'System audio paused: the stream is coming back as an echo.',
    permissionPane: null,
    createdAt: '2026-12-11T10:00:02.000Z'
  },
  wait: 1000
}
const shortcuts = (value) => ({
  cmd: ['studio-put-setting', { key: 'globalShortcuts', value }],
  wait: 800
})

export const SCENARIOS = [
  // P200, P203, P204, P205, P207: the microphone strip with a microphone chosen.
  { id: 'audio-mic', open: STUDIO, steps: [pickMic], close: [], finally: [] },
  // P201, P205: muted: the chip says so and the meter dims.
  {
    id: 'audio-muted',
    open: STUDIO,
    steps: [
      pickMic,
      mute(false),
      { click: { id: 'studio-mic-mute' }, wait: 800 },
      { check: { has: ['Muted'], timeoutMs: 12000 } }
    ],
    close: [],
    finally: [mute(false)]
  },
  // P206: a takeover on air holds the microphone and says why.
  {
    id: 'audio-takeover',
    open: STUDIO,
    // Each look runs the steps again: the takeover ends (giving its mute back) before it goes on air again.
    steps: [
      pickMic,
      ...TAKEOVER_OFF,
      mute(false),
      ...TAKEOVER_ON,
      {
        check: { has: ['Your microphone comes back on when the takeover ends.'], timeoutMs: 12000 }
      }
    ],
    close: [],
    finally: [...TAKEOVER_OFF, mute(false)]
  },
  // P208: a session runs but sends no microphone level.
  {
    id: 'audio-level-unavailable',
    open: STUDIO,
    steps: [
      { ...pickMic, optional: true },
      { ...mute(false), optional: true },
      // A second look runs the steps again over a session that already runs.
      {
        cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }],
        optional: true,
        wait: 2500
      }
    ],
    close: [],
    finally: [
      {
        cmd: ['os-integration-parity-seed', { liveSessionStopTest: false }],
        optional: true,
        wait: 1500
      }
    ]
  },
  // P219: a notice's "Open Audio" lands on the microphone picker.
  {
    id: 'audio-open-audio',
    open: STUDIO,
    steps: [
      pickMic,
      { cmd: ['studio-watchdog-seed', { alerts: [MIC_ALERT] }], wait: 800 },
      { click: { name: 'Open Audio', role: 'button' }, wait: 800 },
      { check: { focused: 'combo-box Microphone' } }
    ],
    close: [],
    finally: [ESC, { cmd: ['studio-watchdog-seed', { alerts: [] }], wait: 500 }]
  },
  // P202: the mute key's chip.
  {
    id: 'audio-mute-key',
    open: STUDIO,
    steps: [pickMic, mute(false), shortcuts({ micToggle: 'Control+Alt+M' })],
    close: [],
    finally: [shortcuts({})]
  },
  // P207: Gain off its default shows its reset readout.
  {
    id: 'audio-gain',
    open: STUDIO,
    steps: [pickMic, audio({ microphoneGainDb: 6 })],
    close: [],
    finally: [audio({ microphoneGainDb: 0 })]
  },
  // P209-P214: System audio turned on.
  {
    id: 'audio-system-on',
    open: STUDIO,
    steps: [pickMic, audio({ systemAudioEnabled: true, systemAudioGainDb: 3 })],
    close: [],
    finally: [audio({ systemAudioEnabled: false, systemAudioGainDb: 0 })]
  },
  // P217: the echo guard paused System audio for the session that runs; Resume is offered (never pressed).
  {
    id: 'audio-system-echo',
    open: STUDIO,
    // Each look runs the steps again over the pushed session, which refuses a device change: both may be refused.
    steps: [
      { ...pickMic, optional: true },
      { ...audio({ systemAudioEnabled: true }), optional: true },
      LIVE,
      ECHO,
      { check: { has: ['Resume'], timeoutMs: 6000 } }
    ],
    close: [],
    finally: [IDLE, audio({ systemAudioEnabled: false })]
  },
  // P218: Ctrl+↓ moves from the microphone strip to System audio's, Ctrl+↑ back.
  {
    id: 'audio-strip-keys',
    open: STUDIO,
    steps: [
      pickMic,
      { cmd: ['ui-focus', { label: 'Mute microphone', role: 'button' }], wait: 300 },
      { key: 'ArrowDown', mods: ['meta'], wait: 300 },
      { check: { focused: 'group System audio' } },
      { key: 'ArrowUp', mods: ['meta'], wait: 300 },
      { check: { focused: 'group Microphone' } }
    ],
    close: [],
    finally: []
  }
]

export const PRIVATE_STATES = Object.freeze([])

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

export const ROWS = [
  text('P200', 'The "Microphone" title', ['audio-mic'], '^Microphone$'),
  text('P201', 'The "Muted" chip', ['audio-muted'], '^Muted$'),
  text('P202', 'The mute key chip', ['audio-mute-key'], '^Ctrl\\+Alt\\+M$'),
  control('P203', 'The mute toggle', ['audio-mic'], '^Mute microphone$', 'button'),
  control('P204', 'The microphone picker', ['audio-mic'], '^Microphone$', 'combo-box'),
  text('P205', 'The level meter', ['audio-mic', 'audio-muted'], '^Microphone level'),
  control('P207', 'The Gain fader', ['audio-mic'], '^Microphone gain', 'slider'),
  control(
    'P207',
    'Its reset readout',
    ['audio-gain'],
    '^\\+6\\.0 dB\\. Reset to 0\\.0 dB$',
    'button'
  ),
  text('P206', 'The takeover chip', ['audio-takeover'], '^Muted for takeover$'),
  text(
    'P206',
    'The takeover hint',
    ['audio-takeover'],
    '^Your microphone comes back on when the takeover ends\\.$'
  ),
  text(
    'P208',
    'Level unavailable',
    ['audio-level-unavailable'],
    '^Level unavailable\\. The meter shows only what your recording and stream hear\\.$'
  ),
  control('P218', 'Ctrl+↑/↓ land on the strips', ['audio-strip-keys'], '^System audio$', 'group'),
  control(
    'P219',
    'Open Audio lands on the picker',
    ['audio-open-audio'],
    '^Microphone$',
    'combo-box'
  ),
  text('P209', 'The "System audio" row', ['audio-system-on'], '^System audio$'),
  control('P210', 'The System audio switch', ['audio-system-on'], '^System audio$', 'switch'),
  text('P211', 'Its status chip', ['audio-system-on'], '^On$'),
  text('P212', 'Its level meter', ['audio-system-on'], '^System audio level$', 'meter'),
  text(
    'P213',
    'The Clips-off idle line',
    ['audio-system-on'],
    '^Level shows while you record, go live, or keep Clips on\\.$'
  ),
  text(
    'P217',
    'The echo alert',
    ['audio-system-echo'],
    '^Paused: your stream is playing on this PC and coming back as an echo\\. Mute that tab, then resume\\.$'
  ),
  control('P217', 'Its "Resume"', ['audio-system-echo'], '^Resume$', 'button'),
  text('P211', 'The chip while paused', ['audio-system-echo'], '^Paused$'),
  control('P214', 'System audio Gain', ['audio-system-on'], '^System audio gain', 'slider'),
  control('P214', 'Its reset readout', ['audio-system-on'], '^\\+3\\.0 dB\\. Reset to', 'button')
]
