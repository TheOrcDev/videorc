// Visual + AccessKit parity proof scenarios and rows for macOS OS Integration Part 1:
// - P1510: Text context menu (macOS NSSpellChecker suggestions + "No Guesses Found", Cut/Copy/Paste/Select All)
// - P1496 / P1515: Close/Quit while live holds and opens End livestream dialog
// - P1536: Global shortcuts registration problem notice in Notifications bell
// - P1537: Settings -> Shortcuts recorder armed state
//
// Full live behavioral checks for P1494-P1508, P1510, P1513, P1515-P1521, P1526-P1534,
// P1536, and P1537 are additionally verified by `scripts/smoke-os-integration-1-parity.mjs`.

const DEST_TAB = { tab: 'streaming' }
const STUDIO_TAB = { tab: 'studio' }
const SETTINGS_SHORTCUTS = { tab: 'settings', subTab: 'shortcuts' }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }

const CLEAR_OS = [
  { key: 'Escape', wait: 200 },
  { cmd: ['os-integration-parity-seed', { clear: true }], optional: true, wait: 250 },
  SCROLL_TOP
]

export const SCENARIOS = [
  // P1510: Text context menu with macOS NSSpellChecker suggestions for a misspelled word.
  {
    id: 'os-text-context-menu-spelling',
    open: DEST_TAB,
    menuWalk: 6,
    steps: [
      { scroll: { dy: 380 }, wait: 250 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: 'recieve' }],
        wait: 250
      },
      {
        cmd: ['ui-click', { role: 'text-input', label: 'Title', button: 'right' }],
        wait: 350
      }
    ],
    close: [
      { key: 'Escape', wait: 200 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: '' }],
        optional: true,
        wait: 200
      }
    ],
    finally: [
      { key: 'Escape', wait: 200 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: '' }],
        optional: true,
        wait: 200
      },
      SCROLL_TOP
    ]
  },

  // P1510: Text context menu showing "No Guesses Found" when NSSpellChecker has no match.
  {
    id: 'os-text-context-menu-no-guesses',
    open: DEST_TAB,
    menuWalk: 6,
    steps: [
      { scroll: { dy: 380 }, wait: 250 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: 'zxqvbnmjk' }],
        wait: 250
      },
      {
        cmd: ['ui-click', { role: 'text-input', label: 'Title', button: 'right' }],
        wait: 350
      }
    ],
    close: [
      { key: 'Escape', wait: 200 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: '' }],
        optional: true,
        wait: 200
      }
    ],
    finally: [
      { key: 'Escape', wait: 200 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: '' }],
        optional: true,
        wait: 200
      },
      SCROLL_TOP
    ]
  },

  // P1496 / P1515: Close or quit while live holds close and asks End livestream.
  {
    id: 'os-quit-while-live-end-dialog',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: ['os-integration-parity-seed', { clear: true, livestreamOnAir: true }],
        wait: 250
      },
      {
        cmd: ['os-integration-parity-seed', { requestQuit: true }],
        wait: 400
      }
    ],
    close: [
      { click: { name: 'Keep streaming', role: 'button' }, opt: true, wait: 250 },
      { key: 'Escape', wait: 200 }
    ],
    finally: [
      { click: { name: 'Keep streaming', role: 'button' }, opt: true, wait: 250 },
      ...CLEAR_OS
    ]
  },

  // P1536: Registration problem notice in Notifications bell ("Global shortcuts didn't register").
  {
    id: 'os-shortcuts-registration-notice',
    open: STUDIO_TAB,
    steps: [
      { cmd: ['os-integration-parity-seed', { clear: true }], wait: 250 },
      {
        cmd: [
          'os-integration-parity-seed',
          {
            registrationProblem: {
              title: "Global shortcuts didn't register",
              description: 'Another app is using ⌃⌥H. Pick a different key in Settings.'
            }
          }
        ],
        wait: 350
      },
      { cmd: ['ui-click', { id: 'notification-bell' }], wait: 350 }
    ],
    close: [{ cmd: ['ui-click', { id: 'notification-bell' }], wait: 250 }],
    finally: CLEAR_OS
  },

  // P1537: Settings -> Shortcuts recorder armed state.
  {
    id: 'os-shortcuts-recorder-armed',
    open: SETTINGS_SHORTCUTS,
    steps: [
      { cmd: ['os-integration-parity-seed', { clear: true }], wait: 200 },
      // The default Control+Alt+H, spelled the platform's way (`accelerator_label`).
      {
        click: {
          name: process.platform === 'darwin' ? 'Hide screen: ⌃⌥H' : 'Hide screen: Ctrl+Alt+H',
          role: 'button'
        },
        wait: 300
      }
    ],
    close: [
      { key: 'Escape', wait: 200 },
      { cmd: ['global-shortcuts-recorder', { armed: false }], optional: true, wait: 200 }
    ],
    finally: [
      { key: 'Escape', wait: 200 },
      { cmd: ['global-shortcuts-recorder', { armed: false }], optional: true, wait: 200 },
      ...CLEAR_OS
    ]
  }
]

export const ROWS = [
  {
    row: 'P1510',
    title: 'Text context menu spelling suggestion for "recieve"',
    kind: 'menu-item',
    states: ['os-text-context-menu-spelling'],
    label: '^receive$',
    role: 'menu-item'
  },
  {
    row: 'P1510',
    title: 'Text context menu "No Guesses Found" for gibberish word',
    kind: 'text',
    states: ['os-text-context-menu-no-guesses'],
    label: '^No Guesses Found$',
    role: 'menu-item'
  },
  {
    row: 'P1510',
    title: 'Text context menu "Cut" item',
    kind: 'menu-item',
    states: ['os-text-context-menu-spelling'],
    label: '^Cut$',
    role: 'menu-item'
  },
  {
    row: 'P1510',
    title: 'Text context menu "Copy" item',
    kind: 'menu-item',
    states: ['os-text-context-menu-spelling'],
    label: '^Copy$',
    role: 'menu-item'
  },
  {
    row: 'P1510',
    title: 'Text context menu "Paste" item',
    kind: 'menu-item',
    states: ['os-text-context-menu-spelling'],
    label: '^Paste$',
    role: 'menu-item'
  },
  {
    row: 'P1510',
    title: 'Text context menu "Select All" item',
    kind: 'menu-item',
    states: ['os-text-context-menu-spelling'],
    label: '^Select All$',
    role: 'menu-item'
  },
  {
    row: 'P1515',
    title: 'Quit while live holds exit and shows End livestream dialog',
    kind: 'text',
    states: ['os-quit-while-live-end-dialog'],
    label: 'End livestream',
    role: 'dialog'
  },
  {
    row: 'P1515',
    title: '"Keep streaming" button inside live-exit End livestream dialog',
    kind: 'control',
    states: ['os-quit-while-live-end-dialog'],
    label: '^Keep streaming$',
    role: 'button'
  },
  {
    row: 'P1536',
    title: 'Global shortcuts registration problem notice in Notifications bell',
    kind: 'text',
    states: ['os-shortcuts-registration-notice'],
    label: "Global shortcuts didn't register"
  },
  {
    row: 'P1536',
    title: '"Open Shortcuts" action button on registration problem notice',
    kind: 'control',
    states: ['os-shortcuts-registration-notice'],
    label: '^Open Shortcuts$',
    role: 'button'
  },
  {
    row: 'P1537',
    title: 'Settings -> Shortcuts armed recorder ("Hide screen: press the new shortcut")',
    kind: 'control',
    states: ['os-shortcuts-recorder-armed'],
    label: '^Hide screen: press the new shortcut$',
    role: 'button'
  }
]
