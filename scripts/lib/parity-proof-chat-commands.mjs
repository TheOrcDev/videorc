// Windows parity proof for Destinations → Chat commands (docs/gpui/parity.md P797-P807): the offline alert, the
// "Answer !commands" switch, a command's row, its switch and its ⋯ menu, the empty state, the failed read with Try
// again, the loading line, Add command…, the Delete question, and the Stream Manager's "Chat commands…" bringing the
// section into view.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area chat-commands \
//     --scenarios scripts/lib/parity-proof-chat-commands.mjs \
//     --rows scripts/lib/parity-proof-chat-commands.mjs
//
// Fake data only. The launch's `chatCommands.list` is refused by the backend proxy (`--mitm`), so the section opens on
// its failed read; Try again then reads a held list, so "Loading…" stays up for a while. Every list after that is a
// pushed `chatCommands.changed` (two made-up commands, or none). Offline is the debug `studio-destinations-parity-seed`
// flag. No switch is flipped, nothing is saved or deleted (the editor and the Delete question are closed with Cancel),
// no chat is posted to and nothing goes live.

export const LAUNCH = {
  initOverrides: {
    'chatCommands.list': { ok: false, error: { code: 'io', message: 'Proof: the store refused.' } }
  }
}

const DESTINATIONS = { tab: 'streaming' }
const command = (id, name, description, reply, enabled = true) => ({
  id,
  name,
  description,
  reply,
  enabled,
  createdAt: '2026-12-01T10:00:00Z',
  updatedAt: '2026-12-01T10:00:00Z'
})
const LIST = {
  commands: [
    command('cmd-discord', 'discord', 'Our Discord server', 'Join us at discord.gg/example'),
    command('cmd-go', 'go', "Why I'm learning Go", 'Because the compiler is fast.', false)
  ],
  listEnabled: true
}
const changed = (state) => ({ event: 'chatCommands.changed', payload: state, wait: 1200 })
const SHOW_LIST = changed(LIST)
const OFFLINE = (offline) => ({
  cmd: ['studio-destinations-parity-seed', { chatCommandsOffline: offline }],
  wait: 900
})
const CANCEL = { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 700 }
const ESC = { key: 'Escape', wait: 400 }
const MENU = { click: { name: 'Actions for !discord', role: 'button' }, wait: 800 }

const WIDE_BOUNDS = { x: 80, y: 80, width: 1120, height: 720 }
const OPEN_SM = [
  { cmd: ['comments-window-open'], wait: 800 },
  { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], optional: true, wait: 600 }
]
const CLOSE_SM = { cmd: ['comments-window-close'], wait: 400 }

const state = (id, steps, close = [], fin = [], extra = {}) => ({
  id,
  open: DESTINATIONS,
  steps,
  close,
  finally: fin,
  ...extra
})

export const SCENARIOS = [
  // P803: the launch's read failed.
  state('cc-error', []),
  // P804: Try again reads a list the proxy holds for 2 minutes, long enough for every look (the later looks find the
  // line still up and don't press again). The held list arrives after a later state's pushed list, so it is dropped.
  state(
    'cc-loading',
    [
      {
        mitm: { 'chatCommands.list': { ok: true, payload: LIST, delayMs: 120000 } },
        unless: 'Loading chat commands…',
        wait: 100
      },
      {
        click: { name: 'Try again', role: 'button' },
        unless: 'Loading chat commands…',
        wait: 1200
      }
    ],
    [{ mitmClear: true, wait: 100 }],
    [{ mitmClear: true, wait: 100 }]
  ),
  // P798-P801, P805: two commands, one switched off.
  state('cc-list', [SHOW_LIST]),
  // P801: a row's ⋯ menu.
  state('cc-menu', [SHOW_LIST, MENU], [ESC], [ESC], { menuWalk: 3 }),
  // P806: Delete asks first.
  state(
    'cc-delete',
    [SHOW_LIST, MENU, { click: { name: 'Delete', role: 'menu-item' }, wait: 900 }],
    [CANCEL],
    [CANCEL, ESC]
  ),
  // P799: the row opens its editor.
  state(
    'cc-editor',
    [SHOW_LIST, { click: { name: '!discord', role: 'button' }, wait: 900 }],
    [CANCEL],
    [CANCEL, ESC]
  ),
  // P802: no commands yet.
  state('cc-empty', [changed({ commands: [], listEnabled: true })], [SHOW_LIST], [SHOW_LIST]),
  // P797: Videorc reconnecting, so nothing in the section acts.
  state('cc-offline', [SHOW_LIST, OFFLINE(true)], [OFFLINE(false)], [OFFLINE(false)]),
  // P807: the Stream Manager's "Chat commands…" brings the main window to the section, which takes focus.
  {
    id: 'cc-reveal',
    window: 'stream-manager',
    steps: [SHOW_LIST, ...OPEN_SM],
    windowSteps: [
      { click: { name: 'Chat commands…', role: 'button' }, wait: 1500 },
      {
        check: {
          window: 'main',
          has: [{ role: 'group', label: 'Chat commands' }, 'Answer !commands'],
          timeoutMs: 6000
        }
      }
    ],
    close: [CLOSE_SM],
    finally: [CLOSE_SM]
  }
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
const LISTS = ['cc-list']

export const ROWS = [
  text(
    'P797',
    'Offline alert',
    ['cc-offline'],
    '^Videorc is reconnecting\\. These controls come back in a moment\\.$'
  ),
  text('P797', '"Add command…" off while offline', ['cc-offline'], '^Add command…$', 'button', {
    disabled: true
  }),
  control('P798', '"Answer !commands" switch', LISTS, '^Answer !commands$', 'switch'),
  control('P799', 'Row "!discord"', LISTS, '^!discord$', 'button'),
  text('P799', 'The row opens "Edit !discord"', ['cc-editor'], '^Edit !discord$'),
  control('P800', '"Answer !discord" switch', LISTS, '^Answer !discord$', 'switch'),
  control('P800', '"Answer !go" switch (off)', LISTS, '^Answer !go$', 'switch'),
  control('P801', '⋯ "Actions for !discord"', LISTS, '^Actions for !discord$', 'button'),
  control('P801', 'Menu "Edit…"', ['cc-menu'], '^Edit…$', 'menu-item'),
  control('P801', 'Menu "Delete"', ['cc-menu'], '^Delete$', 'menu-item'),
  text('P802', '"No commands yet."', ['cc-empty'], '^No commands yet\\.$'),
  text(
    'P803',
    '"Couldn\'t read your chat commands."',
    ['cc-error'],
    "^Couldn't read your chat commands\\.$"
  ),
  control('P803', '"Try again"', ['cc-error'], '^Try again$', 'button'),
  text('P804', '"Loading chat commands…"', ['cc-loading'], '^Loading chat commands…$'),
  control('P805', '"Add command…"', LISTS, '^Add command…$', 'button'),
  text('P806', 'Dialog "Delete !discord?"', ['cc-delete'], '^Delete !discord\\?$'),
  control('P806', '"Delete command"', ['cc-delete'], '^Delete command$', 'button'),
  control(
    'P807',
    '"Chat commands…" in the Stream Manager',
    ['cc-reveal'],
    '^Chat commands…$',
    'button'
  )
]
