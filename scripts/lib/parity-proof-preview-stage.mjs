// Parity proof scenarios and rows for the Studio's Preview stage (P124-P147, the lines not proved yet on Windows):
// the closed card and its two homes, the Preview shortcut, the docked row (Pop out, Close), the floating card (Show
// here, Bring to front, Close Preview, Keep on top of other apps) and the Show stage's card while the room is open.
//
//   pnpm proof:parity --mitm --build <dir> --area preview-stage \
//     --scenarios scripts/lib/parity-proof-preview-stage.mjs \
//     --rows scripts/lib/parity-proof-preview-stage.mjs --out <records dir>
//
// The Preview is the proof profile's own: closed (the proof launch keeps it closed). Each state shows it here, opens it
// with the Preview shortcut or in its own window, or opens a synthetic room (the debug `gallery-seed-show-stage`: no
// LiveKit, no network), and closes it again. Bring to front and Keep on top are never pressed: the floating window
// opens beside the main one and closes again.
//
// The states a working preview passes through too fast, or never reaches on a healthy PC (the startup card, the
// first-frame wait, a failed Preview, one waiting for a grant, no native surface) are held with the debug
// `preview-parity-seed`, which holds only what the stage reads; the element keeps running and the seed lets go before
// each close. The performance check's "Checking this computer" line is a pushed `performance.check.completed` that
// says a check runs (needs --mitm); a second one ends it.

const STUDIO = { tab: 'studio' }
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
// With nothing focused the shell's keys don't arrive (the window has no focused element to dispatch from): Tab first.
const KEY = [
  { key: 'Tab', wait: 400 },
  { key: 'p', mods: ['cmd'], wait: 2500 }
]
const click = (name, role = 'button', wait = 2500) => ({ click: { name, role }, wait })
const opt = (name, role = 'button', wait = 1500) => ({ click: { name, role }, opt: true, wait })
// Back to closed, from wherever the state left it.
const SHUT = [opt('Close Preview'), opt('Close'), SCROLL_TOP]
const seed = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 2000 })
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 800 }
const hold = (params) => ({ cmd: ['preview-parity-seed', params], wait: 1500 })
const LET_GO = { cmd: ['preview-parity-seed', {}], wait: 800 }
const HELD_SHUT = [LET_GO, ...SHUT]
const SHOW_HERE = click('Show here')
const OWN_WINDOW = click('Open in its own window', 'button', 3500)
const checkRuns = (running) => ({
  event: 'performance.check.completed',
  payload: { running, stale: false },
  wait: 1200
})
// P134: the docked slot is on screen and keeps the program canvas's aspect (the video is contain-fitted into it).
const SLOT_KEEPS_ASPECT = {
  run: async ({ command }) => {
    const state = await command('preview-window-state', {})
    const { slot, canvas } = state
    // A collapsed slot (or canvas) has no aspect: 0 / 0 is NaN, which no comparison below would catch.
    const sized = (box) => box?.width > 0 && box?.height > 0
    if (state.mode !== 'docked' || state.dockedShown !== true || !sized(slot) || !sized(canvas)) {
      throw new Error(
        `P134: no docked slot on screen (${JSON.stringify({ mode: state.mode, slot, canvas })})`
      )
    }
    const slotAspect = slot.width / slot.height
    const canvasAspect = canvas.width / canvas.height
    if (Math.abs(slotAspect - canvasAspect) / canvasAspect > 0.02) {
      throw new Error(
        `P134: the slot's aspect ${slotAspect.toFixed(3)} is not the canvas's ${canvasAspect.toFixed(3)}`
      )
    }
    console.log(
      `proof: P134 slot ${Math.round(slot.width)}x${Math.round(slot.height)} for a ${canvas.width}x${canvas.height} canvas`
    )
  }
}
// The scene's screen is one that isn't there: the startup card's Sources step is stuck at once and offers Open Sources.
const MISSING_SCREEN = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        sources: {
          screenId: 'screen:smoke-missing-display',
          screenName: 'Missing Monitor',
          testPattern: false
        }
      }
    }
  ],
  wait: 1500
}
const TEST_PATTERN = {
  cmd: [
    'studio-capture-configure',
    { config: { sources: { screenId: null, screenName: null, testPattern: true } } }
  ],
  optional: true,
  wait: 800
}
const STUCK_SHUT = [LET_GO, TEST_PATTERN, ...SHUT]
// P133: the camera grant is refused (the debug grant override; the Windows backend never lists a camera as needing a
// grant, and Windows' own switch for desktop apps isn't one an unpackaged app can read) and the Preview waits for it.
// Opened URLs are captured, so the fix button's settings page is recorded, never opened.
const CAMERA_REFUSED = {
  cmd: [
    'os-integration-2-parity-seed',
    { permissionsOverride: { camera: 'denied' }, interceptUrls: true }
  ],
  wait: 800
}
const GRANTS_BACK = { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 800 }
const REFUSED_SHUT = [LET_GO, GRANTS_BACK, ...SHUT]
const FIX_LABEL = process.platform === 'win32' ? 'Open Windows Settings…' : 'Open System Settings…'
const FIX_OPENED_CAMERA_PAGE = {
  run: async ({ command }) => {
    const { openedUrls = [] } = await command('os-integration-2-parity-seed', {})
    if (!openedUrls.some((url) => /privacy-webcam|Privacy_Camera/.test(url))) {
      throw new Error(`P133: the fix opened ${JSON.stringify(openedUrls)}, not the camera settings`)
    }
    console.log(`proof: P133 opened ${openedUrls.join(', ')}`)
  }
}
const state = (id, steps, close = SHUT, fin = SHUT) => ({
  id,
  open: STUDIO,
  steps: [SCROLL_TOP, ...steps],
  close,
  finally: fin
})
// P133's fix is a macOS and Windows button: Linux has no system access rows, so no fix to offer.
const GRANT_PLATFORMS = ['darwin', 'win32']

export const SCENARIOS = [
  // P124-P126: closed.
  state('ps-closed', [], [], []),
  // P134, P139, P140: Show here docks it.
  state('ps-docked', [click('Show here')]),
  // P127: the Preview shortcut opens the Preview where it was (docked), and closes it.
  state('ps-key-opens', KEY),
  state('ps-key-closes', [click('Show here'), ...KEY], [], SHUT),
  // P128-P132: Open in its own window, the floating card.
  state('ps-floating', [click('Open in its own window', 'button', 3500)]),
  // P147: the room is open; the Show stage replaces the Preview.
  state('ps-room', [seed('open')], [], [UNSEED]),
  // P134: the docked slot, at the canvas's aspect.
  state('ps-slot', [SHOW_HERE, SLOT_KEEPS_ASPECT]),
  // P135: docked, before the first frame: the startup card.
  state('ps-startup', [SHOW_HERE, hold({ phase: 'starting' })], HELD_SHUT, HELD_SHUT),
  // P135: a source that can't send a picture: the card says so and offers Open Sources, which opens Sources.
  state(
    'ps-startup-stuck',
    [SHOW_HERE, MISSING_SCREEN, hold({ phase: 'starting' })],
    STUCK_SHUT,
    STUCK_SHUT
  ),
  state(
    'ps-startup-open-sources',
    [
      SHOW_HERE,
      MISSING_SCREEN,
      hold({ phase: 'starting' }),
      {
        click: { name: 'Open Sources', role: 'button', id: 'preview-startup-open-sources' },
        wait: 1500
      },
      { check: { focused: 'heading Sources', timeoutMs: 4000 } }
    ],
    [{ cmd: ['open-tab', { tab: 'studio' }], wait: 1200 }, ...STUCK_SHUT],
    [{ cmd: ['open-tab', { tab: 'studio' }], wait: 1200 }, ...STUCK_SHUT]
  ),
  // P137: in its own window, before the first frame.
  state('ps-first-frame', [OWN_WINDOW, hold({ phase: 'starting' })], HELD_SHUT, HELD_SHUT),
  // P141: the supervisor's states. Opening (the open window's card while it heals), failed, and waiting for a grant.
  state('ps-opening', [OWN_WINDOW, hold({ phase: 'healing' })], HELD_SHUT, HELD_SHUT),
  state('ps-failed', [SHOW_HERE, hold({ phase: 'fallback' })], HELD_SHUT, HELD_SHUT),
  state(
    'ps-permission',
    [SHOW_HERE, hold({ phase: 'starting', permission: 'camera' })],
    HELD_SHUT,
    HELD_SHUT
  ),
  // P133: the fix for the refused camera, and what it opens.
  {
    ...state(
      'ps-permission-fix',
      [SHOW_HERE, CAMERA_REFUSED, hold({ phase: 'starting', permission: 'camera' })],
      REFUSED_SHUT,
      REFUSED_SHUT
    ),
    platforms: GRANT_PLATFORMS
  },
  {
    ...state(
      'ps-permission-fix-opens',
      [
        SHOW_HERE,
        CAMERA_REFUSED,
        hold({ phase: 'starting', permission: 'camera' }),
        { click: { name: FIX_LABEL, role: 'button' }, wait: 1200 },
        FIX_OPENED_CAMERA_PAGE
      ],
      REFUSED_SHUT,
      REFUSED_SHUT
    ),
    platforms: GRANT_PLATFORMS
  },
  // P145: closed, with no native surface: Open preview.
  state('ps-no-surface', [hold({ native: false })], [LET_GO], [LET_GO]),
  // P138: docked while the performance check runs.
  state(
    'ps-checking',
    [SHOW_HERE, checkRuns(true)],
    [checkRuns(false), ...SHUT],
    [checkRuns(false), ...SHUT]
  )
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
const CLOSED = ['ps-closed']
const DOCKED = ['ps-docked']
const FLOATING = ['ps-floating']

export const ROWS = [
  text('P124', '"Preview is closed"', CLOSED, '^Preview is closed$'),
  text('P124', 'Detail', CLOSED, '^Show it here or in its own window'),
  control('P125', '"Show here"', CLOSED, '^Show here', 'button'),
  control('P126', '"Open in its own window"', CLOSED, '^Open in its own window', 'button'),
  text('P127', 'Ctrl+P closes', ['ps-key-closes'], '^Preview is closed$'),
  control('P127', 'Ctrl+P opens again: "Pop out"', ['ps-key-opens'], '^Pop out$', 'button'),
  text(
    'P128',
    '"Preview is open in its own window"',
    FLOATING,
    '^Preview is open in its own window$'
  ),
  control('P129', '"Show here"', FLOATING, '^Show here$', 'button'),
  control('P130', '"Bring to front"', FLOATING, '^Bring to front$', 'button'),
  control('P131', '"Close Preview"', FLOATING, '^Close Preview$', 'button'),
  control('P132', '"Keep on top of other apps"', FLOATING, '^Keep on top of other apps$', 'switch'),
  control('P139', '"Pop out"', DOCKED, '^Pop out$', 'button'),
  // P134's own line: the state fails (and with it this line) when the slot is off screen, collapsed or not at the
  // canvas's aspect.
  control('P134', 'The docked slot keeps the canvas aspect', ['ps-slot'], '^Pop out$', 'button'),
  control('P140', '"Close Preview"', DOCKED, '^Close Preview$', 'button'),
  text(
    'P147',
    '"The Show stage replaces the Preview…"',
    ['ps-room'],
    '^The Show stage replaces the Preview while the room is open\\.$'
  ),
  control('P147', '"Close the room"', ['ps-room'], '^Close the room$', 'button'),
  text('P135', '"Starting the preview"', ['ps-startup'], '^Starting the preview$'),
  text('P135', "The startup card's line", ['ps-startup'], '.+', null, {
    id: 'preview-startup-detail'
  }),
  control('P135', '"Open Sources"', ['ps-startup-stuck'], '^Open Sources$', 'button', {
    id: 'preview-startup-open-sources'
  }),
  text('P135', 'Open Sources opens Sources', ['ps-startup-open-sources'], '^Sources$', 'heading'),
  text('P135', '"Step n of 3"', ['ps-startup'], '^$', 'status', {
    description: '^Step [1-3] of 3$'
  }),
  text(
    'P137',
    '"Preview is open in its own window"',
    ['ps-first-frame'],
    '^Preview is open in its own window$'
  ),
  text(
    'P137',
    '"Waiting for the first frame…"',
    ['ps-first-frame'],
    '^Waiting for the first frame…$'
  ),
  text('P141', '"Opening preview…"', ['ps-opening'], '^Opening preview…$'),
  text('P141', '"Preview failed"', ['ps-failed'], '^Preview failed$'),
  text('P141', '"The preview couldn’t start."', ['ps-failed'], '^The preview couldn’t start\\.$'),
  text('P141', '"Preview needs permission"', ['ps-permission'], '^Preview needs permission$'),
  text(
    'P141',
    'What it waits for',
    ['ps-permission'],
    '^Camera permission is required for camera sources\\.$'
  ),
  control(
    'P133',
    '"Open Windows Settings…" (camera refused)',
    ['ps-permission-fix'],
    '^Open (Windows|System) Settings…$',
    'button',
    { platforms: GRANT_PLATFORMS }
  ),
  // Its own line, not a second state of the one above (a line takes the first state that passes): the state fails
  // when the button opens anything but the camera's settings page.
  control(
    'P133',
    'It opens the camera settings page',
    ['ps-permission-fix-opens'],
    '^Open (Windows|System) Settings…$',
    'button',
    { platforms: GRANT_PLATFORMS }
  ),
  control('P146', '"Retry preview"', ['ps-failed'], '^Retry preview$', 'button'),
  control('P145', '"Open preview"', ['ps-no-surface'], '^Open preview', 'button'),
  text('P138', '"Checking this computer"', ['ps-checking'], '^Checking this computer')
]
