// Windows parity proof of the Scene page's Layout section (P499-P511, #2786).
//
// The proof profile's own scenes, Demo (screen only, the test pattern) on stream. Every press is checked by what it did,
// then put back: the orientation goes back to 16:9, the layout to Screen only, framing to Fit, Animate scene changes
// to where it was, and Demo goes back on stream. A scene that shows no screen is added for P504 and deleted again, and
// the test pattern goes off for P508 and on again. The recording that locks the orientation and shows the live hint is a
// `recording.status` event (no session runs; nothing records or goes live). A held switch is held through
// backend-mitm and runs out. The camera is the debug fixture camera, off again after. Nothing plays a sound.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area scene-layout \
//     --scenarios scripts/lib/parity-proof-scene-layout.mjs --rows scripts/lib/parity-proof-scene-layout.mjs

const SCENE = { tab: 'layout' }
const ESC = { key: 'Escape', wait: 300 }
const CANCEL = [{ click: { name: 'Cancel', role: 'button' }, opt: true }, ESC]
const FIND = (selector, element) => ({ check: { cmd: ['ui-find', selector], fields: { element } } })
const RADIO = (label) => ({ label, role: 'radio-button' })
const CHECKED = (label, checked = true) => FIND(RADIO(label), { checked })
const PICK = (label, wait = 2000) => ({ click: { name: label, role: 'radio-button' }, wait })
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })
const CAMERA_ON = { cmd: ['select-camera-device', { settleMs: 250 }], wait: 1200 }
const CAMERA_OFF = { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true }
// Demo back on stream from its Studio card.
const DEMO_ON = [
  { cmd: ['open-tab', { tab: 'studio' }], wait: 1200 },
  { click: { name: 'Demo', role: 'button' }, wait: 1500 },
  { cmd: ['open-tab', { tab: 'layout' }], wait: 1200 }
]
// The scene layout-needs-screen adds, deleted again from the Studio (Demo is on stream by then).
const NO_SCREEN_SCENE = 'Camera only 2'
const DROP_NO_SCREEN = [
  { cmd: ['open-tab', { tab: 'studio' }], wait: 1200 },
  { click: { name: `Actions for ${NO_SCREEN_SCENE}` }, wait: 700, opt: true },
  { click: { name: 'Delete', role: 'menu-item' }, wait: 700, opt: true },
  { click: { name: 'Delete scene', role: 'button' }, wait: 1200, opt: true },
  { check: { lacks: [{ role: 'button', label: NO_SCREEN_SCENE }], timeoutMs: 6000 } },
  { cmd: ['open-tab', { tab: 'layout' }], wait: 1200 }
]
const NO_SCREEN_HINT = 'Choose a screen or window in Sources to use the screen layouts.'
// The proof profile's screen, the test pattern, back on.
const PATTERN_ON = { cmd: ['enable-synthetic-source', { settleMs: 500 }], wait: 1200 }
// A recording, as the backend's status event says it (no session runs; nothing is recorded).
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-scene-layout',
    startedAt: '2026-12-10T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
// A slow switch: the compositor's answer and the layout's apply come 10 s late.
const HOLD_SWITCH = {
  mitm: {
    'compositor.status': { delayMs: 10000 },
    'scene.layout.apply_preview': { delayMs: 10000 },
    'scene.layout.apply_live': { delayMs: 10000 }
  }
}
const LET_SWITCH_END = { mitmClear: true, wait: 11000 }

export const SCENARIOS = [
  // P499, P501, P505, P509-P511: the section as it opens (Demo, Screen only, camera off).
  { id: 'layout-open', open: SCENE, steps: [CHECKED('Screen only'), CHECKED('Horizontal (16:9)')] },
  // P499, P502: 9:16 shows the vertical layouts; back to 16:9.
  {
    id: 'layout-vertical',
    open: SCENE,
    steps: [PICK('Vertical (9:16)', 3000), CHECKED('Vertical (9:16)'), HAS(RADIO('Camera top'))],
    close: [PICK('Horizontal (16:9)', 3000), CHECKED('Horizontal (16:9)')],
    finally: [{ click: { name: 'Horizontal (16:9)', role: 'radio-button' }, opt: true }]
  },
  // P500, P507: a recording locks the orientation with its reason, and the hint says switching applies live.
  {
    id: 'layout-recording',
    open: SCENE,
    steps: [RECORDING, FIND(RADIO('Vertical (9:16)'), { enabled: false })],
    close: [IDLE],
    finally: [IDLE]
  },
  // P501: with a camera, Camera only goes on and back to Screen only.
  {
    id: 'layout-camera-only',
    open: SCENE,
    steps: [CAMERA_ON, PICK('Camera only'), CHECKED('Camera only')],
    close: [PICK('Screen only'), CHECKED('Screen only'), CAMERA_OFF],
    finally: [CAMERA_OFF]
  },
  // P503, P506: a held switch to Camera only: the preset's pending mark and the status line.
  {
    id: 'layout-held',
    open: SCENE,
    steps: [
      CAMERA_ON,
      HOLD_SWITCH,
      { cmd: ['ui-click', RADIO('Camera only')], detach: true, wait: 2500 },
      FIND({ id: 'scene-switch-status' }, { role: 'status', label: /^Camera only · / })
    ],
    close: [LET_SWITCH_END, PICK('Screen only'), CAMERA_OFF],
    finally: [{ mitmClear: true }, CAMERA_OFF]
  },
  // P504: a scene that shows no screen on stream: a screen layout opens Change screen.
  {
    id: 'layout-needs-screen',
    open: SCENE,
    steps: [
      CAMERA_ON,
      // The proof scenes all show the test pattern, so a scene that shows no screen is added for the state
      // (Add scene, Camera only: "Camera only 2", at the end) and put on stream from its Studio card.
      { cmd: ['open-tab', { tab: 'studio' }], wait: 1200 },
      { click: { name: 'Add scene…' }, wait: 900 },
      { click: { id: 'pick-none' }, wait: 500 },
      { click: { id: 'scene-picker-submit' }, wait: 1500 },
      HAS({ role: 'button', label: NO_SCREEN_SCENE }),
      { click: { name: NO_SCREEN_SCENE, role: 'button' }, wait: 2000 },
      FIND({ label: NO_SCREEN_SCENE, role: 'button' }, { checked: true }),
      { cmd: ['open-tab', SCENE], wait: 1500 },
      PICK('Screen only', 1500),
      HAS({ role: 'dialog', label: 'Change screen' })
    ],
    close: [...CANCEL, ...DEMO_ON, ...DROP_NO_SCREEN, CAMERA_OFF],
    finally: [...CANCEL, ...DEMO_ON, ...DROP_NO_SCREEN, CAMERA_OFF]
  },
  // P508: no screen in Sources (the test pattern off, no display or window chosen): the hint and its Open Sources.
  {
    id: 'layout-no-screen',
    open: SCENE,
    steps: [
      {
        cmd: ['studio-capture-configure', { config: { sources: { testPattern: false } } }],
        wait: 1500
      },
      HAS({ role: 'label', label: NO_SCREEN_HINT })
    ],
    close: [
      PATTERN_ON,
      { check: { lacks: [{ role: 'label', label: NO_SCREEN_HINT }], timeoutMs: 6000 } }
    ],
    finally: [PATTERN_ON]
  },
  // P505: Freeform, then back to Screen only.
  {
    id: 'layout-freeform',
    open: SCENE,
    steps: [
      { click: { name: 'Freeform', role: 'button' }, wait: 2000 },
      CHECKED('Screen only', false)
    ],
    close: [PICK('Screen only'), CHECKED('Screen only')]
  },
  // P510: Fill, then Fit again (the profile's own).
  {
    id: 'layout-framing',
    open: SCENE,
    steps: [PICK('Fill', 1500), CHECKED('Fill')],
    close: [PICK('Fit', 1500), CHECKED('Fit')]
  },
  // P511: Animate scene changes on (the profile has it off), then off again.
  {
    id: 'layout-animate',
    open: SCENE,
    steps: [
      { click: { name: 'Animate scene changes', role: 'switch' }, wait: 900 },
      FIND({ label: 'Animate scene changes', role: 'switch' }, { checked: true })
    ],
    close: [
      { click: { name: 'Animate scene changes', role: 'switch' }, wait: 900 },
      FIND({ label: 'Animate scene changes', role: 'switch' }, { checked: false })
    ]
  }
]

const control = (row, title, states, label, role = null, extra = {}) => ({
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
const OPEN = ['layout-open']
const esc = (words) => words.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
const exact = (words) => `^${esc(words)}$`

export const ROWS = [
  control(
    'P499',
    'Orientation "Horizontal (16:9)"',
    OPEN,
    exact('Horizontal (16:9)'),
    'radio-button'
  ),
  control(
    'P499',
    'Orientation "Vertical (9:16)" (switched and back; checked by the state)',
    ['layout-vertical'],
    exact('Vertical (9:16)'),
    'radio-button'
  ),
  text(
    'P500',
    'Orientation locked while recording',
    ['layout-recording'],
    exact('Vertical (9:16)'),
    'radio-button',
    {
      disabled: true
    }
  ),
  text(
    'P500',
    'Lock reason',
    ['layout-recording'],
    exact("The canvas is fixed while you're recording or live. Stop to switch orientation."),
    'label'
  ),
  control('P501', 'Layout "Screen only"', OPEN, exact('Screen only'), 'radio-button'),
  ...['Screen + camera', 'Camera only', 'Side by side'].map((preset) =>
    text('P501', `Layout "${preset}" (off: no camera)`, OPEN, exact(preset), 'radio-button', {
      disabled: true
    })
  ),
  control(
    'P501',
    'Layout "Camera only" with a camera (on and back; checked by the state)',
    ['layout-camera-only'],
    exact('Camera only'),
    'radio-button'
  ),
  ...['Camera top', 'Camera bottom', 'Split', 'Screen + camera', 'Screen only', 'Camera only'].map(
    (preset) =>
      text(
        'P502',
        `Vertical layout "${preset}"`,
        ['layout-vertical'],
        exact(preset),
        'radio-button'
      )
  ),
  text(
    'P503',
    'The held layout keeps its name while it applies',
    ['layout-held'],
    exact('Camera only'),
    'radio-button'
  ),
  text('P503', 'Its pending spinner ("Loading")', ['layout-held'], '^Loading$', 'status'),
  text(
    'P504',
    'A screen layout on a scene with no screen opens Change screen',
    ['layout-needs-screen'],
    exact('Change screen'),
    'dialog'
  ),
  control(
    'P505',
    '"Freeform" (enters it; checked by the state)',
    ['layout-freeform'],
    exact('Freeform'),
    'button'
  ),
  text(
    'P506',
    'Switch status line while a switch is held',
    ['layout-held'],
    '^Camera only · ',
    'status'
  ),
  text(
    'P507',
    'Hint "Switching applies live…" during a session',
    ['layout-recording'],
    exact('Switching applies live. Recording and streaming keep running.'),
    'label'
  ),
  text(
    'P508',
    'Hint "Choose a screen or window in Sources…"',
    ['layout-no-screen'],
    exact(NO_SCREEN_HINT),
    'label'
  ),
  control('P508', 'Its "Open Sources"', ['layout-no-screen'], exact('Open Sources'), 'button'),
  text(
    'P509',
    'Hint "Choose a camera in Sources…"',
    OPEN,
    exact('Choose a camera in Sources to use Camera only and Side by side.'),
    'label'
  ),
  control('P509', 'Its "Open Sources"', OPEN, exact('Open Sources'), 'button'),
  text(
    'P510',
    'Its line for Fit',
    OPEN,
    exact('Shows your whole screen. A screen of another shape gets bars.'),
    'label'
  ),
  text(
    'P510',
    'Its line for Fill',
    ['layout-framing'],
    exact("Fills the frame and crops the edges of your screen that don't fit."),
    'label'
  ),
  control(
    'P510',
    'Screen framing "Fill" (and back to Fit; checked by the state)',
    ['layout-framing'],
    exact('Fill'),
    'radio-button'
  ),
  control('P510', 'Screen framing "Fit" (the profile\'s own)', OPEN, exact('Fit'), 'radio-button'),
  control('P511', '"Animate scene changes"', OPEN, exact('Animate scene changes'), 'switch'),
  control(
    'P511',
    '"Animate scene changes" flipped and back (checked by the state)',
    ['layout-animate'],
    exact('Animate scene changes'),
    'switch'
  )
]
