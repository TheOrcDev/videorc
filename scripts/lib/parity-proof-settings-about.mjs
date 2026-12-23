// Windows parity proof for Settings → About (docs/gpui/parity.md P1426-P1431): Support bundle with Open Health, the
// four links, the version with its release track, What's new… and its dialog, the update error with Try again, and
// the Updates row in each state (Check for updates, Checking…, the download's progress, Restart & install, and the
// external link of a build that doesn't update itself).
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area settings-about \
//     --scenarios scripts/lib/parity-proof-settings-about.mjs \
//     --rows scripts/lib/parity-proof-settings-about.mjs
//
// Fake data only. The updater's state is the debug `os-integration-2-parity-seed` `updaterStatus`, cleared after each
// state. What's new… is pressed (it only opens its dialog) and closed with Escape. Open Health, the links, Check for
// updates, Try again and Restart & install are never pressed, so nothing is opened, checked or installed.

const ABOUT = { tab: 'settings', subTab: 'about' }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }
const ESC = { key: 'Escape', wait: 250 }
const SEED = 'os-integration-2-parity-seed'
const CLEAR = { cmd: [SEED, { clear: true }], optional: true, wait: 250 }
const status = (updaterStatus) => [CLEAR, { cmd: [SEED, { updaterStatus }], wait: 400 }]

const state = (id, steps, extra = {}) => ({
  id,
  open: ABOUT,
  steps,
  close: [],
  finally: [ESC, CLEAR, SCROLL_TOP],
  ...extra
})

export const SCENARIOS = [
  // P1426-P1429, P1431: the page with the updater idle (Check for updates).
  state('ab-idle', status({ kind: 'idle' })),
  // P1431: a check under way (Checking…, disabled).
  state('ab-checking', status({ kind: 'checking' })),
  // P1431: an update downloading (the progress bar).
  state('ab-downloading', status({ kind: 'downloading', version: '0.99.0', percent: 42 })),
  // P1431: an update downloaded (Restart & install).
  state('ab-downloaded', status({ kind: 'downloaded', version: '0.99.0' })),
  // P1430: a failed check: the calm alert with Try again.
  state('ab-error', status({ kind: 'error', message: 'Could not reach the update server.' })),
  // P1430: neither videorc.app nor videorc.com can be reached: Try again and the GitHub download.
  state('ab-unreachable', status({ kind: 'unreachable' })),
  // P1431: a build that doesn't update itself: the row's external link.
  state('ab-unsupported', status({ kind: 'unsupported' })),
  // P1557: a Windows build with no update published for it: the account page link.
  state('ab-feed-unpublished', status({ kind: 'unsupported', reason: 'windows-feed-unpublished' })),
  // P1429: What's new… opens the changelog dialog.
  state('ab-whats-new', [
    ...status({ kind: 'idle' }),
    { click: { name: "What's new…", role: 'button' }, wait: 600 },
    { check: { has: [{ role: 'button', label: 'Continue' }], timeoutMs: 4000 } }
  ])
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
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

const IDLE = ['ab-idle']

export const ROWS = [
  text('P1426', 'Section "Support"', IDLE, '^Support$', 'heading'),
  text('P1426', '"Support bundle"', IDLE, '^Support bundle$', 'group'),
  control('P1426', '"Open Health"', IDLE, '^Open Health$', 'button'),
  text('P1427', 'The list "Links"', IDLE, '^Links$'),
  control('P1427', '"Website"', IDLE, '^Website', 'button'),
  control('P1427', '"Privacy policy"', IDLE, '^Privacy policy', 'button'),
  control('P1427', '"Terms of service"', IDLE, '^Terms of service', 'button'),
  control('P1427', '"Source code and licenses"', IDLE, '^Source code and licenses', 'button'),
  text('P1428', 'Section "About & updates"', IDLE, '^About & updates$', 'heading'),
  text('P1428', 'The version', IDLE, '^\\d+\\.\\d+\\.\\d+'),
  text('P1428', 'The release track', IDLE, '(Alpha|Beta|Development|Dev|Stable)'),
  control('P1429', '"What\'s new…"', IDLE, "^What's new…$", 'button'),
  text('P1429', 'Its dialog', ['ab-whats-new'], "^What's new in Videorc ", 'dialog'),
  control('P1429', 'Its "Continue"', ['ab-whats-new'], '^Continue$', 'button'),
  text('P1430', 'The update alert', ['ab-error'], '.', 'status'),
  control('P1430', '"Try again"', ['ab-error'], '^Try again$', 'button'),
  text('P1431', '"Updates"', IDLE, '^Updates$', 'group'),
  control('P1431', '"Check for updates"', IDLE, '^Check for updates$', 'button'),
  control('P1431', '"Checking…"', ['ab-checking'], '^Checking…$', 'button', { disabled: true }),
  text('P1431', 'The download', ['ab-downloading'], '^Update download$'),
  control('P1431', '"Restart & install"', ['ab-downloaded'], '^Restart & install', 'button'),
  control('P1431', 'The external link', ['ab-unsupported'], '^Open downloads page$', 'button'),
  text(
    'P1557',
    'No Windows update published',
    ['ab-feed-unpublished'],
    '^No Windows update is published yet\\.'
  ),
  control('P1557', '"Open account page"', ['ab-feed-unpublished'], '^Open account page$', 'button')
]
