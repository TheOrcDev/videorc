// Windows parity proof of the Scene page's Camera inspector (P556, P559-P565, P567-P570, P572, P581-P583, #2786):
// placement, lens, camera look and the green screen key, with the debug fixture camera in Screen + camera and the
// camera selected on the stage.
//
// Every change is checked by what it did and put back: a choice goes back to the profile's own (Bottom right, Medium,
// Rectangle, Original, Fill crop, no mirror), a slider moved one step with its arrow key goes back one step (checked by
// the number beside it), and Reset camera settings puts a moved corner back through its own confirmation. The camera
// is off again after each state. Nothing records, goes live or plays a sound.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area camera-inspector \
//     --scenarios scripts/lib/parity-proof-camera-inspector.mjs --rows scripts/lib/parity-proof-camera-inspector.mjs

const SCENE = { tab: 'layout' }
const ESC = { key: 'Escape', wait: 300 }
const FIND = (selector, element) => ({ check: { cmd: ['ui-find', selector], fields: { element } } })
const RADIO = (label) => ({ label, role: 'radio-button' })
const CHECKED = (label, checked = true) => FIND(RADIO(label), { checked })
const PICK = (label, wait = 900) => ({ click: { name: label, role: 'radio-button' }, wait })
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })
const LACKS = (...lacks) => ({ check: { lacks, timeoutMs: 6000 } })
const VALUE = (name, value) => FIND({ label: `${name} value`, role: 'text-input' }, { value })
const SEED = [
  { cmd: ['select-camera-device', { settleMs: 250 }], wait: 600 },
  { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 800 },
  { click: { name: 'Select Camera' }, opt: true, wait: 600 },
  HAS({ role: 'heading', label: 'Placement' })
]
const CLEAR = [
  { cmd: ['select-layout-preset', { preset: 'screen-only', settleMs: 200 }], optional: true },
  { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true }
]
// The fixture camera's stored background (`cameraBackgrounds`, the D4 store): Windows' Blur tiles are off ("come to
// Windows in a later update"), so a blur is one another computer stored, put by the Studio's own settings write.
const FIXTURE_CAMERA_ID = 'camera:avfoundation-native:766964656f72632d666978747572652d63616d657261'
const BACKGROUND = (background) => ({
  cmd: [
    'studio-put-setting',
    { key: 'cameraBackgrounds', value: { [FIXTURE_CAMERA_ID]: background } }
  ],
  wait: 900
})
const BACKGROUND_OFF = { ...BACKGROUND({ mode: 'off' }), optional: true }
// A choice made, then the profile's own again.
const CHOICE = (id, pick, own, extra = []) => ({
  id,
  open: SCENE,
  steps: [...SEED, PICK(pick), CHECKED(pick), ...extra],
  close: [PICK(own), CHECKED(own)],
  finally: CLEAR
})
// A slider one step right with its arrow key (the number beside it moves off `own`), then one step back.
// How far the inspector scrolls (a wheel over its Placement heading) to bring each slider inside the 800 px window.
const SCROLL = { Margin: 700, Zoom: 1050, 'Pan X': 1110, 'Pan Y': 1170, Brightness: 1350 }
const NUDGE = (id, name, own, extra = [], back = []) => ({
  id,
  open: SCENE,
  steps: [
    ...SEED,
    { scroll: { label: 'Placement', dy: SCROLL[name] }, wait: 600 },
    VALUE(name, own),
    { cmd: ['ui-focus', { label: name, role: 'slider' }], wait: 300 },
    { key: 'ArrowRight', wait: 700 },
    VALUE(name, new RegExp(`^(?!${own}$).+`)),
    ...extra
  ],
  close: [
    { cmd: ['ui-focus', { label: name, role: 'slider' }], wait: 300 },
    { key: 'ArrowLeft', wait: 700 },
    VALUE(name, own),
    ...back
  ],
  finally: CLEAR
})

export const SCENARIOS = [
  // The inspector as it opens on the camera (the profile's own placement and lens).
  {
    id: 'cam-open',
    open: SCENE,
    steps: [
      ...SEED,
      CHECKED('Bottom right'),
      CHECKED('Medium'),
      CHECKED('Rectangle'),
      CHECKED('Fill crop')
    ],
    finally: CLEAR
  },
  // P556: a moved corner, then Reset camera settings asks first; its confirmation puts the corner back.
  {
    id: 'cam-reset',
    open: SCENE,
    steps: [
      ...SEED,
      PICK('Top left'),
      CHECKED('Top left'),
      { click: { name: 'Reset camera settings', role: 'button' }, wait: 900 },
      HAS({ role: 'dialog', label: 'Reset camera settings?' })
    ],
    close: [{ click: { id: 'scene-camera-reset-confirm' }, wait: 1200 }, CHECKED('Bottom right')],
    finally: [ESC, { click: { name: 'Bottom right', role: 'radio-button' }, opt: true }, ...CLEAR]
  },
  CHOICE('cam-corner', 'Top left', 'Bottom right'),
  CHOICE('cam-size', 'Large', 'Medium'),
  // P561, P562: Rounded brings the Corner radius slider.
  CHOICE('cam-rounded', 'Rounded', 'Rectangle', [HAS({ role: 'slider', label: 'Corner radius' })]),
  // P582, P583: Green screen (the one background choice Windows has) shows the key's three sliders and Hide edges;
  // Off again after.
  CHOICE('cam-green', 'Green screen', 'Off', [HAS({ role: 'slider', label: 'Similarity' })]),
  // P581: a stored blur shows Blur strength with its number and marks; Off again after.
  {
    id: 'cam-blur',
    open: SCENE,
    steps: [
      BACKGROUND({ mode: 'blur', blurPct: 50, edges: 'balanced' }),
      ...SEED,
      HAS({ role: 'slider', label: 'Blur strength' }, 'Slight', 'Strong'),
      VALUE('Blur strength', '50')
    ],
    close: [BACKGROUND_OFF, LACKS({ role: 'slider', label: 'Blur strength' })],
    finally: [BACKGROUND_OFF, ...CLEAR]
  },
  // P561, P563: a circle has no aspect.
  CHOICE('cam-circle', 'Circle', 'Rectangle', [LACKS(RADIO('Square'))]),
  // P563: a cropping aspect says what it crops.
  CHOICE('cam-square', 'Square', 'Original', [
    HAS('Crops the sides of the camera. Frame yourself centered.')
  ]),
  CHOICE('cam-fit', 'Fit frame', 'Fill crop'),
  // P568: Mirror camera on, then off.
  {
    id: 'cam-mirror',
    open: SCENE,
    steps: [
      ...SEED,
      { click: { name: 'Mirror camera', role: 'switch' }, wait: 900 },
      FIND({ label: 'Mirror camera', role: 'switch' }, { checked: true })
    ],
    close: [
      { click: { name: 'Mirror camera', role: 'switch' }, wait: 900 },
      FIND({ label: 'Mirror camera', role: 'switch' }, { checked: false })
    ],
    finally: CLEAR
  },
  NUDGE('cam-margin', 'Margin', '32'),
  NUDGE('cam-zoom', 'Zoom', '100'),
  NUDGE('cam-pan-x', 'Pan X', '0'),
  NUDGE('cam-pan-y', 'Pan Y', '0'),
  // P572: a moved Brightness turns Reset camera look on; one step back turns it off again.
  NUDGE(
    'cam-brightness',
    'Brightness',
    '0',
    [FIND({ label: 'Reset camera look', role: 'button' }, { enabled: true })],
    [FIND({ label: 'Reset camera look', role: 'button' }, { enabled: false })]
  )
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
const OPEN = ['cam-open']
const esc = (words) => words.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
const exact = (words) => `^${esc(words)}$`
const radios = (row, group, labels, changed = {}) =>
  labels.map((label) =>
    control(
      row,
      `${group} "${label}"${changed[label] ? ' (chosen and back; checked by the state)' : ''}`,
      changed[label] ? [changed[label]] : OPEN,
      exact(label),
      'radio-button'
    )
  )
const slider = (row, name, state) => [
  control(
    row,
    `"${name}" slider (one step and back; checked by its number)`,
    [state],
    exact(name),
    'slider'
  ),
  control(row, `"${name}" number`, OPEN, exact(`${name} value`), 'text-input')
]

export const ROWS = [
  control('P581', '"Blur strength" slider', ['cam-blur'], exact('Blur strength'), 'slider'),
  control(
    'P581',
    '"Blur strength" number',
    ['cam-blur'],
    exact('Blur strength value'),
    'text-input'
  ),
  text('P581', 'Mark "Slight"', ['cam-blur'], exact('Slight')),
  text('P581', 'Mark "Strong"', ['cam-blur'], exact('Strong')),
  control('P582', '"Similarity"', ['cam-green'], exact('Similarity'), 'slider'),
  control('P582', '"Smoothness"', ['cam-green'], exact('Smoothness'), 'slider'),
  control('P582', '"Spill removal"', ['cam-green'], exact('Spill removal'), 'slider'),
  text('P583', '"Hide edges"', ['cam-green'], exact('Hide edges')),
  ...['left', 'top', 'right', 'bottom'].map((side) =>
    control(
      'P583',
      `Hide ${side} edge (%)`,
      ['cam-green'],
      exact(`Hide ${side} edge, percent of the camera`),
      'text-input'
    )
  ),
  text(
    'P583',
    'Its line (up to 25% a side)',
    ['cam-green'],
    "^Makes the camera's edges see-through"
  ),
  control('P556', '"Reset camera settings"', OPEN, exact('Reset camera settings'), 'button'),
  text(
    'P556',
    'Its confirmation "Reset camera settings?"',
    ['cam-reset'],
    exact('Reset camera settings?'),
    'dialog'
  ),
  ...radios('P559', 'Corner', ['Top left', 'Top right', 'Bottom left', 'Bottom right'], {
    'Top left': 'cam-corner'
  }),
  ...radios('P560', 'Size', ['Small', 'Medium', 'Large'], { Large: 'cam-size' }),
  ...radios('P561', 'Shape', ['Rectangle', 'Rounded', 'Circle'], {
    Rounded: 'cam-rounded',
    Circle: 'cam-circle'
  }),
  ...slider('P562', 'Corner radius', 'cam-rounded').slice(0, 1),
  ...radios('P563', 'Aspect', ['Original', 'Square', 'Portrait'], { Square: 'cam-square' }),
  text(
    'P563',
    'Crop note',
    ['cam-square'],
    exact('Crops the sides of the camera. Frame yourself centered.'),
    'label'
  ),
  ...slider('P564', 'Margin', 'cam-margin'),
  ...['X', 'Y', 'W', 'H'].map((field) =>
    control(
      'P565',
      `Camera "${field}" field`,
      OPEN,
      exact(`${field} percent of canvas`),
      'text-input'
    )
  ),
  ...radios('P567', 'Lens Fit', ['Fill crop', 'Fit frame'], { 'Fit frame': 'cam-fit' }),
  control(
    'P568',
    '"Mirror camera" (on and off; checked by the state)',
    ['cam-mirror'],
    exact('Mirror camera'),
    'switch'
  ),
  ...slider('P569', 'Zoom', 'cam-zoom'),
  ...slider('P570', 'Pan X', 'cam-pan-x'),
  ...slider('P570', 'Pan Y', 'cam-pan-y'),
  ...slider('P572', 'Brightness', 'cam-brightness'),
  control('P572', '"Contrast" slider', OPEN, exact('Contrast'), 'slider'),
  control('P572', '"Saturation" slider', OPEN, exact('Saturation'), 'slider')
]
