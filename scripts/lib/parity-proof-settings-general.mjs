// Windows parity proof of Settings → General (P1378-P1380, P1382, P1384-P1388, P1390-P1397, #2786).
//
// Fake data only: a save that fails is a refused `liveChat.emotes.set` or `usageStats.set` (mitm), so no setting
// changes; the OBS dialog's found / not found / error states are the debug `shell-dialogs-parity-seed`, and its
// looking state holds `obs.discover` (mitm), so the real OBS config on this PC is never read. Import setup and Run
// setup again are never pressed.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area settings-general \
//     --scenarios scripts/lib/parity-proof-settings-general.mjs --rows scripts/lib/parity-proof-settings-general.mjs

const GENERAL = { tab: 'settings', subTab: 'general' }
const HEALTH = { tab: 'diagnostics' }

const FOCUS = { key: 'Tab', wait: 300 }
const ESC = { key: 'Escape', wait: 300 }
const STATE = (fields) => ({ check: { cmd: ['main-window-state'], fields } })
const TREE = (wants) => ({ check: wants })
const fail = (message) => ({ ok: false, error: { code: 'proof', message } })

const OBS_SEED = (mode) => ({
  cmd: ['shell-dialogs-parity-seed', { reset: true, obsImport: mode }],
  wait: 600
})
const OBS_RESET = [
  ESC,
  { cmd: ['shell-dialogs-parity-seed', { obsImport: null }], optional: true, wait: 300 }
]

export const SCENARIOS = [
  // P1378: Ctrl+, opens Settings.
  {
    id: 'gen-key',
    open: HEALTH,
    steps: [FOCUS, { key: ',', mods: ['Meta'], wait: 900 }, STATE({ page: /Settings/ })]
  },
  // P1379-P1380, P1382, P1384-P1385, P1387-P1388, P1390-P1391, P1395, P1397: the page as it opens.
  { id: 'gen-open', open: GENERAL, steps: [] },
  // P1386: the emote setting can't be saved.
  {
    id: 'gen-chat-error',
    open: GENERAL,
    steps: [
      { mitm: { 'liveChat.emotes.set': fail('Proof: not saved.') }, wait: 200 },
      { click: { name: 'Show 7TV emotes in chat', role: 'switch' } },
      TREE({ has: ["Couldn't save the chat settings. Try again."], timeoutMs: 6000 })
    ],
    close: [{ mitmClear: true, wait: 200 }],
    finally: [{ mitmClear: true }]
  },
  // P1396: the usage stats setting can't be saved.
  {
    id: 'gen-usage-error',
    open: GENERAL,
    steps: [
      // The proof profile turns usage stats off by its environment, which disables the switch: the page reads them
      // as allowed (the page asks on open), and their save is refused.
      {
        mitm: {
          'usageStats.get': { patch: { envDisabled: false } },
          'usageStats.set': fail('Proof: not saved.')
        },
        wait: 200
      },
      { cmd: ['open-tab', HEALTH], wait: 600 },
      { cmd: ['open-tab', GENERAL], wait: 1200 },
      { click: { name: 'Share anonymous usage stats', role: 'switch' } },
      TREE({ has: ["Couldn't save the privacy settings. Try again."], timeoutMs: 6000 })
    ],
    close: [{ mitmClear: true, wait: 200 }],
    finally: [{ mitmClear: true }]
  },
  // P1392, P1394: the OBS dialog with a collection and a profile found.
  {
    id: 'obs-found',
    open: GENERAL,
    steps: [OBS_SEED('found')],
    close: OBS_RESET,
    finally: OBS_RESET
  },
  // P1393: not found, an error, and looking.
  {
    id: 'obs-not-found',
    open: GENERAL,
    steps: [OBS_SEED('not-found')],
    close: OBS_RESET,
    finally: OBS_RESET
  },
  {
    id: 'obs-error',
    open: GENERAL,
    steps: [OBS_SEED('error')],
    close: OBS_RESET,
    finally: OBS_RESET
  },
  {
    id: 'obs-looking',
    open: GENERAL,
    steps: [
      { mitm: { 'obs.discover': { delayMs: 60000 } }, wait: 200 },
      { click: { name: 'Import from OBS…' } },
      TREE({ has: ['Looking for OBS Studio…'] })
    ],
    close: [...OBS_RESET, { mitmClear: true, wait: 200 }],
    finally: [{ mitmClear: true }]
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
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role
})
const OPEN = ['gen-open']

export const ROWS = [
  text('P1378', 'Ctrl+, opens Settings', ['gen-key'], '^Settings$', 'heading'),
  ...['General', 'Permissions', 'Shortcuts', 'Remote', 'About'].map((tab) =>
    control('P1379', `Tab "${tab}"`, OPEN, `^${tab}$`, 'tab')
  ),
  text('P1380', 'Section "Appearance"', OPEN, '^Appearance$', 'heading'),
  ...['Light', 'Dark', 'System'].map((choice) =>
    control('P1380', `Theme "${choice}"`, OPEN, `^${choice}$`, 'tab')
  ),
  control(
    'P1382',
    '"Animate scene changes" → Scene',
    OPEN,
    '^Animate scene changes, Scene$',
    'button'
  ),
  control('P1384', '"Show 7TV emotes in chat"', OPEN, '^Show 7TV emotes in chat$', 'switch'),
  control('P1385', '"GIFs in Twitch chat"', OPEN, '^GIFs in Twitch chat$', 'combo-box'),
  text(
    'P1386',
    'Emote error alert',
    ['gen-chat-error'],
    "^Couldn't save the chat settings\\. Try again\\.$"
  ),
  control('P1387', '"Chat in Studio"', OPEN, '^Chat in Studio$', 'switch'),
  control(
    'P1388',
    '"Open Stream Manager when you go live"',
    OPEN,
    '^Open Stream Manager when you go live$',
    'switch'
  ),
  control('P1390', '"Run setup again…"', OPEN, '^Run setup again…$', 'button'),
  control('P1391', '"Import from OBS…"', OPEN, '^Import from OBS…$', 'button'),
  text('P1392', 'Dialog "Import from OBS"', ['obs-found'], '^Import from OBS$', 'dialog'),
  control('P1392', '"Scene collection"', ['obs-found'], '^Scene collection$', 'combo-box'),
  control('P1392', '"Profile"', ['obs-found'], '^Profile$', 'combo-box'),
  text('P1393', 'Error alert', ['obs-error'], "^Couldn't look for OBS Studio\\.", 'alert'),
  control('P1393', '"Try again"', ['obs-error'], '^Try again$', 'button'),
  text('P1393', 'Not found', ['obs-not-found'], '^No OBS Studio installation'),
  text('P1393', 'Looking', ['obs-looking'], '^Looking for OBS Studio…$'),
  control('P1394', '"Cancel"', ['obs-found'], '^Cancel$', 'button'),
  control('P1394', '"Import setup"', ['obs-found'], '^Import setup$', 'button'),
  control(
    'P1395',
    '"Share anonymous usage stats"',
    ['gen-usage-error'],
    '^Share anonymous usage stats$',
    'switch'
  ),
  text(
    'P1396',
    'Usage stats error alert',
    ['gen-usage-error'],
    "^Couldn't save the privacy settings\\. Try again\\.$"
  ),
  ...[
    'Account and Premium, Sign in',
    'Sidekick, chat posting and Clean cut, Sidekick',
    'Your avatar, its look and greetings, Avatar',
    'Recording quality and files, Output',
    'Destinations and stream details, Destinations',
    'Checks and the support bundle, Health'
  ].map((name) => control('P1397', `Elsewhere "${name}"`, OPEN, `^${name}$`, 'button'))
]
