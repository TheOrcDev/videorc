// Windows parity proof of the Studio's Scenes section and scene cards (P274-P285, P289-P301, #2786): the Studio page
// rows (`scene-presets.tsx`, `scene-card.tsx`) for the same GPUI cards `parity-proof-scenes-list.mjs` proves against
// the Scene page's list.
//
// The proof profile's own scenes (Talking head, Demo, Side by side, Camera only). Every press is checked by what it
// did, then put back: a card click puts its scene on the debug app's own preview (nothing records or goes live), a
// held switch shows its status line and runs out, the orientation goes back to 16:9, a duplicate is deleted again.
// The recording that locks the orientation is a `recording.status` event (no session runs). Ctrl+Alt+Shift+4 (Camera
// only's place key) is held by a helper process for the whole run (`LAUNCH.before`), so the app's own registration is
// refused as another app's key would refuse it (P291); the helper lets go when the run ends. Nothing types a digit on
// the Studio page (a digit presses a soundboard pad), the Set key recorder is closed without a key, and nothing plays
// a sound.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area scene-cards \
//     --scenarios scripts/lib/parity-proof-scene-cards.mjs --rows scripts/lib/parity-proof-scene-cards.mjs

import { spawn } from 'node:child_process'

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 300 }
const CLOSE_DIALOG = [{ click: { name: 'Close', role: 'button' }, opt: true }, ESC]
const CANCEL = [{ click: { name: 'Cancel', role: 'button' }, opt: true }, ESC]
const CARD = (index) => ({ id: `NamedInteger("scene-card", ${index})` })
const FIND = (selector, element) => ({ check: { cmd: ['ui-find', selector], fields: { element } } })
const PRESSED = (label, checked) => FIND({ label, role: 'button' }, { checked })
const AT = (index, label) => FIND(CARD(index), { label })
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })
const LACKS = (...lacks) => ({ check: { lacks, timeoutMs: 6000 } })
const PAGE = (page) => ({ check: { cmd: ['main-window-state'], fields: { page } } })
const MENU = (scene, item) => [
  { click: { name: `Actions for ${scene}` }, wait: 600 },
  { click: { name: item, role: 'menu-item' }, wait: 900 }
]
const CAMERA_ON = { cmd: ['select-camera-device', { settleMs: 250 }], wait: 600 }
const CAMERA_OFF = { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true }
// A recording, as the backend's status event says it (no session runs; nothing is recorded).
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-scene-cards',
    startedAt: '2026-12-10T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
// A slow switch: the compositor's answer and the scene's apply come 10 s late, so the switch sits in its status line.
const HOLD_SWITCH = {
  mitm: {
    'compositor.status': { delayMs: 10000 },
    'scene.layout.apply_preview': { delayMs: 10000 },
    'scene.layout.apply_live': { delayMs: 10000 }
  }
}
const LONG_NAME = 'Quarterly planning walkthrough with the whole team and every slide'
// Delete a scene the state made, through its own menu and confirmation, and check it is gone.
const DELETE = (name) => [
  ...MENU(name, 'Delete'),
  { click: { name: 'Delete scene', role: 'button' }, wait: 1200 },
  LACKS({ role: 'button', label: name })
]

// Ctrl+Alt+Shift+4 held by another process, as another app holding the key would. RegisterHotKey on the helper's own
// thread (no window); it lets go when its stdin closes.
const HOLD_KEY_SCRIPT = [
  'Add-Type -Namespace ProofKeys -Name Hold -MemberDefinition \'[DllImport("user32.dll")] public static extern bool RegisterHotKey(System.IntPtr hWnd, int id, uint mods, uint vk);\'',
  // MOD_ALT | MOD_CONTROL | MOD_SHIFT, VK '4'.
  "if ([ProofKeys.Hold]::RegisterHotKey([IntPtr]::Zero, 0x4A10, 0x7, 0x34)) { 'held' } else { 'refused' }",
  '[Console]::In.ReadLine() | Out-Null'
].join('; ')

async function holdPlaceKeyFour() {
  const child = spawn(
    'powershell.exe',
    ['-NoProfile', '-NonInteractive', '-Command', HOLD_KEY_SCRIPT],
    {
      stdio: ['pipe', 'pipe', 'inherit'],
      windowsHide: true
    }
  )
  const exited = new Promise((resolve) => child.once('exit', resolve))
  const answer = await new Promise((resolve, reject) => {
    let out = ''
    const timer = setTimeout(
      () => reject(new Error('the key holder did not answer in 20 s')),
      20_000
    )
    child.stdout.on('data', (chunk) => {
      out += chunk
      if (/held|refused/.test(out)) {
        clearTimeout(timer)
        resolve(out.trim())
      }
    })
    exited.then((code) => {
      clearTimeout(timer)
      reject(new Error(`the key holder exited (${code}) before it answered`))
    })
  })
  const letGo = async () => {
    child.stdin.end()
    const gone = await Promise.race([
      exited.then(() => true),
      new Promise((r) => setTimeout(() => r(false), 5000))
    ])
    if (!gone) child.kill()
  }
  if (answer !== 'held') {
    await letGo()
    throw new Error(
      `Ctrl+Alt+Shift+4 is already taken on this machine (${answer}); P291 needs it free`
    )
  }
  return letGo
}

export const LAUNCH = process.platform === 'win32' ? { before: holdPlaceKeyFour } : {}

export const SCENARIOS = [
  // P274, P276-P277, P280, P285, P289-P291: the section as it opens (Demo on stream).
  {
    id: 'cards-open',
    open: STUDIO,
    steps: [PRESSED('Demo', true), PRESSED('Talking head', false)]
  },
  // P275: Edit scene opens the Scene page.
  {
    id: 'cards-edit',
    open: STUDIO,
    steps: [{ click: { name: 'Edit scene' }, wait: 1200 }, PAGE(/Layouts/)]
  },
  // P276: Add scene… opens the picker.
  {
    id: 'cards-add',
    open: STUDIO,
    steps: [
      { click: { name: 'Add scene…' }, wait: 900 },
      HAS({ role: 'dialog', label: 'Add scene' })
    ],
    close: CLOSE_DIALOG
  },
  // P277: 9:16 and back.
  {
    id: 'cards-vertical',
    open: STUDIO,
    steps: [
      { click: { name: 'Vertical studio (9:16)', role: 'radio-button' }, wait: 2000 },
      FIND({ label: 'Vertical studio (9:16)', role: 'radio-button' }, { checked: true })
    ],
    close: [
      { click: { name: 'Horizontal studio (16:9)', role: 'radio-button' }, wait: 2000 },
      FIND({ label: 'Horizontal studio (16:9)', role: 'radio-button' }, { checked: true })
    ],
    finally: [{ click: { name: 'Horizontal studio (16:9)', role: 'radio-button' }, opt: true }]
  },
  // P277: locked while recording, with its reason on hover.
  {
    id: 'cards-orientation-locked',
    open: STUDIO,
    steps: [
      RECORDING,
      FIND({ label: 'Vertical studio (9:16)', role: 'radio-button' }, { enabled: false }),
      { hover: { name: 'Vertical studio (9:16)', role: 'radio-button' }, wait: 1500 }
    ],
    close: [IDLE],
    finally: [IDLE]
  },
  // P280: a click puts Talking head on stream (with the fixture camera).
  {
    id: 'cards-pick',
    open: STUDIO,
    steps: [
      CAMERA_ON,
      { click: { name: 'Talking head', role: 'button' }, wait: 1500 },
      PRESSED('Talking head', true),
      HAS('On stream: Talking head')
    ],
    close: [
      { click: { name: 'Demo', role: 'button' }, wait: 1500 },
      PRESSED('Demo', true),
      CAMERA_OFF
    ],
    finally: [CAMERA_OFF]
  },
  // P281: Demo dragged onto Talking head's place.
  {
    id: 'cards-drag',
    open: STUDIO,
    steps: [
      AT(0, 'Talking head'),
      { drag: { from: CARD(1), to: CARD(0) }, wait: 900 },
      AT(0, 'Demo'),
      AT(1, 'Talking head')
    ],
    close: [{ drag: { from: CARD(1), to: CARD(0) }, wait: 900 }, AT(0, 'Talking head')]
  },
  // P282: Alt+Left and Alt+Right move the focused card.
  {
    id: 'cards-alt-move',
    open: STUDIO,
    steps: [
      AT(0, 'Talking head'),
      { cmd: ['ui-focus', { label: 'Demo', role: 'button' }], wait: 400 },
      { key: 'ArrowLeft', mods: ['Alt'], wait: 900 },
      AT(0, 'Demo'),
      { key: 'ArrowRight', mods: ['Alt'], wait: 900 },
      AT(0, 'Talking head'),
      AT(1, 'Demo')
    ]
  },
  // P283: the palette's "Add scene…" opens the picker.
  {
    id: 'cards-palette-add',
    open: STUDIO,
    steps: [
      // Retried (Escape between) when the palette didn't take the keys.
      {
        group: [
          // The sidebar's Search opens the palette Ctrl+K opens (a fresh run's Ctrl+K can land on nothing focused).
          { click: { name: 'Search', role: 'button' }, wait: 1200 },
          // The row is below the list's fold: a search brings it up (letters only, no Space: Space on the Studio
          // page starts Record).
          ...['a', 'd', 'd'].map((key) => ({ key, wait: 80 })),
          { click: { id: 'add-scene' }, wait: 1200 },
          HAS({ role: 'dialog', label: 'Add scene' })
        ]
      }
    ],
    close: CLOSE_DIALOG
  },
  // P283: Sources' "Open Scenes" goes to the Studio's Scenes.
  {
    id: 'cards-open-scenes',
    open: { tab: 'sources' },
    steps: [
      { click: { name: 'Open Scenes', role: 'button' }, wait: 1500 },
      PAGE(/Studio/),
      HAS({ role: 'button', label: 'Edit scene' })
    ]
  },
  // P284, P290: a held switch to Camera only shows its status line, and the card says it is applying.
  {
    id: 'cards-switch-status',
    open: STUDIO,
    steps: [
      CAMERA_ON,
      HOLD_SWITCH,
      { cmd: ['ui-click', { label: 'Camera only', role: 'button' }], detach: true, wait: 1500 },
      FIND({ id: 'scene-switch-status' }, { role: 'status', label: /^Camera only · / })
    ],
    close: [
      { mitmClear: true, wait: 11000 },
      { click: { name: 'Demo', role: 'button' }, wait: 1500 },
      CAMERA_OFF
    ],
    finally: [{ mitmClear: true }, CAMERA_OFF]
  },
  // P293: a card that can't go on says why on hover.
  {
    id: 'cards-hover-reason',
    open: STUDIO,
    steps: [{ hover: { name: 'Talking head', role: 'button' }, wait: 1500 }]
  },
  // P294-P301: the card's ⋯ menu.
  {
    id: 'cards-menu',
    open: STUDIO,
    steps: [{ click: { name: 'Actions for Demo' }, wait: 700 }],
    close: [ESC]
  },
  // P294: Rename… opens its dialog.
  { id: 'cards-rename', open: STUDIO, steps: MENU('Demo', 'Rename…'), close: CANCEL },
  // P295: Change screen… opens the picker.
  {
    id: 'cards-change-screen',
    open: STUDIO,
    steps: MENU('Demo', 'Change screen…'),
    close: CLOSE_DIALOG
  },
  // P296: Set key… opens its dialog (closed with its close button, no key pressed into the recorder).
  { id: 'cards-set-key', open: STUDIO, steps: MENU('Demo', 'Set key…'), close: CLOSE_DIALOG },
  // P299: Guests in the room… opens its dialog.
  {
    id: 'cards-guests',
    open: STUDIO,
    steps: MENU('Demo', 'Guests in the room…'),
    close: CLOSE_DIALOG
  },
  // P301: Delete opens its confirmation (cancelled).
  { id: 'cards-delete', open: STUDIO, steps: MENU('Demo', 'Delete'), close: CANCEL },
  // P300: Duplicate copies Demo to the end as "Demo 2"; deleted again.
  {
    id: 'cards-duplicate',
    open: STUDIO,
    steps: [...MENU('Demo', 'Duplicate'), HAS({ role: 'button', label: 'Demo 2' })],
    close: DELETE('Demo 2')
  },
  // P289, P292, P294, P300: a duplicate renamed to a long name; its cut name shows in full on hover.
  {
    id: 'cards-long-name',
    open: STUDIO,
    steps: [
      ...MENU('Demo', 'Duplicate'),
      HAS({ role: 'button', label: 'Demo 2' }),
      ...MENU('Demo 2', 'Rename…'),
      { cmd: ['ui-set-value', { label: 'Name', value: LONG_NAME }], wait: 400 },
      { click: { name: 'Rename', role: 'button' }, wait: 1200 },
      HAS({ role: 'button', label: LONG_NAME }),
      { hover: { name: LONG_NAME, role: 'button' }, wait: 1500 }
    ],
    close: DELETE(LONG_NAME)
  },
  // P298: Save audio to scene keeps the working audio in Demo; the item is then off with its reason.
  {
    id: 'cards-save-audio',
    open: STUDIO,
    steps: [
      { click: { name: 'Actions for Demo' }, wait: 600 },
      // Pressed while Demo's audio differs from the working audio; once Demo keeps it (the profile's own, or a
      // look before) the item is off and there is nothing to press.
      { click: { name: 'Save audio to scene', role: 'menu-item' }, wait: 900, opt: true },
      // An open menu keeps the items it opened with: reopen it once the save has landed.
      ESC,
      { cmd: ['studio-scenes-state'], wait: 2500 },
      { click: { name: 'Actions for Demo' }, wait: 700 },
      FIND({ label: 'Save audio to scene', role: 'menu-item' }, { enabled: false })
    ],
    close: [ESC]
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
const item = (row, title, states, label) => ({
  ...control(row, title, states, label, 'menu-item'),
  kind: 'menu-item'
})
const OPEN = ['cards-open']
const CAMERA_REASON =
  '^Camera is off\\. Choose one in Sources to use Talking head, Side by side, and Camera only\\.$'
const esc = (words) => words.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

export const ROWS = [
  text(
    'P274',
    'Scenes line with the scene keys',
    OPEN,
    '^Each scene shows its own screen\\. Ctrl\\+Alt\\+Shift\\+1 to Ctrl\\+Alt\\+Shift\\+9 switch them from any app\\.$',
    'label'
  ),
  control(
    'P275',
    '"Edit scene" (opens the Scene page; checked by the state)',
    ['cards-edit'],
    '^Edit scene$',
    'button'
  ),
  control('P276', '"Add scene…"', OPEN, '^Add scene…$', 'button'),
  text('P276', 'The Add scene picker it opens', ['cards-add'], '^Add scene$', 'dialog'),
  control(
    'P277',
    'Orientation "Horizontal studio (16:9)"',
    OPEN,
    '^Horizontal studio \\(16:9\\)$',
    'radio-button'
  ),
  control(
    'P277',
    'Orientation "Vertical studio (9:16)" (switched and back; checked by the state)',
    ['cards-vertical'],
    '^Vertical studio \\(9:16\\)$',
    'radio-button'
  ),
  text(
    'P277',
    'Orientation locked while recording',
    ['cards-orientation-locked'],
    '^Vertical studio \\(9:16\\)$',
    'radio-button',
    {
      disabled: true
    }
  ),
  text(
    'P277',
    'Its reason on hover',
    ['cards-orientation-locked'],
    `^${esc('Locked while you’re recording or live. Stop to switch orientation.')}$`,
    'tooltip'
  ),
  control('P280', 'Card "Demo" (the scene on stream)', OPEN, '^Demo$', 'button'),
  control(
    'P280',
    'Card "Talking head" goes on stream (checked by the state)',
    ['cards-pick'],
    '^Talking head$',
    'button'
  ),
  control(
    'P281',
    "Drag: Demo onto Talking head's place (order checked by the state)",
    ['cards-drag'],
    '^Demo$',
    'button'
  ),
  control(
    'P282',
    'Alt+Left / Alt+Right on the focused card (order checked by the state)',
    ['cards-alt-move'],
    '^Demo$',
    'button'
  ),
  text(
    'P283',
    'Ctrl+K "Add scene…" opens the picker',
    ['cards-palette-add'],
    '^Add scene$',
    'dialog'
  ),
  control(
    'P283',
    'Sources "Open Scenes" (lands on the Studio; checked by the state)',
    ['cards-open-scenes'],
    '^Edit scene$',
    'button'
  ),
  text(
    'P284',
    'Switch status line while a switch is held',
    ['cards-switch-status'],
    '^Camera only · ',
    'status'
  ),
  text('P285', 'Gallery reason (camera off)', OPEN, CAMERA_REASON, 'label'),
  control('P285', '"Open Sources"', OPEN, '^Open Sources$', 'button'),
  text(
    'P289',
    'Name row: a long name, cut on the card',
    ['cards-long-name'],
    `^${esc(LONG_NAME)}$`,
    'button'
  ),
  text('P290', 'Meta line "Test pattern"', OPEN, '^Test pattern$', 'label'),
  text('P290', 'Meta line "No screen" (Camera only)', OPEN, '^No screen$', 'label'),
  text(
    'P290',
    'Meta line "Applying…" while a switch is held',
    ['cards-switch-status'],
    '^Applying…$',
    'label'
  ),
  ...[1, 2, 3].map((slot) =>
    text(
      'P290',
      `Key chip "Ctrl+Alt+Shift+${slot}"`,
      OPEN,
      `^Ctrl\\+Alt\\+Shift\\+${slot}$`,
      'label'
    )
  ),
  text(
    'P291',
    "Key conflict: Camera only's key held by another app",
    OPEN,
    '^Another app uses Ctrl\\+Alt\\+Shift\\+4$',
    'label'
  ),
  text(
    'P292',
    'Cut name in full on hover (with its cut meta line)',
    ['cards-long-name'],
    `^${esc(LONG_NAME)}(\\nTest pattern)?$`,
    'tooltip'
  ),
  text(
    'P293',
    "A card that can't go on: its reason on hover",
    ['cards-hover-reason'],
    CAMERA_REASON,
    'tooltip'
  ),
  control('P294', 'Kebab "Actions for Demo"', OPEN, '^Actions for Demo$', 'button'),
  item('P294', 'Menu "Rename…"', ['cards-menu'], '^Rename…$'),
  text('P294', 'The Rename scene dialog', ['cards-rename'], '^Rename scene$', 'dialog'),
  item('P295', 'Menu "Change screen…"', ['cards-menu'], '^Change screen…$'),
  text('P295', 'The Change screen picker', ['cards-change-screen'], '^Change screen$', 'dialog'),
  item('P296', 'Menu "Set key…"', ['cards-menu'], '^Set key…$'),
  text('P296', 'The Set key dialog', ['cards-set-key'], '^Set key$', 'dialog'),
  item('P298', 'Menu "Save audio to scene"', ['cards-menu'], '^Save audio to scene$'),
  text(
    'P298',
    'Kept: the item off, its reason its description (checked by the state)',
    ['cards-save-audio'],
    '^Save audio to scene$',
    'menu-item',
    {
      disabled: true,
      description: `^${esc('The scene already keeps this microphone and System audio.')}$`
    }
  ),
  item('P299', 'Menu "Guests in the room…"', ['cards-menu'], '^Guests in the room…$'),
  text('P299', 'The Guests in the room dialog', ['cards-guests'], '^Guests in the room$', 'dialog'),
  item('P300', 'Menu "Duplicate"', ['cards-menu'], '^Duplicate$'),
  control(
    'P300',
    'The copy "Demo 2" at the end (deleted again)',
    ['cards-duplicate'],
    '^Demo 2$',
    'button'
  ),
  item('P301', 'Menu "Delete"', ['cards-menu'], '^Delete$'),
  text('P301', 'The Delete scene? confirmation', ['cards-delete'], '^Delete scene\\?$', 'dialog')
]
