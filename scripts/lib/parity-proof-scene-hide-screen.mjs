// Windows parity proof for the Scene page's Hide screen section (docs/gpui/parity.md P616, P617;
// `hide-screen-section.tsx`): its title and description, and the Shortcut row with the hide key (the default
// Ctrl+Alt+H), which opens Settings → Shortcuts. The password-manager switch and list are macOS only (P618, P619).
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area scene-hide-screen \
//     --scenarios scripts/lib/parity-proof-scene-hide-screen.mjs --rows scripts/lib/parity-proof-scene-hide-screen.mjs
//
// Read-only: nothing is hidden and no key is changed; the Shortcut row only moves to Settings.

const SCENE_PAGE = { tab: 'layout' }
const BOTTOM = { scroll: { dy: 5000 }, wait: 500 }
const TOP = { scroll: { dy: -5000 }, wait: 300 }
const SHORTCUT_ROW = 'Shortcut, Ctrl+Alt+H'

export const SCENARIOS = [
  // P616, P617: the section at the bottom of the Scene page.
  { id: 'hs-section', open: SCENE_PAGE, steps: [BOTTOM], close: [TOP] },
  // P617: the row opens Settings → Shortcuts.
  {
    id: 'hs-to-shortcuts',
    open: SCENE_PAGE,
    steps: [
      BOTTOM,
      { click: { name: SHORTCUT_ROW, role: 'button' }, wait: 1000 },
      { check: { has: [{ role: 'heading', label: 'Global shortcuts' }], timeoutMs: 4000 } }
    ],
    close: [],
    finally: []
  }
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
  text('P616', 'Section "Hide screen"', ['hs-section'], '^Hide screen$', 'heading'),
  text(
    'P616',
    'Its description',
    ['hs-section'],
    '^Your screen turns into a frosted picture on the recording and every stream'
  ),
  control('P617', '"Shortcut" row with the key', ['hs-section'], '^Shortcut, Ctrl\\+Alt\\+H$'),
  text(
    'P617',
    'It opens Settings → Shortcuts',
    ['hs-to-shortcuts'],
    '^Global shortcuts$',
    'heading'
  )
]
