// Windows parity proof for the Rename scene dialog (docs/gpui/parity.md P312, P477; `scene-dialogs.tsx`): its title,
// the Name field, the helper line, Cancel and Rename, and the two inline errors (a name another scene has, an empty
// name). Rename is pressed only with a name the dialog refuses, so no scene is renamed; every state cancels.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area scene-rename \
//     --scenarios scripts/lib/parity-proof-scene-rename.mjs --rows scripts/lib/parity-proof-scene-rename.mjs
//
// The proof profile's own scenes (Talking head, Demo, Side by side, Camera only), on the Scene page. Nothing types a
// digit.

const SCENE_PAGE = { tab: 'layout' }
const ESC = { key: 'Escape', wait: 300 }
const CANCEL = [{ click: { name: 'Cancel', role: 'button' }, opt: true }, ESC]
const OPEN = [
  { click: { name: 'Actions for Demo' }, wait: 600 },
  { click: { name: 'Rename…', role: 'menu-item' }, wait: 900 }
]
const FIELD = { name: 'Name', role: 'text-input' }
const CLEAR = [
  { key: 'a', mods: ['cmd'], wait: 200 },
  { key: 'Backspace', wait: 300 }
]
const RENAME = { click: { name: 'Rename', role: 'button' }, wait: 700 }
const HAS = (...has) => ({ check: { has, timeoutMs: 4000 } })

const state = (id, steps) => ({ id, open: SCENE_PAGE, steps, close: CANCEL, finally: [ESC] })

export const SCENARIOS = [
  // P312, P477: the dialog as it opens, the name selected, the helper line under it.
  state('sr-open', [...OPEN, HAS({ role: 'dialog', label: 'Rename scene' })]),
  // P477: a name another scene has.
  state('sr-taken', [
    ...OPEN,
    { type: { selector: FIELD, text: 'x' }, wait: 200 },
    ...CLEAR,
    { type: { selector: FIELD, text: 'Talking head' }, wait: 300 },
    RENAME,
    HAS('A scene with this name already exists.')
  ]),
  // P477: an empty name.
  state('sr-empty', [
    ...OPEN,
    { type: { selector: FIELD, text: 'x' }, wait: 200 },
    ...CLEAR,
    RENAME,
    HAS('Use a name between 1 and 80 characters.')
  ])
]

const control = (row, title, states, label, role = 'button') => ({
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
  role
})

export const ROWS = [
  text('P312', 'Dialog "Rename scene"', ['sr-open'], '^Rename scene$', 'dialog'),
  control('P312', 'The Name field', ['sr-open'], '^Name$', 'text-input'),
  text('P312', '"Names must be unique."', ['sr-open'], '^Names must be unique\\.$'),
  control('P312', '"Rename"', ['sr-open'], '^Rename$'),
  control('P312', '"Cancel"', ['sr-open'], '^Cancel$'),
  control('P477', '"Name" input', ['sr-open'], '^Name$', 'text-input'),
  text('P477', 'A taken name', ['sr-taken'], '^A scene with this name already exists\\.$'),
  text('P477', 'An empty name', ['sr-empty'], '^Use a name between 1 and 80 characters\\.$')
]
