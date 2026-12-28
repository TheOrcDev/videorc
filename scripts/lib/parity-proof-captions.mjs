// Windows parity proof for the Captions page (docs/gpui/parity.md P626 to P645): the preview, the
// Live captions controls, the status the backend reports, the live strip and the host transcript.
//
// Fake data only. A Premium account is a launch override (the page reads the plan once per
// connection); the caption runtime never starts: `captions.start`, `captions.stop`, the style and
// the room's overlay are mitm answers, so no microphone is transcribed and nothing reaches a
// caption service. The statuses and lines are backend events the proof pushes
// (`captions.status`, `captions.update`), the room is the debug `gallery-seed-show-stage`, and the
// host transcript is a mitm answer. "View Premium" and the reader are never pressed. The locked
// page (P629) is `parity-proof-captions-locked.mjs`, a run without the override.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area captions \
//     --scenarios scripts/lib/parity-proof-captions.mjs --rows scripts/lib/parity-proof-captions.mjs

const ok = (payload) => ({ ok: true, payload })
const fail = (code) => ({ ok: false, error: { code, message: 'Proof: no transcript.' } })

export const LAUNCH = {
  initOverrides: {
    'account.get': ok({ status: 'signed-in' }),
    'entitlements.get': {
      patch: { tier: 'premium', capabilities: [{ featureId: 'cloud-ai', state: 'enabled' }] }
    },
    'captions.start': ok({}),
    'captions.stop': ok({}),
    'captions.style.set': ok({}),
    'captions.overlay.set': ok({}),
    'captions.overlay.clear': ok({}),
    'cloud.speech.overlay': ok({}),
    'cloud.speech.transcript': ok([
      { offsetSeconds: 1.5, text: 'Welcome to the proof show.' },
      { offsetSeconds: 4.2, text: 'This line is fake.' }
    ])
  }
}

const CAPTIONS = { tab: 'captions' }
const SWITCH = { click: { name: 'Live captions', role: 'switch' }, wait: 1000 }
const status = (fields) => ({ event: 'captions.status', payload: fields, wait: 800 })
const IDLE = [status({ state: 'idle' }), { event: 'captions.cleared', payload: {}, wait: 300 }]
const ROOM_ON = { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 1500 }
const ROOM_OFF = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], optional: true, wait: 800 }
const LINE = {
  event: 'captions.update',
  payload: { sessionClientId: 'proof', seq: 1, kind: 'final', text: 'Hello from the proof.' },
  wait: 600
}
// The host transcript sits below the controls: wheel over the controls' column (the window's
// centre is over the preview, which doesn't scroll them).
const TO_TRANSCRIPT = {
  scroll: { label: 'Captions on other pages', role: 'list', dy: 2000 },
  wait: 500
}
// Captions on for one look, off again after it (the switch toggles the saved setting).
const ON = { steps: [SWITCH], close: [SWITCH, ...IDLE] }

export const SCENARIOS = [
  {
    // P626 to P628, P630, P635 to P637, P639 to P641, P643: the page with captions off.
    id: 'cap-off',
    open: CAPTIONS,
    steps: [],
    expect: ['Caption preview', 'Sample', 'Live captions', 'Show captions on'],
    close: []
  },
  {
    // P630: on, Ready until a recording or livestream; P638: the month's allowance.
    id: 'cap-on',
    open: CAPTIONS,
    steps: [SWITCH, status({ state: 'ready', desiredEnabled: true, remainingSeconds: 3600 })],
    expect: ['Ready'],
    close: ON.close
  },
  {
    // P642: listening, the strip, then a line in it.
    id: 'cap-listening',
    open: CAPTIONS,
    steps: [SWITCH, status({ state: 'listening', desiredEnabled: true }), LINE],
    expect: ['Listening', 'Hello from the proof.'],
    close: ON.close
  },
  {
    // P632: a room open captions the guests only, never the host; P631: a failed start offers Retry;
    // P644: the host transcript.
    id: 'cap-room',
    open: CAPTIONS,
    steps: [
      ROOM_ON,
      SWITCH,
      status({
        state: 'error',
        desiredEnabled: true,
        message: 'Proof: the caption service refused.'
      }),
      TO_TRANSCRIPT,
      { click: { name: 'Refresh transcript' }, wait: 1200 }
    ],
    expect: [
      "Captions can't hear you during a talk show",
      'Retry',
      'Host transcript',
      'Welcome to the proof show.'
    ],
    // Back up to the switch, wheeling over the transcript (in view at the bottom).
    close: [
      { scroll: { label: 'Host transcript', role: 'heading', dy: -4000 }, wait: 500 },
      ...ON.close
    ],
    finally: [ROOM_OFF]
  },
  {
    // P645: the transcript can't load.
    id: 'cap-transcript-failed',
    open: CAPTIONS,
    steps: [
      ROOM_ON,
      { mitm: { 'cloud.speech.transcript': fail('not-found') }, wait: 100 },
      TO_TRANSCRIPT,
      { click: { name: 'Refresh transcript' }, wait: 1200 }
    ],
    expect: ['The host transcript is unavailable for this room.'],
    close: [],
    finally: [{ mitm: { 'cloud.speech.transcript': ok([]) }, wait: 100 }, ROOM_OFF]
  }
]

const control = (row, title, states, label, role = 'button', id) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role,
  ...(id ? { id } : {})
})
const text = (row, title, states, label, id) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role: null,
  ...(id ? { id } : {})
})

export const ROWS = [
  text('P626', '"Caption preview"', ['cap-off'], '^Caption preview$'),
  text('P626', '"Sample" badge', ['cap-off'], '^Sample$'),
  text('P626', 'The sample caption', ['cap-off'], '.', 'caption-preview-text'),
  text(
    'P627',
    'Preview info line',
    ['cap-off'],
    '^\\d+ × \\d+ · (Top|Bottom)$',
    'caption-preview-info'
  ),
  control('P628', '"Preview background"', ['cap-off'], '^(Dark|Light|Mixed)$', 'radio-button'),
  control('P630', 'Switch "Live captions"', ['cap-off', 'cap-on'], '^Live captions$', 'switch'),
  text(
    'P630',
    'Off hint',
    ['cap-off'],
    '^Puts captions on your livestream\\.',
    'captions-switch-line'
  ),
  text('P630', 'Status word', ['cap-on'], '^Ready$'),
  control('P631', '"Retry"', ['cap-room'], '^Retry$'),
  text(
    'P632',
    'Alert "Captions can\'t hear you during a talk show"',
    ['cap-room'],
    "^Captions can't hear you during a talk show"
  ),
  control('P635', '"Show captions on"', ['cap-off'], '^Live stream only$', 'radio-button'),
  control('P636', '"Microphone" row', ['cap-off'], '^Microphone, '),
  control('P637', '"Placement" row', ['cap-off'], '^Placement, '),
  text('P638', '"Allowance" row', ['cap-on'], '^Allowance, 60 min left this month$'),
  control('P639', '"Style"', ['cap-off'], '^Classic$'),
  control('P640', '"Text size"', ['cap-off'], '^Medium$', 'radio-button'),
  control('P641', '"Spoken language"', ['cap-off'], '^Spoken language$', 'combo-box'),
  text('P642', '"Listening…" / a line', ['cap-listening'], '^Hello from the proof\\.$'),
  control('P643', '"Open Captions reader"', ['cap-off'], '^Open Captions reader$'),
  text('P644', '"Host transcript"', ['cap-room'], '^Host transcript$'),
  control('P644', '"Refresh transcript"', ['cap-room'], '^Refresh transcript$'),
  text('P644', 'A transcript line', ['cap-room'], '^Welcome to the proof show\\.$'),
  text(
    'P645',
    'Alert "The host transcript is unavailable for this room."',
    ['cap-transcript-failed'],
    '^The host transcript is unavailable for this room\\.$'
  )
]
