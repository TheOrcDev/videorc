// Windows parity proof of the shell's frame, title bar, tabs and keys (P043, P045-P061, #2786).
//
// Every key a state presses is checked by what it did (`check` steps: `main-window-state`'s answer or the tree), so
// a key that did nothing leaves its state unreached and its rows failed. Fake data only: Record (P059) runs against a
// refused `session.start`, so nothing records; the live session is the debug `os-integration-parity-seed`; nothing
// plays a sound and nothing goes live.
//
// Notes safety rule (as parity-proof-notes-dialogs.mjs): a state that turns the Notes window's capture protection off
// for its shots turns it back on in `close` and `finally`.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area shell-frame \
//     --scenarios scripts/lib/parity-proof-shell-frame.mjs --rows scripts/lib/parity-proof-shell-frame.mjs

const STUDIO = { tab: 'studio' }
const HEALTH = { tab: 'diagnostics' }
const AVATAR = { tab: 'avatar' }

// With nothing focused a key never reaches the shell: Tab puts the focus on the sidebar's first button.
const FOCUS = { key: 'Tab', wait: 300 }
const ESC = { key: 'Escape', wait: 300 }
const chord = (key, ...mods) => ({ key, mods: ['Meta', ...mods], wait: 900 })
const STATE = (fields, extra = {}) => ({ check: { cmd: ['main-window-state'], fields, ...extra } })
const TREE = (wants) => ({ check: wants })

const NOTES_SHOT = [
  { cmd: ['notes-window-set-capture-protection', { enabled: false }], optional: true, wait: 250 }
]
const NOTES_CLOSE = [
  { cmd: ['notes-window-set-capture-protection', { enabled: true }], optional: true, wait: 200 },
  { cmd: ['notes-window-close'], optional: true, wait: 350 }
]
const SM_CLOSE = [{ cmd: ['comments-window-close'], optional: true, wait: 350 }]
const CAPTIONS_CLOSE = [{ cmd: ['captions-window-close'], optional: true, wait: 350 }]
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }

// Search's dialog (the sidebar's Search button has the same name).
const SEARCH_DIALOG = { role: 'dialog', label: 'Search' }
const GALLERY = { width: 1280, height: 800 }
// A click leaves the focus on the button it pressed, and opening the Studio page again while it is open does not
// give the page the focus back: another page first, so the next look's Space reaches the page.
const LEAVE_STUDIO = { cmd: ['open-tab', HEALTH], wait: 600 }

export const SCENARIOS = [
  // P043 (its title, at least 960×660; the 1180×780 it opens at is W03's, as the harness sizes every run's window to
  // the gallery's 1280×800), P045 (Mica), P046 (the OS draws the title bar).
  {
    id: 'frame-main',
    open: STUDIO,
    steps: [
      STATE({
        frame: { title: /^Studio – Videorc$/, backdrop: 'mica', titleBarHeight: { min: 20 } }
      }),
      { cmd: ['main-window-set-bounds', { width: 600, height: 400 }], wait: 600 },
      STATE({ bounds: { width: { min: 959, max: 961 }, height: { min: 659, max: 661 } } }),
      { cmd: ['main-window-set-bounds', GALLERY], wait: 600 },
      STATE({ bounds: { width: { min: 1279, max: 1281 } } })
    ],
    finally: [{ cmd: ['main-window-set-bounds', GALLERY], optional: true }]
  },
  // P047: a page key puts the focus on the page's title.
  {
    id: 'title-focus',
    open: HEALTH,
    steps: [FOCUS, chord('2'), TREE({ focused: 'heading Sources' })]
  },
  // P049: the page tabs (Avatar's Profile / Greetings).
  { id: 'page-tabs', open: AVATAR, steps: [] },
  // P050: a page's crash stays inside the page.
  {
    id: 'page-error',
    open: HEALTH,
    steps: [
      { cmd: ['shell-dialogs-parity-seed', { errorPanel: 'page' }], wait: 600 },
      TREE({ has: ['This page hit a problem'] })
    ],
    close: [{ cmd: ['shell-dialogs-parity-seed', { errorPanel: null }], optional: true }]
  },
  // P051: Ctrl+K opens Search, and closes it from inside.
  {
    id: 'search-key',
    open: STUDIO,
    steps: [chord('k'), TREE({ has: [SEARCH_DIALOG] })],
    close: [ESC]
  },
  {
    id: 'search-toggle',
    open: STUDIO,
    steps: [
      chord('k'),
      TREE({ has: [SEARCH_DIALOG] }),
      chord('k'),
      TREE({ lacks: [SEARCH_DIALOG] })
    ],
    close: [ESC]
  },
  // P052: Ctrl+P shows the Preview and hides it again (on Windows the Preview docks; there is no floating window).
  {
    id: 'preview-key',
    open: STUDIO,
    steps: [chord('p'), TREE({ lacks: ['Preview is closed'] })],
    close: [chord('p'), TREE({ has: ['Preview is closed'] })]
  },
  {
    id: 'preview-toggle',
    open: STUDIO,
    steps: [
      chord('p'),
      TREE({ lacks: ['Preview is closed'] }),
      chord('p'),
      TREE({ has: ['Preview is closed'] })
    ]
  },
  // P048 (the aux window's header) and P053: Ctrl+Shift+N opens Notes, closes it, and works from Stream Manager.
  {
    id: 'notes-key',
    open: HEALTH,
    window: 'notes',
    steps: [FOCUS, chord('n', 'Shift'), STATE({ notesOpen: true }), ...NOTES_SHOT],
    close: NOTES_CLOSE,
    finally: NOTES_CLOSE
  },
  {
    id: 'notes-toggle',
    open: HEALTH,
    steps: [
      FOCUS,
      chord('n', 'Shift'),
      STATE({ notesOpen: true }),
      chord('n', 'Shift'),
      STATE({ notesOpen: false })
    ],
    close: NOTES_CLOSE,
    finally: NOTES_CLOSE
  },
  {
    id: 'notes-from-sm',
    open: HEALTH,
    window: 'notes',
    steps: [
      FOCUS,
      chord('j'),
      STATE({ streamManagerOpen: true }),
      { cmd: ['ui-key', { key: 'Tab', window: 'stream-manager' }], wait: 300 },
      {
        cmd: ['ui-key', { key: 'n', modifiers: ['Control', 'Shift'], window: 'stream-manager' }],
        wait: 900
      },
      STATE({ notesOpen: true }),
      ...NOTES_SHOT
    ],
    close: [...NOTES_CLOSE, ...SM_CLOSE],
    finally: [...NOTES_CLOSE, ...SM_CLOSE]
  },
  // P054: Ctrl+J shows Stream Manager.
  {
    id: 'sm-key',
    open: HEALTH,
    window: 'stream-manager',
    steps: [FOCUS, chord('j'), STATE({ streamManagerOpen: true })],
    close: SM_CLOSE,
    finally: SM_CLOSE
  },
  // P055: Ctrl+Shift+J opens it and closes it.
  {
    id: 'sm-toggle-on',
    open: HEALTH,
    window: 'stream-manager',
    steps: [FOCUS, chord('j', 'Shift'), STATE({ streamManagerOpen: true })],
    close: SM_CLOSE,
    finally: SM_CLOSE
  },
  {
    id: 'sm-toggle-off',
    open: HEALTH,
    steps: [
      FOCUS,
      chord('j', 'Shift'),
      STATE({ streamManagerOpen: true }),
      chord('j', 'Shift'),
      STATE({ streamManagerOpen: false })
    ],
    close: SM_CLOSE,
    finally: SM_CLOSE
  },
  // P056: Ctrl+Shift+C opens the Captions reader and closes it.
  {
    id: 'captions-key',
    open: HEALTH,
    window: 'captions',
    steps: [FOCUS, chord('c', 'Shift'), STATE({ captionsOpen: true })],
    close: CAPTIONS_CLOSE,
    finally: CAPTIONS_CLOSE
  },
  {
    id: 'captions-toggle',
    open: HEALTH,
    steps: [
      FOCUS,
      chord('c', 'Shift'),
      STATE({ captionsOpen: true }),
      chord('c', 'Shift'),
      STATE({ captionsOpen: false })
    ],
    close: CAPTIONS_CLOSE,
    finally: CAPTIONS_CLOSE
  },
  // P057: Ctrl+Shift+B opens the notification centre and closes it.
  {
    id: 'bell-key',
    open: HEALTH,
    steps: [FOCUS, chord('b', 'Shift'), TREE({ has: ['No notifications'] })],
    close: [chord('b', 'Shift'), TREE({ lacks: ['No notifications'] })]
  },
  {
    id: 'bell-toggle',
    open: HEALTH,
    steps: [
      FOCUS,
      chord('b', 'Shift'),
      TREE({ has: ['No notifications'] }),
      chord('b', 'Shift'),
      TREE({ lacks: ['No notifications'] })
    ],
    close: [ESC]
  },
  // P058: Ctrl+/ opens Settings → Shortcuts.
  {
    id: 'shortcuts-key',
    open: HEALTH,
    steps: [FOCUS, chord('/'), STATE({ page: /Settings/ }), TREE({ has: ['Global shortcuts'] })]
  },
  // P059: Space on the Studio page presses Record (refused here, so nothing records) ...
  {
    id: 'space-record',
    open: STUDIO,
    steps: [
      {
        mitm: {
          'session.start': {
            ok: false,
            error: { code: 'proof', message: 'Proof: Space pressed Record; nothing was recorded.' }
          }
        },
        wait: 200
      },
      { key: 'Space', wait: 1500 },
      TREE({ has: ["Couldn't start recording"] })
    ],
    close: [
      { click: { name: 'Dismiss' }, opt: true },
      { mitmClear: true, wait: 200 },
      LEAVE_STUDIO
    ],
    finally: [{ mitmClear: true }]
  },
  // ... and while live asks End livestream first.
  {
    id: 'space-live',
    open: STUDIO,
    steps: [
      LIVE_ON,
      { key: 'Space', wait: 1200 },
      TREE({ has: [{ role: 'dialog', label: 'End livestream?' }], timeoutMs: 6000 })
    ],
    close: [
      { click: { name: 'Keep streaming' }, opt: true },
      { ...LIVE_OFF, wait: 1500 },
      LEAVE_STUDIO
    ],
    finally: [LIVE_OFF]
  },
  // P060: D flips the theme (the toggle's description says what the next press does).
  {
    id: 'theme-d',
    open: HEALTH,
    steps: [FOCUS, { key: 'd', wait: 900 }],
    close: [{ key: 'd', wait: 600 }]
  },
  // P061: with a dialog open, no shell chord fires.
  {
    id: 'modal-gate',
    open: HEALTH,
    steps: [
      { cmd: ['shell-dialogs-parity-seed', { whatsNew: {} }], wait: 800 },
      FOCUS,
      chord('j'),
      chord('n', 'Shift'),
      chord('c', 'Shift'),
      chord('2'),
      STATE({ streamManagerOpen: false, notesOpen: false, captionsOpen: false })
    ],
    close: [ESC, { cmd: ['shell-dialogs-parity-seed', { whatsNew: null }], optional: true }],
    finally: [...NOTES_CLOSE, ...SM_CLOSE, ...CAPTIONS_CLOSE]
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
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role
})
// A state whose key closed what it opened: its `check` steps proved the close, and the row reads the main window
// (on Health; Search's toggle runs on Studio).
const HEALTH_WINDOW = '^Health – Videorc$'
const closed = (row, title, state) => text(row, title, [state], HEALTH_WINDOW, 'window')

export const ROWS = [
  text(
    'P043',
    'Main window, title and its 960×660 floor',
    ['frame-main'],
    '^Studio – Videorc$',
    'window'
  ),
  text('P045', 'Mica backdrop (DWMSBT_MAINWINDOW)', ['frame-main'], '^Studio – Videorc$', 'window'),
  text('P046', 'Title bar the OS draws', ['frame-main'], '^Studio – Videorc$', 'window'),
  control(
    'P047',
    'Page title takes the focus after Ctrl+2',
    ['title-focus'],
    '^Sources$',
    'heading'
  ),
  text('P048', 'Notes window header', ['notes-key'], '^Notes$', 'heading'),
  text('P048', 'Stream Manager window header', ['sm-key'], '^Stream Manager$', 'heading'),
  text('P048', 'Captions reader window header', ['captions-key'], '^Captions reader$', 'heading'),
  control('P049', 'Page tab "Profile"', ['page-tabs'], '^Profile$', 'tab'),
  control('P049', 'Page tab "Greetings"', ['page-tabs'], '^Greetings$', 'tab'),
  text('P050', '"This page hit a problem"', ['page-error'], '^This page hit a problem$', 'alert'),
  text('P050', '"Other pages still work."', ['page-error'], '^Other pages still work\\.$'),
  control('P050', '"Reload page"', ['page-error'], '^Reload page$', 'button'),
  text('P051', 'Ctrl+K opens Search', ['search-key'], '^Search$', 'dialog'),
  text('P051', 'Ctrl+K inside Search closes it', ['search-toggle'], '^Studio – Videorc$', 'window'),
  control('P052', 'Ctrl+P shows the Preview (docked)', ['preview-key'], '^Pop out$', 'button'),
  text('P052', 'Ctrl+P again closes it', ['preview-toggle'], '^Preview is closed$'),
  text('P053', 'Ctrl+Shift+N opens Notes', ['notes-key'], '^Notes$', 'heading'),
  closed('P053', 'Ctrl+Shift+N again closes it', 'notes-toggle'),
  text('P053', 'Ctrl+Shift+N from Stream Manager', ['notes-from-sm'], '^Notes$', 'heading'),
  text('P054', 'Ctrl+J shows Stream Manager', ['sm-key'], '^Stream Manager$', 'heading'),
  text(
    'P055',
    'Ctrl+Shift+J opens Stream Manager',
    ['sm-toggle-on'],
    '^Stream Manager$',
    'heading'
  ),
  closed('P055', 'Ctrl+Shift+J again closes it', 'sm-toggle-off'),
  text(
    'P056',
    'Ctrl+Shift+C opens the Captions reader',
    ['captions-key'],
    '^Captions reader$',
    'heading'
  ),
  closed('P056', 'Ctrl+Shift+C again closes it', 'captions-toggle'),
  text('P057', 'Ctrl+Shift+B opens the notification centre', ['bell-key'], '^No notifications$'),
  closed('P057', 'Ctrl+Shift+B again closes it', 'bell-toggle'),
  text(
    'P058',
    'Ctrl+/ opens Settings → Shortcuts',
    ['shortcuts-key'],
    '^Global shortcuts$',
    'heading'
  ),
  control('P058', 'Settings tab "Shortcuts"', ['shortcuts-key'], '^Shortcuts$', 'tab'),
  text('P059', 'Space presses Record', ['space-record'], "^Couldn't start recording$"),
  text(
    'P059',
    'Space while live asks End livestream',
    ['space-live'],
    '^End livestream\\?$',
    'dialog'
  ),
  control('P059', '"Keep streaming"', ['space-live'], '^Keep streaming$', 'button'),
  control('P060', 'D flips the theme', ['theme-d'], '^Toggle color theme$', 'button', {
    description: '^Switch to dark theme$'
  }),
  text(
    'P061',
    'Chords do nothing behind a dialog',
    ['modal-gate'],
    "^What's new in Videorc",
    'dialog'
  )
]
