// Windows parity proof for the Sources page's Video column (docs/gpui/parity.md P411, P412, P414, P415, P417-P421):
// the section's words, the Screen row's status, facts and scene line with Open Scenes, and the Camera row's status,
// picker, facts, format shortfall and Low-light compensation switch.
//
//   pnpm proof:parity --mitm --keywalk --camera --build target/debug --area video-column \
//     --scenarios scripts/lib/parity-proof-video-column.mjs \
//     --rows scripts/lib/parity-proof-video-column.mjs
//
// Fake data only, but for the last state. The camera is the debug build's fixture camera (`--camera`, a drawn figure,
// no device), chosen with the debug `select-camera-device` command and switched off after each state; its live status
// is a pushed `preview.camera.status`. The shortfall is a `diagnostics.stats` answer the backend proxy patches (and a
// pushed one), and Low-light the proxy's answer to `camera.lowLight.get`; the switch is never flipped, so no camera
// control is written. Open Scenes is pressed once and lands on the Studio page, where no key is typed. The last state
// shares a real display (the debug `select-screen-device`) for its status and size, and puts the synthetic source back
// after. Nothing records and nothing plays.

const SOURCES = { tab: 'sources' }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 300 }
const FIXTURE_CAMERA_ID = 'camera:avfoundation-native:766964656f72632d666978747572652d63616d657261'
const CAMERA_ON = { cmd: ['select-camera-device', { settleMs: 400 }], wait: 1500 }
const CAMERA_OFF = {
  cmd: ['select-camera-device', { off: true, settleMs: 300 }],
  optional: true,
  wait: 800
}
const MITM_CLEAR = { mitmClear: true, wait: 200 }
const STATS_OFF = { event: 'diagnostics.stats', payload: {}, wait: 600 }

const CAMERA_LIVE = {
  state: 'live',
  selectedFormatWidth: 1280,
  selectedFormatHeight: 720,
  selectedFormatMaxFps: 30,
  targetFps: 30
}
const CAMERA_STATUS = [
  { event: 'preview.camera.status', payload: CAMERA_LIVE, wait: 400 },
  { event: 'preview.camera.status', payload: CAMERA_LIVE, wait: 900 }
]
const SCREEN_LIVE = { state: 'live', width: 1920, height: 1080 }

// A 640×480 camera at 15 fps asked for 1080p30, with one format: it can't reach the rate.
const SHORT_STATS = {
  previewCameraState: 'live',
  previewCameraRequestedWidth: 1920,
  previewCameraRequestedHeight: 1080,
  previewCameraSelectedFormatWidth: 640,
  previewCameraSelectedFormatHeight: 480,
  previewCameraSelectedFormatMaxFps: 15,
  previewCameraStatusMessage: 'Proof camera. Requested 1920x1080@30',
  previewCameraCapabilityFormats: [{ width: 640, height: 480, maxFps: 15 }]
}
const SHORTFALL = [
  { mitm: { 'diagnostics.stats': { patch: SHORT_STATS } }, wait: 200 },
  { event: 'diagnostics.stats', payload: SHORT_STATS, wait: 1500 }
]
const LOW_LIGHT = {
  mitm: {
    'camera.lowLight.get': {
      ok: true,
      payload: { cameraId: FIXTURE_CAMERA_ID, supported: true, compensation: false }
    }
  },
  wait: 200
}

const state = (id, steps, fin = []) => ({
  id,
  open: SOURCES,
  steps: [SCROLL_TOP, ...steps],
  close: [],
  finally: [
    ...fin,
    MITM_CLEAR,
    STATS_OFF,
    CAMERA_OFF,
    { cmd: ['open-tab', SOURCES], wait: 800 },
    SCROLL_TOP
  ]
})
const HAS = (...has) => ({ check: { has, timeoutMs: 8000 } })

const SHORTFALL_WORDS =
  "This camera only offers 640 × 480 at 15 fps, so it can't reach 30 fps. If it's a capture device, set the " +
  'connected HDMI source to a 60Hz/30Hz (NTSC) mode.'

export const SCENARIOS = [
  // P411, P415, P418: the synthetic screen, the camera off.
  state('vc-idle', [CAMERA_OFF]),
  // P417, P420: the fixture camera live.
  state('vc-camera', [CAMERA_ON, ...CAMERA_STATUS, HAS({ role: 'label', label: 'Receiving' })]),
  // P419: the camera can't meet the rate.
  state('vc-shortfall', [CAMERA_ON, ...CAMERA_STATUS, ...SHORTFALL]),
  // P421: a camera with the control (the proxy's answer; the camera is chosen after it, so it is read).
  state('vc-low-light', [
    CAMERA_OFF,
    LOW_LIGHT,
    CAMERA_ON,
    HAS({ role: 'switch', label: 'Low-light compensation' })
  ]),
  // P415: Open Scenes goes to the Studio page's Scenes.
  state('vc-open-scenes', [
    { click: { name: 'Open Scenes', role: 'button' }, wait: 1500 },
    HAS({ role: 'heading', label: 'Studio' })
  ]),
  // P412, P414: a real display shared, live.
  state(
    'vc-screen',
    [
      { cmd: ['select-screen-device', { settleMs: 1500 }], wait: 1500 },
      { event: 'preview.screen.status', payload: SCREEN_LIVE, wait: 900 }
    ],
    [{ click: { name: 'Synthetic diagnostic source', role: 'switch' }, opt: true, wait: 1500 }]
  )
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
  text('P411', 'Section "Video"', ['vc-idle'], '^Video$', 'heading'),
  text('P411', '"What people see."', ['vc-idle'], '^What people see\\.'),
  text('P412', '"Screen" row', ['vc-idle'], '^Screen$'),
  text('P412', 'Screen status chip', ['vc-screen'], '^Receiving$'),
  text('P414', 'Screen facts', ['vc-screen'], '^\\d+ × \\d+$'),
  text('P415', 'Scene line', ['vc-idle'], '^Shown by “'),
  control('P415', '"Open Scenes"', ['vc-idle'], '^Open Scenes$', 'button'),
  text('P415', 'Open Scenes lands on the Studio page', ['vc-open-scenes'], '^Scenes$', 'heading'),
  text('P417', '"Camera" row', ['vc-camera'], '^Camera$'),
  text('P417', 'Camera status chip', ['vc-camera'], '^Receiving$'),
  control('P418', 'Camera picker, off', ['vc-idle'], '^Camera$', 'combo-box'),
  control('P418', 'Camera picker, a camera chosen', ['vc-camera'], '^Camera$', 'combo-box'),
  text('P419', 'Format shortfall', ['vc-shortfall'], `^${esc(SHORTFALL_WORDS)}$`),
  text('P420', 'Camera facts', ['vc-camera'], '^1280 × 720 · 30 fps$'),
  control(
    'P421',
    '"Low-light compensation"',
    ['vc-low-light'],
    '^Low-light compensation$',
    'switch'
  ),
  text(
    'P421',
    'Its description',
    ['vc-low-light'],
    '^Brightens a dark picture, but the camera may drop to half'
  )
]
