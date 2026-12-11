// Windows parity proof for Settings → Shortcuts (docs/gpui/parity.md P1402-P1404, P1406): the Global shortcuts
// recorder fields, a field waiting for keys, the Scenes fields, the "Esc cancels, Backspace clears." hint, and the App
// shortcuts lists with their keys.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area settings-shortcuts \
//     --scenarios scripts/lib/parity-proof-settings-shortcuts.mjs \
//     --rows scripts/lib/parity-proof-settings-shortcuts.mjs
//
// Read-only: the keys as the proof profile has them. One field is clicked so it waits for keys, and Escape cancels it
// before any key is typed, so no shortcut is set, changed or cleared. P1405 (Wayland only) is n/a on Windows.

const SHORTCUTS = { tab: 'settings', subTab: 'shortcuts' }
const ESC = { key: 'Escape', wait: 300 }
const UP = { scroll: { dy: -5000 }, wait: 300 }

export const SCENARIOS = [
  // P1402, P1403, P1404, P1406: the page as it opens.
  { id: 'sc-page', open: SHORTCUTS, steps: [], close: [], finally: [UP] },
  // P1402: a field waiting for keys (cancelled with Escape).
  {
    id: 'sc-armed',
    open: SHORTCUTS,
    steps: [
      { click: { id: 'record-mic-toggle', role: 'button' }, wait: 500 },
      {
        check: {
          has: [{ role: 'button', label: 'Mute / unmute microphone: press the new shortcut' }],
          timeoutMs: 3000
        }
      }
    ],
    close: [ESC],
    finally: [ESC, UP]
  }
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

const PAGE = ['sc-page']

export const ROWS = [
  text('P1402', 'Section "Global shortcuts"', PAGE, '^Global shortcuts$', 'heading'),
  text('P1402', 'Its line', PAGE, '^Work system-wide, even when Videorc is in the background\\.'),
  control('P1402', '"Hide screen"', PAGE, '^Hide screen: ', 'button'),
  control('P1402', '"Record / stop recording"', PAGE, '^Record / stop recording: ', 'button'),
  control('P1402', '"Go Live / end livestream"', PAGE, '^Go Live / end livestream: ', 'button'),
  control('P1402', '"Mute / unmute microphone"', PAGE, '^Mute / unmute microphone: ', 'button'),
  control(
    'P1402',
    '"Turn system audio on or off"',
    PAGE,
    '^Turn system audio on or off: ',
    'button'
  ),
  control('P1402', '"Save a 30-second clip"', PAGE, '^Save a 30-second clip: ', 'button'),
  control('P1402', '"Save a 1-minute clip"', PAGE, '^Save a 1-minute clip: ', 'button'),
  control('P1402', '"Next scene"', PAGE, '^Next scene: ', 'button'),
  control('P1402', '"Previous scene"', PAGE, '^Previous scene: ', 'button'),
  control(
    'P1402',
    'A field waiting for keys',
    ['sc-armed'],
    '^Mute / unmute microphone: press the new shortcut$',
    'button'
  ),
  text('P1403', 'The list "Scenes"', PAGE, '^Scenes$'),
  text('P1404', '"cancels,"', PAGE, '^cancels,$'),
  text('P1404', '"clears."', PAGE, '^clears\\.$'),
  text('P1406', 'Section "App shortcuts"', PAGE, '^App shortcuts$', 'heading'),
  text('P1406', 'Its line', PAGE, '^Keys that work while Videorc is in front\\.$'),
  text('P1406', 'The list "Navigation"', PAGE, '^Navigation$'),
  text('P1406', 'The list "Stream Manager"', PAGE, '^Stream Manager$'),
  text('P1406', 'The list "Appearance"', PAGE, '^Appearance$')
]
