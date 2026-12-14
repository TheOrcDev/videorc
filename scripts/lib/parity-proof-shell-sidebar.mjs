// Parity proof scenarios and rows for the shell's sidebar (P001-P023, the lines not proved yet on Windows): its zones
// and their labels, each page row and its page key, Guests while a room is open, Search, the update chip's states and
// what it opens, the theme toggle, and the Health page reached from ⌘K.
//
//   pnpm proof:parity --mitm --build <dir> --area shell-sidebar \
//     --scenarios scripts/lib/parity-proof-shell-sidebar.mjs \
//     --rows scripts/lib/parity-proof-shell-sidebar.mjs --out <records dir>
//
// The update chip's states are the debug `os-integration-parity-seed`'s (`updaterStatus`; nothing downloads or
// installs, and "Restart to update" is never pressed); "Update after stop" adds its fake live session
// (`liveSessionStopTest`: nothing streams). Guests shows while the debug `gallery-seed-show-stage` holds a synthetic
// room open (no LiveKit, no network). The theme toggle is never pressed.

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 400 }
const click = (name, role = 'button', wait = 1200) => ({ click: { name, role }, wait })
// With nothing focused the shell's keys don't arrive: Tab first (see the Preview stage section in parity.md).
const KEY = (key, mods = ['cmd']) => [
  { key: 'Tab', wait: 300 },
  { key, mods, wait: 1500 }
]
const OS = (params) => ({ cmd: ['os-integration-parity-seed', params], wait: 900 })
// The updater's states live in the second OS seed (`os-integration-2-parity-seed`).
const OS2 = (params) => ({ cmd: ['os-integration-2-parity-seed', params], wait: 900 })
const UPDATE = (kind, extra = {}) =>
  OS2({ interceptUrls: true, updaterStatus: { kind, version: '9.9.9', ...extra } })
const UNSEED_OS = [OS({ clear: true }), OS2({ clear: true })]
const ROOM = { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 2000 }
const UNROOM = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 800 }
const HOLD = (held) => ({ cmd: ['ui-modifiers', { held }], wait: 600 })
const SEARCH = (text) => [...text].map((char) => ({ key: char === ' ' ? 'Space' : char, wait: 40 }))
const state = (id, steps, close = [], fin = [], open = STUDIO) => ({
  id,
  open,
  steps,
  close,
  finally: fin
})
// A page key from the Studio, and the page's heading.
const pageKey = (id, key, mods) => state(id, KEY(key, mods))

export const SCENARIOS = [
  // P001, P002, P005-P009, P011-P016, P019, P022: the sidebar from the Studio.
  state('sb-top', []),
  // P005-P009, P011-P016, P018: each page key opens its page.
  pageKey('sb-key-sources', '2'),
  pageKey('sb-key-scene', '3'),
  pageKey('sb-key-captions', '4'),
  pageKey('sb-key-output', '5'),
  pageKey('sb-key-destinations', '6'),
  pageKey('sb-key-avatar', '7'),
  pageKey('sb-key-sidekick', '8'),
  pageKey('sb-key-images', 'g', ['cmd', 'shift']),
  pageKey('sb-key-sounds', 's', ['cmd', 'shift']),
  pageKey('sb-key-library', '0'),
  pageKey('sb-key-settings', ','),
  // P010-P012: a room is open, so Guests shows and takes ⌘7.
  state('sb-guests', [ROOM], [], [UNROOM]),
  state('sb-guests-key', [ROOM, ...KEY('7')], [], [UNROOM]),
  // P019: Search opens the palette.
  state('sb-search', [click('Search', 'button', 1200)], [ESC], [ESC]),
  // P021: the update chip's four states, and Update available opening Settings → About.
  state('sb-update-available', [UPDATE('available')], [], UNSEED_OS),
  state('sb-update-downloading', [UPDATE('downloading', { percent: 42 })], [], UNSEED_OS),
  state('sb-update-downloaded', [UPDATE('downloaded')], [], UNSEED_OS),
  state(
    'sb-update-after-stop',
    [OS({ liveSessionStopTest: true }), UPDATE('downloaded')],
    [],
    UNSEED_OS
  ),
  state(
    'sb-update-opens',
    [UPDATE('available'), click('Update available', 'button', 1800)],
    [],
    UNSEED_OS
  ),
  // P017: Ctrl held on its own (the debug `ui-modifiers`) fades the rows' key chips in; the shot is compared with
  // sb-top's, where they are clear. Let go in close and finally.
  state('sb-ctrl-held', [{ key: 'Tab', wait: 300 }, HOLD(['control'])], [HOLD([])], [HOLD([])]),
  // P023: Health has no row; ⌘K reaches it.
  state('sb-health', [...KEY('k'), ...SEARCH('Health'), { key: 'Enter', wait: 1800 }], [], [ESC])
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
const TOP = ['sb-top']
const page = (row, name, state, heading = name) => [
  control(row, `Row "${name}"`, TOP, `^${name}$`, 'button'),
  text(row, `Key opens "${heading}"`, [state], `^${heading}$`, 'heading')
]

export const ROWS = [
  control('P001', 'Studio slab', TOP, '^Studio$', 'button'),
  control('P001', 'Library at the foot', TOP, '^Library$', 'button'),
  text('P002', 'Zone "Setup"', TOP, '^Setup$'),
  text('P002', 'Zone "Livestream"', TOP, '^Livestream$'),
  text('P002', 'Zone "Assets"', TOP, '^Assets$'),
  ...page('P005', 'Sources', 'sb-key-sources'),
  ...page('P006', 'Scene', 'sb-key-scene'),
  ...page('P007', 'Captions', 'sb-key-captions'),
  ...page('P008', 'Output', 'sb-key-output'),
  ...page('P009', 'Destinations', 'sb-key-destinations'),
  control('P010', 'Row "Guests"', ['sb-guests'], '^Guests$', 'button'),
  text('P010', 'Ctrl+7 opens "Guests"', ['sb-guests-key'], '^Guests$', 'heading'),
  ...page('P011', 'Avatar', 'sb-key-avatar'),
  text('P011', 'Ctrl+8 with Guests', ['sb-guests'], '^Ctrl\\+8$'),
  ...page('P012', 'Sidekick', 'sb-key-sidekick'),
  text('P012', 'Ctrl+9 with Guests', ['sb-guests'], '^Ctrl\\+9$'),
  ...page('P013', 'Images', 'sb-key-images'),
  ...page('P014', 'Sounds', 'sb-key-sounds'),
  ...page('P015', 'Library', 'sb-key-library'),
  ...page('P016', 'Settings', 'sb-key-settings'),
  text('P017', 'A chip while Ctrl is held', ['sb-ctrl-held'], '^Ctrl\\+2$'),
  text('P018', 'Ctrl+2 routes to Sources', ['sb-key-sources'], '^Sources$', 'heading'),
  control('P019', '"Search"', TOP, '^Search$', 'button'),
  text('P019', 'The palette opens', ['sb-search'], '.', 'dialog'),
  control('P021', '"Update available"', ['sb-update-available'], '^Update available$', 'button'),
  control('P021', '"Downloading… 42%"', ['sb-update-downloading'], '^Downloading… 42%$', 'button'),
  control('P021', '"Restart to update"', ['sb-update-downloaded'], '^Restart to update$', 'button'),
  control('P021', '"Update after stop"', ['sb-update-after-stop'], '^Update after stop$', 'button'),
  text('P021', 'Opens Settings → About', ['sb-update-opens'], '^About & updates$', 'heading'),
  control('P022', '"Toggle color theme"', TOP, '^Toggle color theme$', 'button'),
  text('P023', '⌘K opens Health', ['sb-health'], '^Health$', 'heading')
]
