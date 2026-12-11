// Parity proof scenarios and rows for first run (P1454-P1488, the lines not proved yet on Windows): the setup window's
// frame (step counter, Skip setup, Back, the primary button), Permissions, the goal, the look, the sound check and
// Where you stream.
//
//   pnpm proof:parity --build <dir> --area first-run \
//     --scenarios scripts/lib/parity-proof-first-run.mjs \
//     --rows scripts/lib/parity-proof-first-run.mjs --out <records dir>
//
// Each step opens through the debug `open-tab {dialog: 'first-run', step, goal}`; the proof's own seed marks setup done,
// so nothing opens it by itself. Missing grants are the debug permissions override (`os-integration-2-parity-seed`),
// so no Windows prompt is asked and no "Allow…" is pressed. The camera and microphone are the debug fixture devices
// (no real device opens), no provider page opens (`os-integration-parity-seed` captures every page), and setup is left
// with "Skip setup". No sound plays.

const STUDIO = { tab: 'studio' }
const step = (id, goal = 'stream') => ({
  cmd: ['open-tab', { ...STUDIO, dialog: 'first-run', step: id, goal }],
  wait: 1500
})
const CAPTURE_URLS = { cmd: ['os-integration-parity-seed', { interceptUrls: true }], wait: 200 }
const LEAVE = [
  { click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 400 },
  { cmd: ['open-tab', STUDIO], optional: true, wait: 300 }
]
const CLEAR = [
  { cmd: ['os-integration-parity-seed', { clear: true }], optional: true },
  { cmd: ['os-integration-2-parity-seed', { clear: true }], optional: true },
  { cmd: ['studio-destinations-parity-seed', { clear: true }], optional: true }
]
const scenario = (id, steps, extra = {}) => ({
  id,
  open: STUDIO,
  steps: [CAPTURE_URLS, ...steps],
  close: LEAVE,
  finally: [...LEAVE, ...CLEAR, ...(extra.finally ?? [])],
  ...(extra.menuWalk ? { menuWalk: extra.menuWalk } : {})
})
// A grant refused and one never asked: the rows offer their actions and the steps that need them say so.
const GRANTS_MISSING = {
  cmd: [
    'os-integration-2-parity-seed',
    { permissionsOverride: { microphone: 'denied', camera: 'not-determined' } }
  ],
  wait: 1200
}
const FIXTURE_CAMERA = [
  { cmd: ['studio-room-fixture-devices', { nativeMicrophone: false }], wait: 300 },
  {
    cmd: [
      'studio-capture-configure',
      {
        config: {
          sources: {
            cameraId: 'parity-camera',
            cameraName: 'Parity camera',
            cameraOff: false,
            wantedCameraId: null,
            wantedCameraName: null
          }
        }
      }
    ],
    wait: 500
  }
]
// The camera is chosen, so the Look step offers Screen + camera; its card picks it and Camera shape shows.
const PICK_SCREEN_CAMERA = { click: { name: 'Screen + camera', role: 'button' }, wait: 800 }
const UNDO_CAMERA = [
  { cmd: ['select-layout-preset', { preset: 'screen-only', settleMs: 200 }], optional: true },
  {
    cmd: [
      'studio-capture-configure',
      {
        config: {
          sources: {
            cameraId: null,
            cameraName: null,
            cameraOff: true,
            wantedCameraId: null,
            wantedCameraName: null
          }
        }
      }
    ],
    optional: true
  }
]
const READY = ['youtube', 'twitch', 'kick', 'x'].map((platform) => ({
  platform,
  ready: true,
  clientIdSource: 'smoke'
}))
const TWITCH_CONNECTED = {
  cmd: [
    'studio-destinations-parity-seed',
    {
      credentials: READY,
      accounts: [
        {
          id: 'twitch-1',
          platform: 'twitch',
          accountId: 'twitch-1',
          accountLabel: 'proof_grum',
          status: 'connected'
        }
      ],
      oauthStartUrl: 'https://example.invalid/oauth/sign-in'
    }
  ],
  wait: 900
}

export const SCENARIOS = [
  scenario('fr-permissions', [step('permissions')]),
  scenario('fr-permissions-missing', [GRANTS_MISSING, step('permissions')]),
  scenario('fr-goal', [step('goal')]),
  scenario('fr-look', [step('look')]),
  scenario('fr-look-camera', [...FIXTURE_CAMERA, step('look'), PICK_SCREEN_CAMERA], {
    finally: UNDO_CAMERA
  }),
  // The camera never asked: the camera layouts say "Allow the camera first." beside Back to permissions.
  scenario('fr-look-missing', [GRANTS_MISSING, step('look')]),
  scenario('fr-look-record', [step('look', 'record')]),
  scenario('fr-sound', [step('sound')]),
  scenario('fr-sound-blocked', [GRANTS_MISSING, step('sound')]),
  scenario('fr-destinations', [TWITCH_CONNECTED, step('destinations')]),
  {
    // P1488: Settings → General.
    id: 'fr-settings-general',
    open: { tab: 'settings', subTab: 'general' },
    steps: [],
    close: [],
    finally: [{ cmd: ['open-tab', STUDIO], optional: true }]
  },
  {
    // P1488: the command palette.
    id: 'fr-palette',
    open: STUDIO,
    steps: [{ cmd: ['open-tab', { ...STUDIO, dialog: 'palette' }], wait: 500 }],
    close: [{ key: 'Escape', wait: 300 }],
    finally: [{ key: 'Escape', wait: 300 }]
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
const PERMS = ['fr-permissions']

export const ROWS = [
  text('P1455', 'Five steps when streaming', PERMS, '^Step 1 of 5$'),
  text('P1455', '"Recordings" skips Destinations', ['fr-look-record'], '^Step 3 of 4$'),
  text('P1456', 'Welcome backdrop (shots)', PERMS, '^Step 1 of 5, Welcome to Videorc$', 'group'),
  text('P1458', 'Step counter', ['fr-goal'], '^Step 2 of 5$'),
  text(
    'P1458',
    'Step said with its title',
    ['fr-goal'],
    '^Step 2 of 5, What are you making\\?$',
    'group'
  ),
  control('P1459', '"Skip setup"', ['fr-goal'], '^Skip setup$', 'button'),
  control('P1460', '"Back"', ['fr-goal'], '^Back$', 'button'),
  control('P1461', 'Primary "Continue"', ['fr-look'], '^Continue$', 'button'),
  control('P1461', 'Primary "Open Studio"', ['fr-destinations'], '^Open Studio$', 'button'),
  text('P1463', '"Welcome to Videorc"', PERMS, '^Welcome to Videorc$'),
  text('P1463', 'OS description', PERMS, '^First, check that Windows lets Videorc use'),
  text(
    'P1463',
    'Privacy line',
    PERMS,
    '^Recordings stay on this PC\\. Cloud AI only runs after you opt in\\.$'
  ),
  text('P1464', 'Row "Screen Recording"', PERMS, '^Screen Recording$'),
  text('P1464', 'Row "System audio"', PERMS, '^System audio$'),
  text('P1464', 'Row "Microphone"', PERMS, '^Microphone$'),
  text('P1464', 'Row "Camera"', PERMS, '^Camera$'),
  text('P1464', 'Status "Granted"', PERMS, '^Granted$'),
  text('P1464', 'Tag "Needed to record"', PERMS, '^Needed to record$'),
  text('P1464', 'Tag "Optional"', PERMS, '^Optional$'),
  control('P1465', 'Microphone row action', ['fr-permissions-missing'], '^Microphone: ', 'button'),
  control('P1465', 'Camera row action', ['fr-permissions-missing'], '^Camera: ', 'button'),
  text('P1466', 'Microphone level', PERMS, '^Microphone level$', 'meter'),
  text(
    'P1466',
    'Level proof words',
    PERMS,
    '^Say something\\. The bar moves when Videorc hears you\\.$'
  ),
  control('P1467', '"Continue"', PERMS, '^Continue$', 'button'),
  control('P1467', '"Skip for now"', ['fr-permissions-missing'], '^Skip for now$', 'button'),
  text('P1469', '"What are you making?"', ['fr-goal'], '^What are you making\\?$'),
  control('P1469', 'Row "Recordings"', ['fr-goal'], '^Recordings$', 'button'),
  control('P1469', 'Row "Livestreams"', ['fr-goal'], '^Livestreams$', 'button'),
  control('P1469', 'Row "Both"', ['fr-goal'], '^Both$', 'button'),
  text('P1470', '"Your look"', ['fr-look'], '^Your look$'),
  text(
    'P1470',
    'Scene picture, nothing yet',
    ['fr-look'],
    '^Your camera and screen show here once Videorc can use them\\.$'
  ),
  text('P1471', '"Orientation"', ['fr-look'], '^Orientation$', 'radio-group'),
  control('P1471', '"Horizontal 16:9"', ['fr-look'], '^Horizontal 16:9$', 'radio-button'),
  control('P1471', '"Vertical 9:16"', ['fr-look'], '^Vertical 9:16$', 'radio-button'),
  text('P1472', '"Camera shape"', ['fr-look-camera'], '^Camera shape$'),
  control('P1472', '"Circle"', ['fr-look-camera'], '^Circle$', 'radio-button'),
  text('P1473', '"Background"', ['fr-look'], '^Background$'),
  control('P1473', 'Tile "None"', ['fr-look'], '^None$', 'button'),
  control('P1473', 'Tile "Liquid Chrome"', ['fr-look'], '^Liquid Chrome$', 'button'),
  text('P1474', '"Layout"', ['fr-look'], '^Layout$'),
  control('P1474', 'Card "Screen only"', ['fr-look'], '^Screen only$', 'button'),
  text('P1474', 'Unavailable reason', ['fr-look'], '^Camera is off\\.$'),
  control('P1475', '"Back to permissions"', ['fr-look-missing'], '^Back to permissions$', 'button'),
  text('P1476', '"Sound check"', ['fr-sound'], '^Sound check$'),
  control('P1476', 'Microphone picker', ['fr-sound'], '^Microphone$', 'combo-box'),
  text(
    'P1477',
    'Blocked-mic alert',
    ['fr-sound-blocked'],
    "^Videorc can't hear your microphone yet\\.$"
  ),
  control(
    'P1477',
    '"Back to permissions"',
    ['fr-sound-blocked'],
    '^Back to permissions$',
    'button'
  ),
  text('P1478', 'Level meter', ['fr-sound'], '^Microphone level$', 'meter'),
  control('P1478', '"Microphone gain" fader', ['fr-sound'], '^Microphone gain$', 'slider'),
  text(
    'P1478',
    'Verdict',
    ['fr-sound'],
    '^Say something\\. The bar moves when Videorc hears you\\.$'
  ),
  control('P1480', '"System audio" switch', ['fr-sound'], '^System audio$', 'switch'),
  text('P1481', '"Where you stream"', ['fr-destinations'], '^Where you stream$'),
  text('P1481', 'Row "YouTube"', ['fr-destinations'], '^YouTube$'),
  text('P1481', 'Row "Kick"', ['fr-destinations'], '^Kick$'),
  text('P1481', '"Connected" badge', ['fr-destinations'], '^Connected$'),
  text('P1481', '"Not connected" badge', ['fr-destinations'], '^Not connected$'),
  control('P1487', '"Open Destinations"', ['fr-destinations'], '^Open Destinations$', 'button'),
  control(
    'P1488',
    '"Run setup again…" in Settings',
    ['fr-settings-general'],
    '^Run setup again…$',
    'button'
  ),
  text(
    'P1488',
    '"Run setup again…" in the palette',
    ['fr-palette'],
    '^Run setup again…$',
    'list-box-option'
  )
]
