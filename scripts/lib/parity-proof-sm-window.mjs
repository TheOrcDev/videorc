// Windows parity proof for the Stream Manager window's remaining lines (docs/gpui/parity.md P940, P942, P943, P955,
// P964, P968, P969, P970, P1001): its header, the Wide / Medium / Narrow layouts, the history bar with Back to live,
// the filtered-empty chat, Sidekick's empty pane, Ctrl+F / Ctrl+L / Ctrl+J, the person menu, Mark as bot's Undo and
// the jump chip.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sm-window \
//     --scenarios scripts/lib/parity-proof-sm-window.mjs --rows scripts/lib/parity-proof-sm-window.mjs
//
// Fake data only, through the debug seams `studio-stream-manager-parity-seed`, `studio-cohost-parity-seed` and
// `comments-window-push-snapshot`, all cleared after; nothing streams and nothing is sent to a chat.

const STUDIO_TAB = { tab: 'studio' }
const SM = 'stream-manager'

const bounds = (width) => ({ x: 80, y: 80, width, height: 720 })
const OPEN = (width) => [
  { cmd: ['comments-window-open'], wait: 700 },
  { cmd: ['comments-window-set-bounds', bounds(width)], wait: 500 },
  { cmd: ['raise-window', { role: SM, level: 'floating', focus: false }], wait: 250 }
]
const CLEAR_ALL = [
  { cmd: ['studio-cohost-parity-seed', { clear: true }], optional: true, wait: 250 },
  { cmd: ['studio-stream-manager-parity-seed', { clear: true }], optional: true, wait: 250 },
  { cmd: ['comments-window-close'], optional: true, wait: 350 }
]

const SESSION = 'sm-window-proof-1'
const PROVIDERS = [
  {
    id: 'twitch:main',
    platform: 'twitch',
    targetId: 'twitch-1',
    accountLabel: 'orcdev',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  }
]
const MESSAGES = [
  {
    id: 'm-1',
    platform: 'twitch',
    sessionId: SESSION,
    authorId: 'u-ada',
    authorName: 'Ada',
    messageText: 'How does the new filter bar handle links?',
    eventType: 'message',
    receivedAt: '2026-11-30T10:01:00Z'
  },
  {
    id: 'm-2',
    platform: 'twitch',
    sessionId: SESSION,
    authorId: 'u-bo',
    authorName: 'Bo',
    messageText: 'Loving the polish!',
    eventType: 'message',
    receivedAt: '2026-11-30T10:02:00Z'
  }
]
const LIVE = {
  clipAvailable: false,
  dashboard: { session: 'live', startedAt: '2026-11-30T10:00:00Z', alerts: [] },
  chat: {
    sessionId: SESSION,
    providers: PROVIDERS,
    messages: MESSAGES,
    updatedAt: '2026-11-30T10:03:00Z'
  },
  commandFailures: []
}
const SEED_LIVE = { cmd: ['studio-stream-manager-parity-seed', LIVE], wait: 600 }
const X_MESSAGE = {
  id: 'm-x',
  platform: 'x',
  sessionId: SESSION,
  authorId: 'u-cy',
  authorName: 'Cy',
  messageText: 'Watching from X',
  eventType: 'message',
  receivedAt: '2026-11-30T10:02:30Z'
}
const SEED_LIVE_X = {
  cmd: [
    'studio-stream-manager-parity-seed',
    { ...LIVE, chat: { ...LIVE.chat, messages: [...MESSAGES, X_MESSAGE] } }
  ],
  wait: 600
}
// Enough chat to scroll: 40 messages. The chip's counted words ("12 new", "New chat") are `chat::view::jump_chip`'s
// tests: the parity seed replaces the whole chat, which resets the count.
const many = (count) =>
  Array.from({ length: count }, (_, i) => ({
    id: `many-${i}`,
    platform: 'twitch',
    sessionId: SESSION,
    authorId: `u-${i % 5}`,
    authorName: ['Ada', 'Bo', 'Cy', 'Dee', 'Eli'][i % 5],
    messageText: `Message number ${i + 1} about the stream`,
    eventType: 'message',
    receivedAt: new Date(Date.UTC(2026, 10, 30, 10, 0, i * 5)).toISOString()
  }))
const SEED_MANY = (count) => ({
  cmd: [
    'studio-stream-manager-parity-seed',
    { ...LIVE, chat: { ...LIVE.chat, messages: many(count) } }
  ],
  wait: 600
})
const SCROLL_UP = { scroll: { label: 'Chat messages', role: 'list', dy: -2000 }, wait: 500 }
const JUMP = (state) => `Chat paused: ${state}. Jump to the newest`
// A right-click on a row's name line opens the person menu (raw `ui-click` with `button: 'right'`).
const PERSON_MENU = (label) => [
  { click: { gpui: { label, role: 'button', button: 'right' } }, wait: 500 }
]
// The person menu is walked with arrows, not Tab.
const MENU_WALK = { menuWalk: 4 }
const ADA_ROW = 'Ada on Twitch: How does the new filter bar handle links?'
// Mark as bot answered by the proxy, so no community record is written.
const COMMUNITY_FAKE = {
  mitm: {
    'cohost.community.person': { ok: true, payload: { id: 'person-ada' } },
    'cohost.community.update': { ok: true, payload: {} }
  }
}
const COHOST_EMPTY = {
  cmd: [
    'studio-cohost-parity-seed',
    {
      premium: true,
      onAir: false,
      aiConsent: true,
      state: {
        enabled: true,
        status: 'idle',
        questions: [],
        flags: [],
        alerts: [],
        promises: [],
        sayHi: [],
        welcomeBack: [],
        recentlyResolved: [],
        utterances: []
      }
    }
  ],
  wait: 450
}
const HISTORY = {
  cmd: [
    'comments-window-push-snapshot',
    {
      mode: {
        kind: 'history',
        sessionId: 'hist-42',
        title: 'Rust Stream #42',
        startedAt: '2026-11-28T19:00:00Z'
      },
      snapshot: {
        sessionId: 'hist-42',
        providers: [],
        messages: [{ ...MESSAGES[0], sessionId: 'hist-42' }],
        unreadCount: 0,
        updatedAt: '2026-11-28T20:00:00Z'
      }
    }
  ],
  wait: 600
}

const state = (id, steps, windowSteps = [], extra = {}) => ({
  id,
  open: STUDIO_TAB,
  window: SM,
  steps,
  windowSteps,
  close: [],
  finally: CLEAR_ALL,
  ...extra
})
const check = (spec) => ({ check: { timeoutMs: 4000, ...spec } })

export const SCENARIOS = [
  // P940, P942: Wide (1120 px), live: the chat beside Activity / Sidekick, every toolbar label.
  state(
    'smw-wide',
    [...OPEN(1120), SEED_LIVE],
    [
      check({
        has: [{ role: 'toolbar', label: 'Chat filters' }],
        lacks: [{ role: 'tab', label: 'Chat' }]
      })
    ]
  ),
  // P942: Medium (720 px): one pane with Chat / Activity / Sidekick tabs; labels hide under 800 (Chat commands…).
  state(
    'smw-medium',
    [...OPEN(720), SEED_LIVE],
    [
      check({
        has: [{ role: 'tab', label: 'Chat' }],
        lacks: [{ role: 'button', label: 'Chat commands…' }]
      })
    ]
  ),
  // P942: Narrow (520 px): the filters fold into one button, the toolbar into "More Stream Manager actions".
  state(
    'smw-narrow',
    [...OPEN(520), SEED_LIVE],
    [check({ has: [{ role: 'button', label: 'More Stream Manager actions' }] })]
  ),
  // P943: a past session's chat: the history bar with Back to live.
  state('smw-history', [...OPEN(1120), HISTORY]),
  // P964: a search that matches nothing.
  state(
    'smw-filtered-empty',
    [...OPEN(1120), SEED_LIVE],
    [{ type: { selector: { label: 'Search chat', role: 'text-input' }, text: 'zzqx' }, wait: 800 }]
  ),
  // P1001: Sidekick's pane with nothing to show, off air.
  state(
    'smw-sidekick-empty',
    [...OPEN(1120), COHOST_EMPTY],
    [{ click: { name: 'Sidekick', role: 'tab' }, wait: 600 }]
  ),
  // P955: Ctrl+F searches chat, Ctrl+L writes in chat (Wide), Ctrl+J brings Sidekick forward (Medium, one pane).
  state(
    'smw-key-search',
    [...OPEN(1120), SEED_LIVE],
    [{ key: 'f', mods: ['cmd'], wait: 600 }, check({ focused: 'text-input Search chat' })]
  ),
  state(
    'smw-key-write',
    [...OPEN(1120), SEED_LIVE],
    [
      { key: 'l', mods: ['cmd'], wait: 600 },
      check({ focused: 'text-input Message or local command' })
    ]
  ),
  // P968: the person menu on a Twitch row, and on an X row where "Same person as…" is off.
  state(
    'smw-person-menu',
    [...OPEN(1120), SEED_LIVE],
    [...PERSON_MENU(ADA_ROW), check({ has: [{ role: 'menu-item', label: 'About Ada' }] })]
  ),
  state(
    'smw-person-menu-x',
    [...OPEN(1120), SEED_LIVE_X],
    [
      ...PERSON_MENU('Cy on X: Watching from X'),
      check({ has: [{ role: 'menu-item', label: 'About Cy' }] })
    ],
    MENU_WALK
  ),
  // P969: Mark as bot, then its toast with Undo.
  {
    ...state(
      'smw-mark-bot',
      [...OPEN(1120), SEED_LIVE, COMMUNITY_FAKE],
      [
        ...PERSON_MENU(ADA_ROW),
        { click: { name: 'Mark as bot', role: 'menu-item' }, wait: 800 },
        check({ has: [{ role: 'button', label: 'Undo' }] })
      ]
    ),
    finally: [{ mitmClear: true }, ...CLEAR_ALL]
  },
  // P970: the jump chip, reading back ("Latest").
  state(
    'smw-jump-latest',
    [...OPEN(1120), SEED_MANY(40)],
    [SCROLL_UP, check({ has: [{ role: 'button', label: JUMP('reading back') }] })]
  ),
  state(
    'smw-key-sidekick',
    [...OPEN(720), COHOST_EMPTY],
    [
      { key: 'j', mods: ['cmd'], wait: 600 },
      check({
        has: [
          {
            role: 'label',
            label: "Sidekick reads chat during a live stream: questions, flags and the room's mood."
          }
        ]
      })
    ]
  )
]

const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})
const menuItem = (row, title, states, label) => ({
  row,
  title,
  kind: 'menu-item',
  states,
  label,
  role: 'menu-item'
})
const control = (row, title, states, label, role) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})

export const ROWS = [
  text('P940', 'Header "Stream Manager"', ['smw-wide'], '^Stream Manager$', 'heading'),
  text('P942', "Wide: the chat's filter bar", ['smw-wide'], '^Chat filters$', 'toolbar'),
  control('P942', 'Wide: Activity beside the chat', ['smw-wide'], '^Activity$', 'tab'),
  control('P942', 'Medium: the Chat tab', ['smw-medium'], '^Chat$', 'tab'),
  control('P942', 'Narrow: the folded filters', ['smw-narrow'], '^Chat filters$', 'button'),
  control(
    'P942',
    'Narrow: the folded toolbar',
    ['smw-narrow'],
    '^More Stream Manager actions$',
    'button'
  ),
  control('P943', '"Back to live"', ['smw-history'], '^Back to live$', 'button'),
  text('P943', 'The history bar', ['smw-history'], '^History$', 'status'),
  text('P943', "The past session's day", ['smw-history'], '^Session: Nov \\d+$', 'image'),
  text(
    'P964',
    '"No messages match these filters."',
    ['smw-filtered-empty'],
    '^No messages match these filters\\.$'
  ),
  text(
    'P1001',
    "Sidekick's empty pane",
    ['smw-sidekick-empty'],
    '^Sidekick reads chat during a live stream'
  ),
  menuItem('P968', '"About Ada"', ['smw-person-menu'], '^About Ada$'),
  menuItem('P968', '"Same person as…"', ['smw-person-menu'], '^Same person as…$'),
  menuItem('P968', '"Mark as bot"', ['smw-person-menu'], '^Mark as bot$'),
  // Off on X (no arrow stop), so judged as present and disabled.
  {
    ...text(
      'P968',
      'X: "Same person as…" is off',
      ['smw-person-menu-x'],
      '^Same person as…$',
      'menu-item'
    ),
    disabled: true
  },
  text('P969', 'The toast', ['smw-mark-bot'], '^Ada is marked as a bot$'),
  control('P969', '"Undo"', ['smw-mark-bot'], '^Undo$', 'button'),
  control(
    'P970',
    '"Latest"',
    ['smw-jump-latest'],
    '^Chat paused: reading back\\. Jump to the newest$',
    'button'
  ),
  text('P955', 'Ctrl+F: search chat', ['smw-key-search'], '^Search chat$', 'text-input'),
  text(
    'P955',
    'Ctrl+L: write in chat',
    ['smw-key-write'],
    '^Message or local command$',
    'text-input'
  ),
  text(
    'P955',
    'Ctrl+J: Sidekick comes forward',
    ['smw-key-sidekick'],
    '^Sidekick reads chat during a live stream'
  )
]
