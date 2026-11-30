// Visual + AccessKit parity proof scenarios and rows for:
// - Go Live X Category select (P1562 Go Live half)
// - Stream Manager stats.rs (P945 ON AIR / Recording chips, P946 Watchdog alert chip, P949 Drag-reorder cells)
// - Stream Manager activity.rs (P988 per-row kebab actions + highlight status)
//
// Uses strictly debug-only allowlisted seams (`studio-destinations-parity-seed`,
// `studio-stream-manager-parity-seed`) with zero live X API calls and zero cloud spend.

const STUDIO_TAB = { tab: 'studio' }

const X_CATEGORIES = [
  { id: 'gaming', name: 'Gaming' },
  { id: 'music', name: 'Music' },
  { id: 'sports', name: 'Sports' }
]

const X_TARGET = (enabled) => ({
  id: 'x',
  platform: 'x',
  label: 'X',
  enabled,
  serverUrl: '',
  urlMode: 'server-and-key',
  streamKey: '',
  streamKeyPresent: false,
  authMode: 'oauth',
  status: { state: 'not-configured' },
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z'
})

const ENABLE_X_TARGET = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streamEnabled: true,
        streaming: {
          enabled: true,
          mode: 'single',
          defaultOutputPreset: 'stream-safe-1080p30',
          defaultBitrateKbps: 6000,
          enabledTargetIds: ['x'],
          targets: [X_TARGET(true)]
        }
      }
    }
  ],
  wait: 350
}

const DISABLE_X_TARGET = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streamEnabled: false,
        streaming: {
          enabled: false,
          mode: 'single',
          defaultOutputPreset: 'stream-safe-1080p30',
          defaultBitrateKbps: 6000,
          enabledTargetIds: [],
          targets: [X_TARGET(false)]
        }
      }
    }
  ],
  wait: 250
}

const CLEAR_GOLIVE_X = [
  { cmd: ['studio-go-live', { action: 'cancel' }], optional: true, wait: 250 },
  { cmd: ['studio-destinations-parity-seed', { clear: true }], optional: true, wait: 250 },
  DISABLE_X_TARGET
]

const WIDE_BOUNDS = { x: 80, y: 80, width: 1120, height: 720 }

const OPEN_SM = [
  { cmd: ['comments-window-open'], wait: 700 },
  { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], wait: 500 },
  { cmd: ['raise-window', { role: 'stream-manager', level: 'floating', focus: false }], wait: 250 }
]

const CLEAR_SM = [
  { cmd: ['studio-stream-manager-parity-seed', { clear: true }], optional: true, wait: 250 },
  { cmd: ['comments-window-close'], optional: true, wait: 350 }
]

const LIVE_PROVIDERS = [
  {
    id: 'twitch:main',
    platform: 'twitch',
    state: 'connected',
    read: 'ready',
    write: 'ready',
    message: ''
  },
  {
    id: 'youtube:main',
    platform: 'youtube',
    state: 'connected',
    read: 'ready',
    write: 'read-only',
    message: ''
  }
]

const LIVE_ACTIVITY_MESSAGES = [
  {
    id: 'act-follow-1',
    platform: 'twitch',
    sessionId: 'sm-parity-golive',
    authorName: 'RiverFollower',
    messageText: '',
    eventType: 'follow',
    receivedAt: '2026-11-30T00:05:00Z',
    details: { kind: 'follow', handle: 'river_follower' }
  },
  {
    id: 'act-tip-1',
    platform: 'youtube',
    sessionId: 'sm-parity-golive',
    authorName: 'CedarTip',
    messageText: 'Keep going!',
    eventType: 'paid',
    receivedAt: '2026-11-30T00:07:00Z',
    details: { kind: 'super-chat', amountDisplay: '$15.50' }
  }
]

const LIVE_STATS_SEED = {
  clipAvailable: true,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T00:00:00Z',
    latestViewers: {
      sessionId: 'sm-parity-golive',
      platforms: [
        { platform: 'twitch', count: 140 },
        { platform: 'youtube', count: 85 }
      ],
      total: 225,
      at: '2026-11-30T00:15:00Z'
    },
    peakViewers: 260,
    viewerHistory: [
      ['2026-11-30T00:05:00Z', 120],
      ['2026-11-30T00:10:00Z', 190],
      ['2026-11-30T00:15:00Z', 225]
    ],
    audience: {
      sessionId: 'sm-parity-golive',
      platforms: [
        {
          platform: 'twitch',
          metric: 'followers',
          capability: 'available',
          total: 1200,
          delta: 14,
          subscribers: 32,
          audienceScopes: false,
          followerGains: [{ at: '2026-11-30T00:04:00Z', count: 2 }]
        }
      ],
      updatedAt: '2026-11-30T00:15:00Z'
    },
    chatTotals: {
      status: 'available',
      sessionId: 'sm-parity-golive',
      revision: 4,
      messageCount: 88,
      chatters: 29,
      follows: 14,
      supporters: 5,
      bits: 500,
      raids: 1,
      platforms: ['twitch', 'youtube'],
      tips: [{ currency: 'USD', amountMicros: 15_500_000 }]
    },
    alerts: [
      {
        id: 'alert-snoozed',
        check: 'mic-muted',
        severity: 'critical',
        state: 'snoozed',
        since: '2026-11-30T00:01:00Z',
        title: 'Your microphone is muted',
        detail: 'Snoozed alert must not win the chip.',
        source: 'desktop',
        fixes: [{ kind: 'unmute', label: 'Unmute' }]
      },
      {
        id: 'alert-warn',
        check: 'destination-down',
        severity: 'warning',
        state: 'open',
        since: '2026-11-30T00:02:00Z',
        title: 'YouTube has been down for 0:20',
        detail: 'Check YouTube Studio.',
        source: 'cloud',
        platform: 'youtube',
        targetId: 'yt-1',
        fixes: [{ kind: 'open-livestream', label: 'Open Destinations' }]
      },
      {
        id: 'alert-crit',
        check: 'bitrate-floor',
        severity: 'critical',
        state: 'open',
        since: '2026-11-30T00:03:00Z',
        title: 'Bitrate dropped',
        detail: 'Upload fell below target bitrate.',
        source: 'desktop',
        fixes: [
          { kind: 'open-health', label: 'Open Health' },
          { kind: 'open-livestream', label: 'Open Destinations' }
        ]
      }
    ]
  },
  chat: {
    sessionId: 'sm-parity-golive',
    providers: LIVE_PROVIDERS,
    messages: LIVE_ACTIVITY_MESSAGES,
    updatedAt: '2026-11-30T00:15:00Z'
  }
}

const RECORDING_STATS_SEED = {
  clipAvailable: false,
  dashboard: {
    session: 'recording',
    startedAt: '2026-11-30T00:00:00Z',
    alerts: []
  },
  chat: {
    sessionId: 'sm-parity-rec',
    providers: LIVE_PROVIDERS,
    messages: [],
    updatedAt: '2026-11-30T00:15:00Z'
  }
}

export const SCENARIOS = [
  // Go Live X Category: Ready state (P1562 Go Live half)
  {
    id: 'golive-x-category-ready',
    open: STUDIO_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            draftTitle: 'Friday X Live',
            xLiveCategoriesStatus: 'ready',
            xLiveCategories: X_CATEGORIES,
            xCategory: { id: 'gaming', name: 'Gaming' }
          }
        ],
        wait: 350
      },
      { cmd: ['studio-go-live', { action: 'open' }], wait: 500 }
    ],
    close: [{ cmd: ['studio-go-live', { action: 'cancel' }], optional: true, wait: 250 }],
    finally: CLEAR_GOLIVE_X
  },

  // Go Live X Category: Saved gone category + Failed/Try again states (P1562 Go Live half)
  {
    id: 'golive-x-category-failed',
    open: STUDIO_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            draftTitle: 'Friday X Live',
            xLiveCategoriesStatus: 'failed',
            xLiveCategories: [],
            xCategory: null,
            xLive: { broadcastId: '', retryCategories: X_CATEGORIES }
          }
        ],
        wait: 350
      },
      { cmd: ['studio-go-live', { action: 'open' }], wait: 500 }
    ],
    close: [{ cmd: ['studio-go-live', { action: 'cancel' }], optional: true, wait: 250 }],
    finally: CLEAR_GOLIVE_X
  },

  // Stream Manager stats.rs: ON AIR chip + ranked Watchdog alert chip + draggable cells (P945, P946, P949)
  {
    id: 'sm-stats-onair-alert',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [{ cmd: ['studio-stream-manager-parity-seed', LIVE_STATS_SEED], wait: 350 }, ...OPEN_SM],
    close: [],
    finally: CLEAR_SM
  },

  // Stream Manager stats.rs: Recording chip (P945)
  {
    id: 'sm-stats-recording',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [
      { cmd: ['studio-stream-manager-parity-seed', RECORDING_STATS_SEED], wait: 350 },
      ...OPEN_SM
    ],
    close: [],
    finally: CLEAR_SM
  },

  // Stream Manager activity.rs: Activity row kebab menu (P988)
  {
    id: 'sm-activity-menu',
    open: STUDIO_TAB,
    window: 'stream-manager',
    steps: [{ cmd: ['studio-stream-manager-parity-seed', LIVE_STATS_SEED], wait: 350 }, ...OPEN_SM],
    windowSteps: [{ click: { name: 'Actions for RiverFollower' }, wait: 350 }],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_SM
  }
]

export const ROWS = [
  // P1562 Go Live half: X Category Select (Ready + Failed/Try again)
  {
    row: 'P1562',
    title: 'Go Live X Category select (Ready)',
    kind: 'control',
    states: ['golive-x-category-ready'],
    label: '^X category$'
  },
  {
    row: 'P1562',
    title: 'Go Live X Category Failed + Try again retry button',
    kind: 'control',
    states: ['golive-x-category-failed'],
    role: 'button',
    label: '^Try again$'
  },
  // P945: ON AIR and Recording session chips
  {
    row: 'P945',
    title: 'Stats bar ON AIR session chip',
    kind: 'text',
    states: ['sm-stats-onair-alert'],
    id: 'StreamManager::stats-session-chip',
    role: 'status',
    label: '^ON AIR$'
  },
  {
    row: 'P945',
    title: 'Stats bar Recording session chip',
    kind: 'text',
    states: ['sm-stats-recording'],
    id: 'StreamManager::stats-session-chip',
    role: 'status',
    label: '^Recording$'
  },
  // P946: Ranked Watchdog alert chip beside ON AIR
  {
    row: 'P946',
    title: 'Stats bar ranked Watchdog alert chip ("Connection too slow")',
    kind: 'text',
    states: ['sm-stats-onair-alert'],
    id: 'StreamManager::stats-session-alert',
    role: 'status',
    label: '^Connection too slow$'
  },
  // P949: Draggable stats cells
  {
    row: 'P949',
    title: 'Stats bar draggable Followers cell',
    kind: 'text',
    states: ['sm-stats-onair-alert'],
    id: 'StreamManager::stat-followers',
    role: 'image',
    label: '^Followers:'
  },
  {
    row: 'P949',
    title: 'Stats bar draggable Tips cell',
    kind: 'text',
    states: ['sm-stats-onair-alert'],
    id: 'StreamManager::stat-tips',
    role: 'image',
    label: '^Tips:'
  },
  // P988: Activity row overflow menu items
  {
    row: 'P988',
    title: 'Activity row Show on stream action',
    kind: 'text',
    states: ['sm-activity-menu'],
    role: 'menu-item',
    label: '^Show on stream$'
  },
  {
    row: 'P988',
    title: 'Activity row Thank in chat action',
    kind: 'text',
    states: ['sm-activity-menu'],
    role: 'menu-item',
    label: '^Thank in chat$'
  },
  {
    row: 'P988',
    title: 'Activity row Copy action',
    kind: 'text',
    states: ['sm-activity-menu'],
    role: 'menu-item',
    label: '^Copy$'
  }
]

export const PRIVATE_STATES = new Set()
