// Visual + AccessKit parity proof scenarios and rows for the final 17 Stream
// Manager rows:
// - Cross-pane hooks: P945 (History chip), P985 (Activity Narrow Filters menu),
//   P988 (Activity Thank in chat -> Chat composer prefill)
// - Chat Filters & Chrome: P957-P965, P970
// - Chat Rows, Keys, Overflow & Person Menu: P966-P969
//
// Uses strictly debug-only allowlisted seams (`studio-stream-manager-parity-seed`,
// `studio-cohost-parity-seed`, `comments-window-push-snapshot`) with zero cloud spend.

const STUDIO_TAB = { tab: 'studio' }

const WIDE_BOUNDS = { x: 80, y: 80, width: 1120, height: 720 }
const NARROW_BOUNDS = { x: 80, y: 80, width: 520, height: 700 }

const OPEN_SM_WIDE = [
  { cmd: ['comments-window-open'], wait: 700 },
  { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], wait: 500 },
  { cmd: ['raise-window', { role: 'stream-manager', level: 'floating', focus: false }], wait: 250 }
]

const OPEN_SM_NARROW = [
  { cmd: ['comments-window-open'], wait: 700 },
  { cmd: ['comments-window-set-bounds', NARROW_BOUNDS], wait: 500 },
  { cmd: ['raise-window', { role: 'stream-manager', level: 'floating', focus: false }], wait: 250 }
]

const CLEAR_ALL = [
  { cmd: ['studio-cohost-parity-seed', { clear: true }], optional: true, wait: 250 },
  { cmd: ['studio-stream-manager-parity-seed', { clear: true }], optional: true, wait: 250 },
  { cmd: ['comments-window-close'], optional: true, wait: 350 }
]

const MULTI_PROVIDERS = [
  {
    id: 'twitch:main',
    platform: 'twitch',
    targetId: 'twitch-1',
    accountLabel: 'orcdev',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  },
  {
    id: 'youtube:main',
    platform: 'youtube',
    targetId: 'youtube-1',
    accountLabel: 'OrcDevYT',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  },
  {
    id: 'x:main',
    platform: 'x',
    targetId: 'x-1',
    state: 'waiting',
    read: 'needs-videorc-sign-in',
    write: 'read-only',
    message: 'Sign in to Videorc to read X chat.'
  }
]

const LIVE_MESSAGES = [
  {
    id: 'm-q1',
    platform: 'twitch',
    sessionId: 'sm-chat-proof-1',
    authorId: 'u-ada',
    authorName: 'Ada',
    messageText: 'How does the new filter bar handle links like videorc.com?',
    eventType: 'message',
    receivedAt: '2026-11-30T10:01:00Z'
  },
  {
    id: 'm-m2',
    platform: 'youtube',
    sessionId: 'sm-chat-proof-1',
    authorId: 'u-bo',
    authorName: 'Bo',
    messageText: 'Hey @orcdev loving the Stream Manager polish!',
    eventType: 'message',
    receivedAt: '2026-11-30T10:02:00Z'
  },
  {
    id: 'm-tip-1',
    platform: 'youtube',
    sessionId: 'sm-chat-proof-1',
    authorId: 'u-cedar',
    authorName: 'CedarTip',
    messageText: 'Keep building!',
    eventType: 'paid',
    amountText: '$10.00',
    receivedAt: '2026-11-30T10:03:00Z',
    details: { kind: 'super-chat', amountDisplay: '$10.00' }
  }
]

const COHOST_OPEN_QUESTION = {
  premium: true,
  onAir: true,
  aiConsent: true,
  overlayLayout: {
    chat: { showOnStream: true },
    buddy: { showOnStream: true, showInRecording: true }
  },
  state: {
    enabled: true,
    status: 'active',
    sessionId: 'sm-chat-proof-1',
    tickSeq: 12,
    questions: [
      {
        id: 'q-1',
        text: 'How does the new filter bar handle links?',
        priority: 'high',
        askers: ['Ada'],
        platforms: ['twitch'],
        messageIds: ['m-q1'],
        suggestedReply: '@Ada Links show up right in the row menu!'
      }
    ],
    flags: [],
    alerts: [],
    promises: [],
    sayHi: [],
    welcomeBack: [],
    recentlyResolved: [],
    utterances: []
  }
}

const LIVE_FULL_SEED = {
  clipAvailable: true,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T10:00:00Z',
    alerts: []
  },
  chat: {
    sessionId: 'sm-chat-proof-1',
    providers: MULTI_PROVIDERS,
    messages: LIVE_MESSAGES,
    updatedAt: '2026-11-30T10:03:00Z'
  },
  commandFailures: [
    {
      sessionId: 'sm-chat-proof-1',
      destinationId: 'youtube:main',
      platform: 'youtube',
      command: 'go',
      reason: 'Chat is off.'
    }
  ]
}

const LIVE_EMPTY_SEED = {
  clipAvailable: false,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T10:00:00Z',
    alerts: []
  },
  chat: {
    sessionId: 'sm-chat-empty-1',
    providers: [
      {
        id: 'youtube:main',
        platform: 'youtube',
        accountLabel: 'OrcDevYT',
        state: 'connected',
        read: 'ready',
        write: 'ready',
        message: ''
      }
    ],
    messages: [],
    updatedAt: '2026-11-30T10:05:00Z'
  },
  commandFailures: []
}

export const SCENARIOS = [
  // Wide live Chat pane with platform chips, Questions/Mentions chips, Search,
  // Chat on stream switch, sign-in row, chat command failure row, and messages.
  {
    id: 'sm-chat-wide-filters-rows',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      { cmd: ['studio-cohost-parity-seed', COHOST_OPEN_QUESTION], wait: 450 },
      { cmd: ['studio-stream-manager-parity-seed', LIVE_FULL_SEED], wait: 500 }
    ],
    close: [],
    finally: CLEAR_ALL
  },
  // Narrow (<640 px) Chat pane showing the collapsed Filters menu button.
  {
    id: 'sm-chat-narrow-filters',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_NARROW,
      { cmd: ['studio-cohost-parity-seed', COHOST_OPEN_QUESTION], wait: 450 },
      { cmd: ['studio-stream-manager-parity-seed', LIVE_FULL_SEED], wait: 500 }
    ],
    close: [],
    finally: CLEAR_ALL
  },
  // Narrow (<640 px) Activity tab showing Activity's collapsed Filters button (P985).
  {
    id: 'sm-activity-narrow-filters',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_NARROW,
      { cmd: ['studio-stream-manager-parity-seed', LIVE_FULL_SEED], wait: 500 }
    ],
    windowSteps: [{ click: { id: 'StreamManager::1' }, wait: 350 }],
    close: [],
    finally: CLEAR_ALL
  },
  // Wide live empty Chat pane showing connected state + destination badge (P965).
  {
    id: 'sm-chat-empty-connected',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      { cmd: ['studio-cohost-parity-seed', COHOST_OPEN_QUESTION], wait: 350 },
      { cmd: ['studio-stream-manager-parity-seed', LIVE_EMPTY_SEED], wait: 500 }
    ],
    close: [],
    finally: CLEAR_ALL
  },
  // Wide History mode showing the History chip in stats bar (P945) + Back to live.
  {
    id: 'sm-chat-history-chip',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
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
              messages: [LIVE_MESSAGES[0]],
              unreadCount: 0,
              updatedAt: '2026-11-28T20:00:00Z'
            }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_ALL
  }
]

export const ROWS = [
  {
    row: 'P957',
    title: 'Chat platform filter All chip',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: '^All$'
  },
  {
    row: 'P957',
    title: 'Chat platform filter YouTube chip',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: '^YouTube$'
  },
  {
    row: 'P958',
    title: 'Chat Questions filter chip (fed from Sidekick)',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: '^Questions$'
  },
  {
    row: 'P958',
    title: 'Chat Mentions filter chip',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: '^Mentions$'
  },
  {
    row: 'P960',
    title: 'Chat Search input',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    label: '^Search chat$'
  },
  {
    row: 'P961',
    title: 'Chat on stream switch',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    label: '^Chat on stream$'
  },
  {
    row: 'P962',
    title: 'Chat sign-in row action button (X: Sign in to Videorc)',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: '^X: Sign in to Videorc$'
  },
  {
    row: 'P963',
    title: 'Chat command reply failure Dismiss button',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: "^Dismiss: !go couldn't answer on YouTube: Chat is off\\.$"
  },
  {
    row: 'P966',
    title: 'Chat message list roving focus container',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'list',
    label: '^Chat messages$'
  },
  {
    row: 'P966',
    title: 'Chat message list accessible row plate',
    kind: 'text',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: '^Ada on Twitch:'
  },
  {
    row: 'P967',
    title: 'Chat row overflow menu button',
    kind: 'control',
    states: ['sm-chat-wide-filters-rows'],
    role: 'button',
    label: "^Actions for Ada's message$"
  },
  {
    row: 'P959',
    title: 'Narrow Chat collapsed Filters menu button',
    kind: 'control',
    states: ['sm-chat-narrow-filters'],
    role: 'button',
    label: '^Chat filters$'
  },
  {
    row: 'P985',
    title: 'Narrow Activity collapsed Filters menu button',
    kind: 'control',
    states: ['sm-activity-narrow-filters'],
    role: 'button',
    label: '^Activity filters$'
  },
  {
    row: 'P965',
    title: 'Live empty chat connected description',
    kind: 'text',
    states: ['sm-chat-empty-connected'],
    label: '^Chat is connected\\. New messages appear here\\.$'
  },
  {
    row: 'P965',
    title: 'Live empty chat destination status badge',
    kind: 'text',
    states: ['sm-chat-empty-connected'],
    label: '^YouTube · Connected$'
  },
  {
    row: 'P945',
    title: 'Stats bar History session chip',
    kind: 'text',
    states: ['sm-chat-history-chip'],
    role: 'status',
    label: '^History$'
  },
  {
    row: 'P945',
    title: 'History banner Back to live button',
    kind: 'control',
    states: ['sm-chat-history-chip'],
    role: 'button',
    label: '^Back to live$'
  }
]

export const PRIVATE_STATES = new Set()
