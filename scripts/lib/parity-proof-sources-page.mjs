// Windows parity proof for the Sources page's frame (docs/gpui/parity.md P401, P402, P404, P407, P408, P410): the intro
// line with Refresh and Refreshing…, Video beside Audio, the camera and microphone permission alerts with their Fix
// buttons, and "Videorc couldn't check every device." with Open Health.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sources-page \
//     --scenarios scripts/lib/parity-proof-sources-page.mjs \
//     --rows scripts/lib/parity-proof-sources-page.mjs
//
// Fake data only. The denied camera and microphone are the debug `os-integration-2-parity-seed` `permissionsOverride`
// over the fixture camera and microphone (`studio-room-fixture-devices`, chosen with `studio-capture-configure`), all
// cleared after. Refreshing… is Refresh pressed while the backend proxy holds `devices.list` (`--mitm`); the device
// warning is the proxy's own `devices.list` answer (no devices and one warning), read on a Refresh, then read for real
// again. A `{ patch }` of the backend's own answer can't hold: the backend also pushes its list as `devices.changed`,
// which replaces the patched warnings.
// Refresh only re-reads the devices. The Fix buttons and Open Health are never pressed, and no device is changed.

const SOURCES = { tab: 'sources' }
const UP = { scroll: { dy: -5000 }, wait: 300 }
const SEED = 'os-integration-2-parity-seed'
const CLEAR = { cmd: [SEED, { clear: true }], optional: true, wait: 400 }
const REFRESH = { click: { id: 'sources-refresh', role: 'button' }, wait: 600 }
const SETTLE = { check: { has: [{ role: 'button', label: 'Refresh' }], timeoutMs: 15000 } }
const WARNING = 'Proof: a capture card did not answer.'

const CHOOSE = (sources) => ({
  cmd: ['studio-capture-configure', { config: { sources } }],
  optional: true,
  wait: 600
})
const FIXTURES = {
  cameraId: 'parity-camera',
  cameraName: 'Parity camera',
  cameraOff: false,
  microphoneId: 'parity-microphone',
  microphoneName: 'Parity microphone'
}
const NONE = {
  cameraId: null,
  cameraName: null,
  cameraOff: true,
  microphoneId: null,
  microphoneName: null
}

export const SCENARIOS = [
  // P401, P402, P404: the page as it opens.
  { id: 'sp-page', open: SOURCES, steps: [UP], close: [], finally: [] },
  // P402: Refresh while the device list is held (Refreshing…).
  {
    id: 'sp-refreshing',
    open: SOURCES,
    steps: [UP, { mitm: { 'devices.list': { delayMs: 8000 } } }, REFRESH],
    close: [],
    finally: [{ mitmClear: true }, SETTLE]
  },
  // P407, P408: the camera and microphone denied. An alert is only for a source someone chose: the fixture camera
  // and microphone are chosen first, and put back to none after.
  {
    id: 'sp-denied',
    open: SOURCES,
    steps: [
      UP,
      { cmd: ['studio-room-fixture-devices', { nativeMicrophone: false }], wait: 300 },
      CHOOSE(FIXTURES),
      {
        cmd: [SEED, { permissionsOverride: { camera: 'denied', microphone: 'denied' } }],
        wait: 1200
      },
      {
        check: {
          has: [{ role: 'button', label: 'Open Camera settings' }],
          timeoutMs: 5000
        }
      }
    ],
    close: [],
    finally: [CLEAR, CHOOSE(NONE)]
  },
  // P410: a device warning the page doesn't know.
  {
    id: 'sp-device-problem',
    open: SOURCES,
    steps: [
      UP,
      { mitm: { 'devices.list': { ok: true, payload: { devices: [], warnings: [WARNING] } } } },
      REFRESH,
      SETTLE
    ],
    close: [],
    finally: [{ mitmClear: true }, REFRESH, SETTLE]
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
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

const PAGE = ['sp-page']
const DENIED = ['sp-denied']

export const ROWS = [
  text(
    'P401',
    'The intro line',
    PAGE,
    '^What gets recorded and streamed\\. Changes apply live\\.$'
  ),
  control('P402', '"Refresh"', PAGE, '^Refresh$', 'button'),
  control('P402', '"Refreshing…"', ['sp-refreshing'], '^Refreshing…$', 'button', {
    disabled: true
  }),
  text('P404', 'Section "Video"', PAGE, '^Video$', 'heading'),
  text('P404', 'Section "Audio"', PAGE, '^Audio$', 'heading'),
  text('P407', 'The camera alert', DENIED, '^Camera permission is required for Videorc\\.$'),
  text(
    'P407',
    'The microphone alert',
    DENIED,
    '^Microphone permission is required for Videorc\\.$'
  ),
  text('P407', 'Its Windows fix path', DENIED, '^In Windows Settings'),
  control('P408', "The camera's Fix button", DENIED, '^Open Camera settings$', 'button'),
  control('P408', "The microphone's Fix button", DENIED, '^Open Microphone settings$', 'button'),
  text(
    'P410',
    '"Videorc couldn\'t check every device."',
    ['sp-device-problem'],
    "^Videorc couldn't check every device\\.$"
  ),
  control('P410', '"Open Health"', ['sp-device-problem'], '^Open Health$', 'button')
]
