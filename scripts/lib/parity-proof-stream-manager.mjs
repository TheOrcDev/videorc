// Stream Manager parity proof scenarios and row specs (P945-P951, P983-P989, P1007-P1022).
// Exercises the real Stream Manager secondary window (`window: 'stream-manager'`) across Wide (1120x720)
// and Narrow (520x720) bounds using the debug-only `studio-stream-manager-parity-seed` seam plus real
// status-bar/stats-bar/activity controls, with full cleanup in `close` and `finally`.

const CLEAR_SEED = { cmd: ['studio-stream-manager-parity-seed', { clear: true }], wait: 300 }
const CLOSE_SM = { cmd: ['comments-window-close'], wait: 400 }
const RESET_HIDDEN = {
  cmd: ['comments-window-set-hidden-from-stream', { hidden: false }],
  wait: 200
}
const RESET_ANCHOR = {
  cmd: ['comments-window-set-highlight-anchor', { anchor: 'bottom-left' }],
  wait: 200
}

const WIDE_BOUNDS = { x: 80, y: 80, width: 1120, height: 720 }
const NARROW_BOUNDS = { x: 80, y: 80, width: 520, height: 720 }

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
  },
  {
    id: 'kick:main',
    platform: 'kick',
    state: 'failed',
    read: 'ready',
    write: 'read-only',
    message: 'Sign in again'
  }
]

const LIVE_ACTIVITY_MESSAGES = [
  {
    id: 'act-follow-1',
    platform: 'twitch',
    authorName: 'RiverFollower',
    messageText: '',
    eventType: 'notice',
    receivedAt: '2026-11-30T00:05:00Z',
    details: { kind: 'follow' }
  },
  {
    id: 'act-sub-1',
    platform: 'twitch',
    authorName: 'MapleSub',
    messageText: 'Hype for the show!',
    eventType: 'notice',
    receivedAt: '2026-11-30T00:06:00Z',
    details: { kind: 'subscription', subscription: 'sub', tier: '1000' }
  },
  {
    id: 'act-tip-1',
    platform: 'youtube',
    authorName: 'CedarTip',
    messageText: 'Keep going!',
    eventType: 'paid',
    receivedAt: '2026-11-30T00:07:00Z',
    details: { kind: 'super-chat', amountDisplay: '$15.50' }
  },
  {
    id: 'act-reward-1',
    platform: 'twitch',
    authorName: 'BirchReward',
    messageText: 'Drink water',
    eventType: 'notice',
    receivedAt: '2026-11-30T00:08:00Z',
    details: { kind: 'redemption', title: 'Hydrate', channelPoints: 500 }
  },
  {
    id: 'act-raid-1',
    platform: 'twitch',
    authorName: 'PineRaider',
    messageText: '',
    eventType: 'notice',
    receivedAt: '2026-11-30T00:09:00Z',
    details: { kind: 'raid', viewerCount: 42 }
  },
  {
    id: 'act-streak-1',
    platform: 'twitch',
    authorName: 'OakStreak',
    messageText: 'Never miss a stream',
    eventType: 'notice',
    receivedAt: '2026-11-30T00:10:00Z',
    details: { kind: 'watch-streak', streakCount: 5 }
  }
]

const LIVE_SEED = {
  clipAvailable: true,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T00:00:00Z',
    latestViewers: {
      sessionId: 'sm-parity-1',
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
      ['2026-11-30T00:08:00Z', 165],
      ['2026-11-30T00:11:00Z', 190],
      ['2026-11-30T00:13:00Z', 210],
      ['2026-11-30T00:15:00Z', 225]
    ],
    audience: {
      sessionId: 'sm-parity-1',
      platforms: [
        {
          platform: 'twitch',
          metric: 'followers',
          capability: 'available',
          total: 1200,
          delta: 14,
          subscribers: 32,
          bitsPointsScopes: false
        }
      ],
      updatedAt: '2026-11-30T00:15:00Z'
    },
    chatTotals: {
      status: 'available',
      sessionId: 'sm-parity-1',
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
    destinationEvents: [
      {
        id: 'dest-fail-1',
        kind: 'failed',
        targetId: 'kick:main',
        platform: 'kick',
        label: 'Kick',
        message: 'Dropped connection',
        at: '2026-11-30T00:11:00Z'
      }
    ],
    alerts: [
      {
        id: 'alert-bitrate-1',
        kind: 'bitrate-low',
        severity: 'warning',
        state: 'open',
        title: 'Bitrate dropped',
        detail: 'Upload fell below target.',
        openedAt: '2026-11-30T00:14:00Z',
        updatedAt: '2026-11-30T00:15:00Z',
        fixes: []
      }
    ]
  },
  chat: {
    sessionId: 'sm-parity-1',
    providers: LIVE_PROVIDERS,
    messages: LIVE_ACTIVITY_MESSAGES,
    unreadCount: 0,
    updatedAt: '2026-11-30T00:15:00Z'
  }
}

const EMPTY_TWITCH_RECONNECT_SEED = {
  clipAvailable: false,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T00:00:00Z',
    audience: {
      sessionId: 'sm-parity-empty',
      platforms: [
        {
          platform: 'twitch',
          metric: 'followers',
          capability: 'available',
          audienceScopes: false,
          bitsPointsScopes: true
        }
      ],
      updatedAt: '2026-11-30T00:15:00Z'
    },
    destinationEvents: [],
    alerts: []
  },
  chat: {
    sessionId: 'sm-parity-empty',
    providers: [
      {
        id: 'twitch:main',
        platform: 'twitch',
        state: 'connected',
        read: 'ready',
        write: 'ready',
        message: ''
      }
    ],
    messages: [],
    unreadCount: 0,
    updatedAt: '2026-11-30T00:15:00Z'
  }
}

const FILTERED_EMPTY_SEED = {
  clipAvailable: false,
  dashboard: {
    session: 'live',
    startedAt: '2026-11-30T00:00:00Z',
    destinationEvents: [],
    alerts: []
  },
  chat: {
    sessionId: 'sm-parity-filtered-empty',
    providers: [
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
        write: 'ready',
        message: ''
      }
    ],
    messages: [LIVE_ACTIVITY_MESSAGES[0]],
    unreadCount: 0,
    updatedAt: '2026-11-30T00:15:00Z'
  }
}

const openStreamManager = (bounds, seed) => [
  { cmd: ['studio-stream-manager-parity-seed', seed], wait: 300 },
  { cmd: ['comments-window-open'], wait: 800 },
  { cmd: ['comments-window-set-bounds', bounds], optional: true, wait: 600 }
]

const closeStreamManager = [RESET_HIDDEN, RESET_ANCHOR, CLEAR_SEED, CLOSE_SM]
const finallyStreamManager = [CLEAR_SEED, CLOSE_SM]

export const SCENARIOS = [
  // 1. Live Wide (1120x720): stats bar, sparklines, Activity pane, Power-ups banner, status bar controls & footer.
  {
    id: 'sm-live-wide',
    window: 'stream-manager',
    steps: [
      ...openStreamManager(WIDE_BOUNDS, LIVE_SEED),
      { cmd: ['comments-window-set-hidden-from-stream', { hidden: true }], wait: 400 }
    ],
    // Focus a unique control so walkKeys does not stop early at the second "All" button (Chat + Activity filters).
    windowSteps: [
      { cmd: ['ui-focus', { label: 'Activity', role: 'tab', window: 'stream-manager' }], wait: 300 }
    ],
    close: closeStreamManager,
    finally: finallyStreamManager
  },
  // 2. Recording + Hide screen toggled on -> "Recording" chip, "Screen hidden" chip (P950), "Show screen" button (P1010).
  {
    id: 'sm-recording-screen-hidden',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, {
      ...LIVE_SEED,
      dashboard: { ...LIVE_SEED.dashboard, session: 'recording', alerts: [] }
    }),
    windowSteps: [{ click: { name: 'Hide screen', role: 'button' }, wait: 800 }],
    close: [
      {
        cmd: ['ui-click', { label: 'Show screen', role: 'button', window: 'stream-manager' }],
        opt: true
      },
      ...closeStreamManager
    ],
    finally: [
      { cmd: ['studio-screen-privacy', { hidden: false }], wait: 300 },
      ...finallyStreamManager
    ]
  },
  // 3. Right-click "Stats" context menu (P951) walked with arrow keys.
  {
    id: 'sm-stats-context-menu',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [
      {
        cmd: ['ui-click', { label: 'Followers: +14', button: 'right', window: 'stream-manager' }],
        wait: 600
      }
    ],
    menuWalk: 8,
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 4. Activity row ⋯ menu (P988) + Copy with clipboard preserved.
  {
    id: 'sm-activity-row-menu',
    window: 'stream-manager',
    preserveClipboard: true,
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'Actions for OakStreak', role: 'button' }, wait: 600 }],
    menuWalk: 4,
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 5. Activity empty state with Twitch follow-names reconnect (P989).
  {
    id: 'sm-activity-empty',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, EMPTY_TWITCH_RECONNECT_SEED),
    windowSteps: [],
    close: closeStreamManager,
    finally: finallyStreamManager
  },
  // 6. Activity filtered empty state ("Nothing matches this filter.", P983/P989).
  {
    id: 'sm-activity-filtered-empty',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, FILTERED_EMPTY_SEED),
    windowSteps: [
      {
        cmd: [
          'ui-click',
          {
            label: 'YouTube',
            within: { label: 'Show activity from' },
            window: 'stream-manager'
          }
        ],
        wait: 600
      }
    ],
    close: closeStreamManager,
    finally: finallyStreamManager
  },
  // 7. Highlight position menu (P1013).
  {
    id: 'sm-highlight-menu',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'Highlight position', role: 'button' }, wait: 600 }],
    menuWalk: 5,
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 8. Banners menu (P1015) with seeded banners.
  {
    id: 'sm-banners-menu',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'Banners', role: 'button' }, wait: 600 }],
    menuWalk: 4,
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 9. Sounds trigger menu (P1016).
  {
    id: 'sm-sounds-menu',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'Sounds', role: 'button' }, wait: 600 }],
    menuWalk: 2,
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 10. Clear the view? confirmation dialog (P1017, P1022).
  {
    id: 'sm-clear-dialog',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'Clear view', role: 'button' }, wait: 600 }],
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 11. Notification bell popover in Stream Manager (P1020).
  {
    id: 'sm-notifications-open',
    window: 'stream-manager',
    steps: openStreamManager(WIDE_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'Notifications', role: 'button' }, wait: 600 }],
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  },
  // 12. Narrow (<640 px) ⋯ "More Stream Manager actions" menu (P1021) + sparklines hidden below Wide (P948).
  {
    id: 'sm-narrow-more-menu',
    window: 'stream-manager',
    steps: openStreamManager(NARROW_BOUNDS, LIVE_SEED),
    windowSteps: [{ click: { name: 'More Stream Manager actions', role: 'button' }, wait: 600 }],
    // 16 items on Windows (Hide screen and Keep on top are there too): walk past the last, Clear view.
    menuWalk: 18,
    close: [{ key: 'Escape' }, ...closeStreamManager],
    finally: finallyStreamManager
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // Stats bar (P945-P951)
  {
    row: 'P945',
    title: '"ON AIR" chip (live)',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^ON AIR$'
  },
  {
    row: 'P945',
    title: '"Recording" chip',
    kind: 'text',
    states: ['sm-recording-screen-hidden'],
    label: '^Recording$'
  },
  {
    row: 'P946',
    title: 'Watchdog alert chip',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Bitrate dropped$'
  },
  {
    row: 'P947',
    title: 'Clock stat cell',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Clock: '
  },
  {
    row: 'P947',
    title: 'Viewers stat cell',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Viewers: 225$'
  },
  {
    row: 'P947',
    title: 'Followers stat cell',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Followers: \\+14$'
  },
  {
    row: 'P947',
    title: 'Subs and members stat cell',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Subs and members: 32$'
  },
  {
    row: 'P947',
    title: 'Tips stat cell',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Tips: \\$15\\.50$'
  },
  {
    row: 'P947',
    title: 'Chat pace stat cell',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Chat pace: 88$'
  },
  {
    row: 'P948',
    title: 'Viewers sparkline at Wide',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Viewers sparkline$'
  },
  {
    row: 'P950',
    title: '"Screen hidden" chip',
    kind: 'text',
    states: ['sm-recording-screen-hidden'],
    label: '^Screen hidden$'
  },
  {
    row: 'P951',
    title: 'Right-click "Stats" menu checkboxes',
    kind: 'menu-item',
    states: ['sm-stats-context-menu'],
    label: '^Followers$',
    role: 'menu-item-check-box'
  },
  {
    row: 'P951',
    title: 'Right-click "Move Followers left"',
    kind: 'menu-item',
    states: ['sm-stats-context-menu'],
    label: '^Move Followers left$',
    role: 'menu-item'
  },
  {
    row: 'P951',
    title: 'Right-click "Reset stats"',
    kind: 'text',
    states: ['sm-stats-context-menu'],
    label: '^Reset stats$'
  },

  // Activity pane (P983-P989)
  {
    row: 'P983',
    title: 'Platform filter "All"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^All$',
    role: 'button'
  },
  {
    row: 'P983',
    title: 'Platform filter "Twitch"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Twitch$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Follows 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Follows 1$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Subs 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Subs 1$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Tips 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Tips 1$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Rewards 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Rewards 1$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Raids 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Raids 1$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Streaks 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Streaks 1$',
    role: 'button'
  },
  {
    row: 'P984',
    title: 'Kind chip "Destinations 1"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Destinations 1$',
    role: 'button'
  },
  {
    row: 'P986',
    title: '"Auto-show" switch',
    kind: 'control',
    states: ['sm-live-wide'],
    label:
      '^Automatically show new follows, subs, gifts, tips, rewards, raids and streaks on stream$',
    role: 'switch'
  },
  {
    row: 'P987',
    title: 'Power-ups banner copy',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Power-ups and channel points need one more Twitch permission\\.$'
  },
  {
    row: 'P987',
    title: 'Power-ups "Reconnect Twitch" button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Reconnect Twitch$',
    role: 'button'
  },
  {
    row: 'P988',
    title: 'Activity row ⋯ "Copy"',
    kind: 'menu-item',
    states: ['sm-activity-row-menu'],
    label: '^Copy$',
    role: 'menu-item',
    trigger: { state: 'sm-live-wide', label: 'Actions for OakStreak' }
  },
  {
    row: 'P989',
    title: 'Empty state copy + follow-names note',
    kind: 'text',
    states: ['sm-activity-empty'],
    label: '^Follows, subs, gifts, tips and raids appear here as they happen\\.'
  },
  {
    row: 'P989',
    title: 'Empty state "Reconnect Twitch" button',
    kind: 'control',
    states: ['sm-activity-empty'],
    label: '^Reconnect Twitch$',
    role: 'button'
  },
  {
    row: 'P989',
    title: 'Filtered empty state copy',
    kind: 'text',
    states: ['sm-activity-filtered-empty'],
    label: '^Nothing matches this filter\\.$'
  },

  // Status bar (P1007-P1022)
  {
    row: 'P1007',
    title: 'Per-platform chat state (Twitch connected)',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Twitch: Connected$'
  },
  {
    row: 'P1007',
    title: 'Per-platform chat state (YouTube read-only)',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^YouTube read-only$'
  },
  {
    row: 'P1007',
    title: 'Per-platform chat state (Kick problem)',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Sign in again$'
  },
  {
    row: 'P1008',
    title: '"Hidden from your stream" footer',
    kind: 'text',
    states: ['sm-live-wide'],
    label: '^Hidden from your stream$'
  },
  {
    row: 'P1009',
    title: 'Hint "Search"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Search$',
    role: 'button'
  },
  {
    row: 'P1009',
    title: 'Hint "Write"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Write$',
    role: 'button'
  },
  {
    row: 'P1009',
    title: 'Hint "Sidekick"',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Sidekick$',
    role: 'button'
  },
  {
    row: 'P1010',
    title: '"Hide screen" button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Hide screen$',
    role: 'button'
  },
  {
    row: 'P1010',
    title: '"Show screen" button',
    kind: 'control',
    states: ['sm-recording-screen-hidden'],
    label: '^Show screen$',
    role: 'button'
  },
  {
    row: 'P1011',
    title: '"Keep on top" pin',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Keep on top$',
    role: 'button'
  },
  {
    row: 'P1012',
    title: '"Hide from stream" toggle',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Hide from stream$',
    role: 'button'
  },
  {
    row: 'P1013',
    title: '"Highlight position" trigger',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Highlight position$',
    role: 'button'
  },
  {
    row: 'P1013',
    title: '"Highlight position" corner item',
    kind: 'menu-item',
    states: ['sm-highlight-menu'],
    label: '^Top right$',
    role: 'menu-item-radio',
    trigger: { state: 'sm-live-wide', label: 'Highlight position' }
  },
  {
    row: 'P1014',
    title: '"Clip 30 s" button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Save a 30-second clip$',
    role: 'button'
  },
  {
    row: 'P1014',
    title: '"1 min" clip button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Save a 1-minute clip$',
    role: 'button'
  },
  {
    row: 'P1015',
    title: '"Banners" trigger',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Banners$',
    role: 'button'
  },
  {
    row: 'P1015',
    title: '"Banners" seeded checkbox item',
    kind: 'menu-item',
    states: ['sm-banners-menu'],
    label: 'banner-lower-third',
    role: 'menu-item-check-box',
    trigger: { state: 'sm-live-wide', label: 'Banners' }
  },
  {
    row: 'P1016',
    title: '"Sounds" trigger',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Sounds$',
    role: 'button'
  },
  {
    row: 'P1017',
    title: '"Clear" ("Clear view") button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Clear view$',
    role: 'button'
  },
  {
    row: 'P1018',
    title: '"Commands" ("Chat commands…") button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Chat commands…$',
    role: 'button'
  },
  {
    row: 'P1019',
    title: '"Open Preview" button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Open Preview$',
    role: 'button'
  },
  {
    row: 'P1020',
    title: 'Notification bell button',
    kind: 'control',
    states: ['sm-live-wide'],
    label: '^Notifications',
    role: 'button'
  },
  {
    row: 'P1020',
    title: 'Notifications popover heading',
    kind: 'text',
    states: ['sm-notifications-open'],
    label: '^Notifications$'
  },
  {
    row: 'P1021',
    title: 'Narrow ⋯ "More Stream Manager actions" item',
    kind: 'menu-item',
    states: ['sm-narrow-more-menu'],
    label: '^Chat commands…$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow ⋯ "Clear view" item',
    kind: 'menu-item',
    states: ['sm-narrow-more-menu'],
    label: '^Clear view$',
    role: 'menu-item'
  },
  {
    row: 'P1022',
    title: 'Dialog "Clear the view?" title',
    kind: 'text',
    states: ['sm-clear-dialog'],
    label: '^Clear the view\\?$'
  },
  {
    row: 'P1022',
    title: 'Dialog "Clear view" confirm button',
    kind: 'control',
    states: ['sm-clear-dialog'],
    label: '^Clear view$',
    role: 'button'
  }
]
