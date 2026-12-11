// Windows parity proof for the Stream Manager window's remaining lines (docs/gpui/parity.md P940, P942, P943, P964,
// P1001): its header, the Wide / Medium / Narrow layouts, the history bar with Back to live, the filtered-empty chat
// and Sidekick's empty pane.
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

const state = (id, steps, windowSteps = []) => ({
  id,
  open: STUDIO_TAB,
  window: SM,
  steps,
  windowSteps,
  close: [],
  finally: CLEAR_ALL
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
  )
]
