// Windows parity proof of the Studio's Scenes list (P452-P459, P461-P467, #2786).
//
// The proof profile's own scenes (Talking head, Demo, Side by side, Camera only). A click on a card puts its scene on
// the stream of the debug app's own preview (nothing records or goes live); the reorder states (a drag, Alt+Left) put
// the order back in `close`. Every key a state presses is checked by what it did (`check` steps). Nothing plays a
// sound.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area scenes-list \
//     --scenarios scripts/lib/parity-proof-scenes-list.mjs --rows scripts/lib/parity-proof-scenes-list.mjs

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 300 }
const TREE = (wants) => ({ check: wants })
const CARD = (index) => ({ id: `NamedInteger("scene-card", ${index})` })
// The card at `index` is `label` (and, with `pressed`, whether it is the scene on stream).
const AT = (index, label, extra = {}) => ({
  check: { cmd: ['ui-find', { ...toFind(CARD(index)) }], fields: { element: { label, ...extra } } }
})
const toFind = ({ id }) => ({ id })
const PRESSED = (label, checked) => ({
  check: { cmd: ['ui-find', { label, role: 'button' }], fields: { element: { checked } } }
})

export const SCENARIOS = [
  // P452-P453, P455, P457-P459, P461-P462, P466-P467: the list as it opens (Demo on stream).
  {
    id: 'scenes-open',
    open: STUDIO,
    steps: [PRESSED('Demo', true), PRESSED('Talking head', false)]
  },
  // P452: Edit scene opens the Scene page with its editor.
  {
    id: 'scenes-edit',
    open: STUDIO,
    steps: [
      { click: { name: 'Edit scene' }, wait: 1200 },
      { check: { cmd: ['main-window-state'], fields: { page: /Layouts/ } } }
    ]
  },
  // P453: Add scene… opens the picker.
  {
    id: 'scenes-add',
    open: STUDIO,
    steps: [{ click: { name: 'Add scene…' }, wait: 900 }],
    close: [ESC]
  },
  // P457, P462: a click puts Talking head on stream.
  {
    id: 'scenes-pick',
    open: STUDIO,
    steps: [
      { cmd: ['select-camera-device', { settleMs: 250 }], wait: 600 },
      { click: { name: 'Talking head', role: 'button' }, wait: 1500 },
      PRESSED('Talking head', true),
      TREE({ has: ['On stream: Talking head'], timeoutMs: 6000 })
    ],
    close: [
      { click: { name: 'Demo', role: 'button' }, wait: 1500 },
      PRESSED('Demo', true),
      { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true, wait: 400 }
    ],
    finally: [{ cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true }]
  },
  // P464: Demo dragged onto Talking head's place.
  {
    id: 'scenes-drag',
    open: STUDIO,
    steps: [
      AT(0, 'Talking head'),
      { drag: { from: CARD(1), to: CARD(0) }, wait: 900 },
      AT(0, 'Demo'),
      AT(1, 'Talking head')
    ],
    close: [{ drag: { from: CARD(1), to: CARD(0) }, wait: 900 }, AT(0, 'Talking head')]
  },
  // P465: the cards sit in a row, so Alt+Left moves the focused card back one place and Alt+Right forward (the
  // Electron rows' Alt+Up and Alt+Down, P282).
  {
    id: 'scenes-alt-move',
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
  // P466: the card's actions menu.
  {
    id: 'scenes-menu',
    open: STUDIO,
    steps: [{ click: { name: 'Actions for Demo' }, wait: 700 }],
    close: [ESC]
  }
]

const control = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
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
const OPEN = ['scenes-open']
const CAMERA_OFF =
  '^Camera is off\\. Choose one in Sources to use Talking head, Side by side, and Camera only\\.$'

export const ROWS = [
  control(
    'P452',
    '"Edit scene" (opens the Scene page; checked by the state)',
    ['scenes-edit'],
    '^Edit scene$',
    'button'
  ),
  control('P453', '"Add scene…"', OPEN, '^Add scene…$', 'button'),
  text('P453', 'The Add scene picker it opens', ['scenes-add'], '^Add scene$', 'dialog'),
  text(
    'P455',
    'Scenes line with the scene keys',
    OPEN,
    '^Each scene shows its own screen\\. Ctrl\\+Alt\\+Shift\\+1 to Ctrl\\+Alt\\+Shift\\+9 switch them from any app\\.$',
    'label'
  ),
  control('P457', 'Scene card "Demo" (the scene on stream)', OPEN, '^Demo$', 'button'),
  control(
    'P457',
    'Scene card "Talking head" goes on stream (checked by the state)',
    ['scenes-pick'],
    '^Talking head$',
    'button'
  ),
  text('P459', 'Card meta "Test pattern"', OPEN, '^Test pattern$', 'label'),
  text('P459', 'Card meta "No screen" (Camera only)', OPEN, '^No screen$', 'label'),
  ...[1, 2, 3, 4].map((slot) =>
    text(
      'P461',
      `Key chip "Ctrl+Alt+Shift+${slot}"`,
      OPEN,
      `^Ctrl\\+Alt\\+Shift\\+${slot}$`,
      'label'
    )
  ),
  text(
    'P462',
    'The scene on stream, named under the list',
    ['scenes-pick'],
    '^On stream: Talking head$',
    'heading'
  ),
  text('P463', 'Camera scene off with its reason (camera off)', OPEN, '^Talking head$', 'button', {
    disabled: true,
    description: CAMERA_OFF.slice(1, -1)
  }),
  control(
    'P464',
    "Drag: Demo onto Talking head's place (order checked by the state)",
    ['scenes-drag'],
    '^Demo$',
    'button'
  ),
  control(
    'P465',
    'Alt+Left / Alt+Right on the focused card (order checked by the state)',
    ['scenes-alt-move'],
    '^Demo$',
    'button'
  ),
  control('P466', 'Kebab "Actions for Demo"', OPEN, '^Actions for Demo$', 'button'),
  ...['Rename…', 'Change screen…', 'Set key…', 'Duplicate', 'Delete'].map((item) => ({
    ...control('P466', `Actions menu "${item}"`, ['scenes-menu'], `^${item}$`, 'menu-item'),
    kind: 'menu-item'
  })),
  text('P467', 'Camera-gap reason, once', OPEN, CAMERA_OFF, 'label'),
  control('P467', '"Open Sources"', OPEN, '^Open Sources$', 'button')
]
