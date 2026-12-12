// Windows parity proof for the Sources page's Audio column (docs/gpui/parity.md P426, P427, P429-P438, P441-P444,
// P446-P451): the description and the room's "Room microphone" alert, Ctrl+↑/↓ between the strips, the Microphone
// strip (chip, mute, picker, empty line, level, Gain, the level unavailable lines, Noise reduction, More's sync), the
// System audio strip (row, switch, level or idle line, Gain, the echo alert's Resume, More's echo guard and notes) and
// the Sounds strip (level or idle line, Level, Hear sounds yourself).
//
//   VIDEORC_CAPTION_CONTRACT_TEST=1 node scripts/parity-proof.mjs --mitm --build target/debug --area sources-audio \
//     --scenarios scripts/lib/parity-proof-sources-audio.mjs --rows scripts/lib/parity-proof-sources-audio.mjs \
//     --out <records dir>
//
// Silent. The microphone is the debug build's synthetic one (`VIDEORC_CAPTION_CONTRACT_TEST=1`,
// `microphone:coreaudio:4294967295`), and its level comes from the backend's fixture tone (`audio.test.inject-pcm`)
// written into the recording's bus, never to a speaker. The one recording uses the test pattern and that microphone and
// stays in the proof's own profile. No sound is pressed or previewed: Hear sounds yourself is switched with nothing
// playing. The room is `gallery-seed-show-stage` (an in-app CloudStatus, no network, no media). The echo alert is a
// pushed `health.event` over a pushed live session (`--mitm`); Resume is never pressed. The missing microphone is a
// DirectShow id no device has. The walk types Ctrl+↑/↓ only.

const SOURCES = { tab: 'sources' }
const TEST_MIC = 'microphone:coreaudio:4294967295'
// "Videorc proof missing microphone", as the Windows picker's ids carry a DirectShow name (hex).
const MISSING_MIC = `microphone:windows-dshow:${Buffer.from('Videorc proof missing microphone', 'utf8').toString('hex')}`

const pick = (microphoneId) => ({
  cmd: ['select-microphone-device', { microphoneId, settleMs: 1500 }],
  wait: 500
})
const pickMic = pick(TEST_MIC)
const micOff = { cmd: ['select-microphone-device', { off: true }], wait: 800 }
const audio = (patch) => ({
  cmd: ['studio-capture-configure', { config: { audio: patch } }],
  wait: 800
})
const mute = (muted) => ({ cmd: ['studio-microphone-mute', { muted }], wait: 800 })
const ROOM_OPEN = { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 2500 }
const ROOM_NONE = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 800 }

// A pushed live session (`recording.status` streaming): only the app hears it, so nothing records or streams.
const SESSION = 'sources-audio-proof-live'
const LIVE = {
  event: 'recording.status',
  payload: {
    state: 'streaming',
    sessionId: SESSION,
    streamUrl: 'rtmp://127.0.0.1/live/proof',
    startedAt: '2026-12-12T03:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const ECHO = {
  event: 'health.event',
  payload: {
    id: 'sources-audio-proof-echo',
    sessionId: SESSION,
    level: 'warn',
    code: 'system-audio-echo-paused',
    message: 'System audio paused: the stream is coming back as an echo.',
    permissionPane: null,
    createdAt: '2026-12-12T03:00:02.000Z'
  },
  wait: 1000
}

// The recording: the test pattern and the synthetic microphone, in the proof's profile. A second look runs the steps
// again over the recording that already runs, so its start is optional.
const RECORD = [
  { cmd: ['enable-synthetic-source', { settleMs: 1000 }], optional: true, wait: 500 },
  { ...pickMic, optional: true },
  { ...mute(false), optional: true },
  { cmd: ['studio-record', { timeoutMs: 30000 }], optional: true, wait: 1500 }
]
const STOP = { cmd: ['studio-stop', { timeoutMs: 60000 }], optional: true, wait: 1500 }
// The fixture tone into the recording's bus (never a speaker), long enough for the shots that follow.
const TONE = {
  run: async ({ command }) => {
    const state = await command('studio-state', {})
    const sessionId = state?.status?.sessionId ?? state?.state?.status?.sessionId
    if (!sessionId) throw new Error('No session is recording.')
    await command('backend-debug-rpc', {
      method: 'audio.test.inject-pcm',
      params: { sessionId, durationMs: 6000, rawPeak: 0.3 },
      timeoutMs: 10000
    })
  },
  wait: 300
}

export const SCENARIOS = [
  // P426, P432, P433, P437, P441, P442, P449-P451: no microphone chosen, nothing running.
  { id: 'sources-audio-idle', open: SOURCES, steps: [micOff], close: [], finally: [] },
  // P431, P434, P435, P437: the synthetic microphone chosen.
  {
    id: 'sources-audio-mic',
    open: SOURCES,
    steps: [pickMic, mute(false)],
    close: [],
    finally: [micOff]
  },
  // P432: the picker chooses a microphone at once, no Save.
  {
    id: 'sources-audio-pick',
    open: SOURCES,
    steps: [
      micOff,
      { check: { has: ['No microphone selected.'] } },
      { click: { name: 'Microphone', role: 'combo-box' }, wait: 800 },
      { click: { name: 'Videorc test microphone' }, wait: 1500 },
      { check: { lacks: ['No microphone selected.'], timeoutMs: 8000 } }
    ],
    close: [],
    finally: [{ key: 'Escape', wait: 300 }, micOff]
  },
  // P430, P431: muted: the chip says so and the toggle reads Unmute.
  {
    id: 'sources-audio-muted',
    open: SOURCES,
    steps: [
      pickMic,
      mute(true),
      { check: { has: ['Muted', 'Unmute microphone'], timeoutMs: 8000 } }
    ],
    close: [],
    finally: [mute(false), micOff]
  },
  // P435: Gain off its default shows its reset readout.
  {
    id: 'sources-audio-gain',
    open: SOURCES,
    steps: [pickMic, audio({ microphoneGainDb: 6 })],
    close: [],
    finally: [audio({ microphoneGainDb: 0 }), micOff]
  },
  // P437: Noise reduction on.
  {
    id: 'sources-audio-noise',
    open: SOURCES,
    steps: [pickMic, audio({ microphoneNoiseSuppression: 'rnnoise' })],
    close: [],
    finally: [audio({ microphoneNoiseSuppression: 'off' }), micOff]
  },
  // P438: More's Microphone sync, set by the user: its tag, readout and Reset.
  {
    id: 'sources-audio-sync',
    open: SOURCES,
    steps: [
      pickMic,
      audio({ microphoneSyncOffsetMs: 40, microphoneSyncOffsetUserSet: true }),
      { click: { name: 'More microphone settings' }, unless: 'Microphone sync', wait: 800 },
      { check: { has: ['Microphone sync', 'Sync +40 ms'], timeoutMs: 6000 } }
    ],
    close: [],
    finally: [audio({ microphoneSyncOffsetMs: 0, microphoneSyncOffsetUserSet: false }), micOff]
  },
  // P429: Ctrl+↓ moves from the Microphone strip to System audio's and on to Sounds; Ctrl+↑ back.
  {
    id: 'sources-audio-strip-keys',
    open: SOURCES,
    steps: [
      pickMic,
      // ui-focus refuses a node outside the window: from the top, where the Microphone strip is.
      { scroll: { dy: -5000 }, wait: 400 },
      { cmd: ['ui-focus', { label: 'More microphone settings', role: 'button' }], wait: 300 },
      { key: 'ArrowDown', mods: ['meta'], wait: 300 },
      { check: { focused: 'group System audio' } },
      { key: 'ArrowDown', mods: ['meta'], wait: 300 },
      { check: { focused: 'group Sounds' } },
      { key: 'ArrowUp', mods: ['meta'], wait: 300 },
      { check: { focused: 'group System audio' } }
    ],
    close: [],
    finally: [micOff]
  },
  // P426, P427: a room is open: the "Room microphone" alert leads the column.
  {
    id: 'sources-audio-room',
    open: SOURCES,
    steps: [pickMic, ROOM_OPEN, { check: { has: ['Room microphone'], timeoutMs: 8000 } }],
    close: [],
    finally: [ROOM_NONE, micOff]
  },
  // P441-P444: System audio on, nothing running: its row, switch, idle line and Gain off its default.
  {
    id: 'sources-audio-system-on',
    open: SOURCES,
    steps: [audio({ systemAudioEnabled: true, systemAudioGainDb: 3 })],
    close: [],
    finally: [audio({ systemAudioEnabled: false, systemAudioGainDb: 0 })]
  },
  // P447, P448: More's echo guard and notes.
  {
    id: 'sources-audio-system-more',
    open: SOURCES,
    steps: [
      audio({ systemAudioEnabled: true }),
      {
        click: { name: 'More System audio settings' },
        unless: 'Pause if your stream echoes back',
        wait: 800
      },
      { check: { has: ['Pause if your stream echoes back'], timeoutMs: 6000 } }
    ],
    close: [],
    finally: [audio({ systemAudioEnabled: false })]
  },
  // P446: the echo guard paused System audio for the session that runs; Resume is offered (never pressed).
  {
    id: 'sources-audio-system-echo',
    open: SOURCES,
    steps: [
      { ...audio({ systemAudioEnabled: true }), optional: true },
      LIVE,
      ECHO,
      { check: { has: ['Resume'], timeoutMs: 6000 } }
    ],
    close: [],
    finally: [IDLE, audio({ systemAudioEnabled: false })]
  },
  // P430, P436: the chosen microphone isn't connected (written to the settings: the picker lists only devices there
  // are): "Not found", and the standing-by microphone can't open it.
  {
    id: 'sources-audio-mic-missing',
    open: SOURCES,
    steps: [
      {
        cmd: ['studio-capture-configure', { config: { sources: { microphoneId: MISSING_MIC } } }],
        wait: 2500
      },
      { check: { has: ['Not found'], timeoutMs: 10000 } }
    ],
    close: [],
    finally: [micOff]
  },
  // P434, P449: recording: the microphone's level moves with the fixture tone; the Sounds level shows.
  {
    id: 'sources-audio-recording',
    open: SOURCES,
    steps: [
      ...RECORD,
      TONE,
      {
        check: {
          cmd: ['ui-find', { label: 'Microphone level', role: 'meter' }],
          fields: { element: { value: /^[1-9]/ } },
          timeoutMs: 5000
        }
      },
      { check: { has: ['Sounds level'], timeoutMs: 5000 } }
    ],
    // A look change redraws: the tone plays again for its shots.
    close: [],
    finally: [STOP, micOff]
  },
  // P450: the Sounds Level dragged to its far end and let go: its readout offers Reset.
  {
    id: 'sources-audio-sounds-level',
    open: SOURCES,
    steps: [
      // The Sounds strip is last: from the bottom, where its slider is inside the window.
      { scroll: { dy: 5000 }, wait: 500 },
      {
        run: async ({ command }) => {
          const { element } = await command('ui-find', { label: 'Sounds level', role: 'slider' })
          const { x, y, width, height } = element.bounds
          const midY = Math.round(y + height / 2)
          await command('ui-drag', {
            fromX: Math.round(x + width / 2),
            fromY: midY,
            toX: Math.round(x + width - 2),
            toY: midY,
            steps: 12
          })
        },
        optional: true,
        wait: 1200
      },
      { check: { has: [{ id: 'sounds-level-reset' }], timeoutMs: 6000 } }
    ],
    close: [],
    finally: [{ click: { id: 'sounds-level-reset' }, opt: true, wait: 800 }]
  },
  // P451: Hear sounds yourself (on by default) switched with nothing playing (silent): it flips, then flips back.
  {
    id: 'sources-audio-hear-sounds',
    open: SOURCES,
    steps: [
      { scroll: { dy: 5000 }, wait: 500 },
      {
        run: async ({ command, sleep }) => {
          const read = async () =>
            (await command('ui-find', { label: 'Hear sounds yourself', role: 'switch' })).element
              ?.checked
          const before = await read()
          await command('ui-click', {
            label: 'Hear sounds yourself',
            role: 'switch',
            timeoutMs: 4000
          })
          let after = before
          for (let i = 0; i < 20 && after === before; i += 1) {
            await sleep(250)
            after = await read()
          }
          if (after === before) throw new Error(`Hear sounds yourself stayed ${before}.`)
          // Back as it was.
          await command('ui-click', {
            label: 'Hear sounds yourself',
            role: 'switch',
            timeoutMs: 4000
          })
          await sleep(800)
          if ((await read()) !== before)
            throw new Error('Hear sounds yourself did not switch back.')
        },
        firstLook: true
      }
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
  text(
    'P426',
    'The Audio description',
    ['sources-audio-idle'],
    '^What your recording and stream hear, after gain\\. Nothing is processed automatically\\.$'
  ),
  text('P427', 'The "Room microphone" alert', ['sources-audio-room'], '^Room microphone$'),
  text(
    'P427',
    'Its processing detail',
    ['sources-audio-room'],
    '^Sent natively\\. Gain, mute, noise reduction and sync offset apply as set here\\. No echo cancellation: use headphones\\.$'
  ),
  control(
    'P429',
    'Ctrl+↑/↓ land on the strips',
    ['sources-audio-strip-keys'],
    '^System audio$',
    'group'
  ),
  text('P430', 'The "Muted" chip', ['sources-audio-muted'], '^Muted$'),
  text('P430', 'The "Not found" chip', ['sources-audio-mic-missing'], '^Not found$'),
  control('P431', 'The mute toggle', ['sources-audio-mic'], '^Mute microphone$', 'button'),
  control(
    'P431',
    'Muted, it reads Unmute',
    ['sources-audio-muted'],
    '^Unmute microphone$',
    'button'
  ),
  control(
    'P432',
    'The microphone picker',
    ['sources-audio-idle', 'sources-audio-pick'],
    '^Microphone$',
    'combo-box'
  ),
  text('P433', 'The empty line', ['sources-audio-idle'], '^No microphone selected\\.$'),
  text(
    'P434',
    'The level meter',
    ['sources-audio-mic', 'sources-audio-recording'],
    '^Microphone level$',
    'meter'
  ),
  control('P435', 'The Gain fader', ['sources-audio-mic'], '^Microphone gain$', 'slider'),
  control(
    'P435',
    'Its reset readout',
    ['sources-audio-gain'],
    '^\\+6\\.0 dB\\. Reset to 0\\.0 dB$',
    'button'
  ),
  text(
    'P436',
    'The idle line',
    ['sources-audio-mic-missing'],
    '^Live level unavailable\\. Recording still works\\.$'
  ),
  control(
    'P437',
    'Noise reduction',
    ['sources-audio-mic', 'sources-audio-noise'],
    '^Noise reduction$',
    'switch'
  ),
  control('P438', 'More: Microphone sync', ['sources-audio-sync'], '^Microphone sync$', 'slider'),
  text('P438', 'Its tag', ['sources-audio-sync'], '^Sync \\+40 ms$'),
  control('P438', 'Its Reset', ['sources-audio-sync'], '^Reset$', 'button'),
  text(
    'P441',
    'The "System audio" row',
    ['sources-audio-idle'],
    '^Everything your PC plays, except Videorc\\.$'
  ),
  control(
    'P442',
    'The System audio switch',
    ['sources-audio-idle', 'sources-audio-system-on'],
    '^System audio$',
    'switch'
  ),
  text(
    'P443',
    'The System audio meter',
    ['sources-audio-system-on'],
    '^System audio level$',
    'meter'
  ),
  control(
    'P444',
    'System audio Gain',
    ['sources-audio-system-on'],
    '^System audio gain$',
    'slider'
  ),
  control(
    'P444',
    'Its reset readout',
    ['sources-audio-system-on'],
    '^\\+3\\.0 dB\\. Reset to',
    'button'
  ),
  text(
    'P446',
    'The echo alert',
    ['sources-audio-system-echo'],
    '^Paused: your stream is playing on this PC and coming back as an echo\\. Mute that tab, then resume\\.$'
  ),
  control('P446', 'Its "Resume"', ['sources-audio-system-echo'], '^Resume$', 'button'),
  control(
    'P447',
    'More: the echo guard',
    ['sources-audio-system-more'],
    '^Pause if your stream echoes back$',
    'switch'
  ),
  text(
    'P448',
    'The tab note',
    ['sources-audio-system-more'],
    '^• Your own stream open in a browser tab is captured too'
  ),
  text(
    'P448',
    'The headphones note',
    ['sources-audio-system-more'],
    '^• Use headphones so your microphone'
  ),
  text(
    'P449',
    'The Sounds idle line',
    ['sources-audio-idle'],
    '^Level shows while recording or live\\.$'
  ),
  text(
    'P449',
    'The Sounds level, recording',
    ['sources-audio-recording'],
    '^Sounds level$',
    'meter'
  ),
  control('P450', 'The Sounds Level', ['sources-audio-idle'], '^Sounds level$', 'slider'),
  control(
    'P450',
    'Let go, it offers Reset',
    ['sources-audio-sounds-level'],
    'Reset to 0\\.0 dB$',
    'button'
  ),
  control(
    'P451',
    'Hear sounds yourself',
    ['sources-audio-idle', 'sources-audio-hear-sounds'],
    '^Hear sounds yourself$',
    'switch'
  )
]
