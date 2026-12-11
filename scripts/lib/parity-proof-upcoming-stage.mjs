// Visual + AccessKit parity proof scenarios and rows for:
// - Scene ⌘3 final 2 stage editor rows: P541 ("Open Preview"/"Close Preview"),
//   P542 ("Changes apply to your stream when you let go.")
// - Destinations ⌘6 Upcoming view (16 rows): P842, P844, P846-P859
//
// Interactive action behavior (Refresh, Schedule on YouTube/X, Retry thumbnail,
// Schedule draft, Duplicate, Copy link with clipboard preservation, Open on
// YouTube URL capture, Cancel/Move to Past, Recover direct + candidate picker,
// Use for Go Live target assignment, and Open Setup navigation) is additionally
// verified end-to-end by `scripts/smoke-upcoming-stage-parity.mjs`.

const SCENE_TAB = { tab: 'layout' }
const UPCOMING_TAB = { tab: 'live' }
const OPEN_UPCOMING = { click: { role: 'tab', name: 'Upcoming' }, wait: 250 }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }

const CLEAR_SCENE = [
  { key: 'Escape', wait: 200 },
  { cmd: ['scene-stage-parity-seed', { reset: true }], optional: true, wait: 200 },
  { cmd: ['studio-scene-banners-parity-seed', { clear: true }], optional: true, wait: 200 },
  SCROLL_TOP
]

const CLEAR_UPCOMING = [
  { key: 'Escape', wait: 200 },
  { key: 'Escape', wait: 150 },
  { cmd: ['destinations-upcoming-parity-seed', { clear: true }], optional: true, wait: 200 },
  SCROLL_TOP
]

const BOTH_AVAILABLE_CAPS = {
  available: true,
  reason: null,
  accounts: [{ accountId: 'acct-yt-1', accountLabel: 'OrcDev Channel' }],
  providers: [
    {
      provider: 'youtube',
      available: true,
      reason: null,
      accounts: [{ accountId: 'acct-yt-1', accountLabel: 'OrcDev Channel' }]
    },
    {
      provider: 'x',
      available: true,
      reason: null,
      accounts: [{ accountId: 'acct-x-1', accountLabel: '@orcdev' }]
    }
  ]
}

const YT_UNAVAILABLE_CAPS = {
  available: false,
  reason: 'Connect a YouTube account in Setup to schedule.',
  accounts: [],
  providers: [
    {
      provider: 'youtube',
      available: false,
      reason: 'Connect a YouTube account in Setup to schedule.',
      accounts: []
    },
    {
      provider: 'x',
      available: true,
      reason: null,
      accounts: [{ accountId: 'acct-x-1', accountLabel: '@orcdev' }]
    }
  ]
}

const SAMPLE_EVENTS = [
  {
    id: 'ev-yt-scheduled',
    provider: 'youtube',
    revision: 3,
    schemaVersion: 1,
    lifecycle: 'scheduled',
    operationState: 'idle',
    createUncertain: false,
    providerEventId: 'yt-bc-101',
    accountId: 'acct-yt-1',
    accountLabel: 'OrcDev Channel',
    startUtc: '2026-12-05T19:00:00Z',
    requested: {
      title: 'Friday Dev Stream',
      description: 'Live coding session',
      privacy: 'unlisted',
      madeForKids: false,
      localStart: '2026-12-05T19:00',
      timeZone: 'UTC',
      thumbnailAssetId: 'smoke-thumb-16x9'
    },
    watchUrl: 'https://youtube.com/watch?v=yt-bc-101',
    thumbnailState: 'uploaded',
    lastSyncedAt: '2026-11-30T11:30:00Z'
  },
  {
    id: 'ev-yt-thumb-err',
    provider: 'youtube',
    revision: 2,
    schemaVersion: 1,
    lifecycle: 'scheduled',
    operationState: 'pending',
    createUncertain: false,
    providerEventId: 'yt-bc-102',
    accountId: 'acct-yt-1',
    accountLabel: 'OrcDev Channel',
    startUtc: '2026-12-06T19:00:00Z',
    requested: {
      title: 'Thumbnail Retry Stream',
      description: '',
      privacy: 'private',
      madeForKids: false,
      localStart: '2026-12-06T19:00',
      timeZone: 'UTC'
    },
    watchUrl: 'https://youtube.com/watch?v=yt-bc-102',
    thumbnailState: 'error',
    error: { code: 'thumb_upload', message: 'YouTube rejected the thumbnail size.' }
  },
  {
    id: 'ev-yt-uncertain',
    provider: 'youtube',
    revision: 1,
    schemaVersion: 1,
    lifecycle: 'scheduled',
    operationState: 'needs-reconciliation',
    createUncertain: true,
    providerEventId: null,
    accountId: 'acct-yt-1',
    accountLabel: 'OrcDev Channel',
    startUtc: '2026-12-07T19:00:00Z',
    requested: {
      title: 'Uncertain Broadcast',
      description: '',
      privacy: 'public',
      madeForKids: false,
      localStart: '2026-12-07T19:00',
      timeZone: 'UTC'
    }
  },
  {
    id: 'ev-yt-draft',
    provider: 'youtube',
    revision: 1,
    schemaVersion: 1,
    lifecycle: 'draft',
    operationState: 'idle',
    createUncertain: false,
    providerEventId: null,
    accountId: 'acct-yt-1',
    accountLabel: 'OrcDev Channel',
    startUtc: '2026-12-08T19:00:00Z',
    requested: {
      title: 'Release Launch Draft',
      description: '',
      privacy: 'unlisted',
      madeForKids: false,
      localStart: '2026-12-08T19:00',
      timeZone: 'UTC'
    }
  },
  {
    id: 'ev-yt-live',
    provider: 'youtube',
    revision: 4,
    schemaVersion: 1,
    lifecycle: 'live',
    operationState: 'idle',
    createUncertain: false,
    providerEventId: 'yt-bc-105',
    accountId: 'acct-yt-1',
    accountLabel: 'OrcDev Channel',
    startUtc: '2026-11-30T11:00:00Z',
    requested: {
      title: 'Currently On Air',
      description: '',
      privacy: 'public',
      madeForKids: false,
      localStart: '2026-11-30T11:00',
      timeZone: 'UTC'
    },
    watchUrl: 'https://youtube.com/watch?v=yt-bc-105'
  },
  {
    id: 'ev-x-scheduled',
    provider: 'x',
    revision: 1,
    schemaVersion: 1,
    lifecycle: 'scheduled',
    operationState: 'idle',
    createUncertain: false,
    providerEventId: 'x-bc-201',
    accountId: 'acct-x-1',
    accountLabel: '@orcdev',
    startUtc: '2026-12-09T20:00:00Z',
    requested: {
      title: 'X Community Q&A',
      description: '',
      privacy: 'public',
      madeForKids: false,
      localStart: '2026-12-09T20:00',
      plannedEndLocal: '2026-12-09T21:00',
      timeZone: 'UTC'
    },
    watchUrl: 'https://x.com/i/broadcasts/x-bc-201',
    lastSyncedAt: '2026-11-30T11:30:00Z'
  }
]

const SAMPLE_CANDIDATES = {
  'ev-yt-uncertain': [
    {
      id: 'cand-yt-1',
      snippet: {
        title: 'Uncertain Broadcast',
        scheduledStartTime: '2026-12-07T19:00:00Z'
      }
    },
    {
      id: 'cand-yt-2',
      snippet: {
        title: 'Backup Broadcast',
        scheduledStartTime: '2026-12-07T20:00:00Z'
      }
    }
  ]
}

const STREAM_RECOVERY_EVENT = {
  id: 'ev-yt-stream-rec',
  provider: 'youtube',
  revision: 1,
  schemaVersion: 1,
  lifecycle: 'scheduled',
  operationState: 'needs-reconciliation',
  createUncertain: false,
  preparation: { phase: 'creating-stream' },
  providerEventId: 'yt-bc-199',
  accountId: 'acct-yt-1',
  accountLabel: 'OrcDev Channel',
  startUtc: '2026-12-10T19:00:00Z',
  requested: {
    title: 'Ingest Stream Recovery',
    description: '',
    privacy: 'unlisted',
    madeForKids: false,
    localStart: '2026-12-10T19:00',
    timeZone: 'UTC'
  }
}

const MATCHING_YT_TARGETS = [
  {
    id: 'target-yt-main',
    label: 'YouTube Main',
    platform: 'youtube',
    authMode: 'oauth',
    accountId: 'acct-yt-1'
  }
]

export const SCENARIOS = [
  // P541: Scene stage footer "Open Preview" (layout-only / non-docked canvas)
  {
    id: 'sc-stage-preview-open',
    open: SCENE_TAB,
    steps: [
      { cmd: ['scene-stage-parity-seed', { layoutOnly: true }], wait: 350 },
      { scroll: { dy: 600 }, wait: 200 }
    ],
    close: [],
    finally: CLEAR_SCENE
  },

  // P541: Scene stage footer "Close Preview" (clicking Open Preview toggles open)
  {
    id: 'sc-stage-preview-close',
    open: SCENE_TAB,
    steps: [
      { cmd: ['scene-stage-parity-seed', { layoutOnly: true }], wait: 300 },
      { scroll: { dy: 600 }, wait: 200 },
      { cmd: ['ui-click', { id: 'scene-stage-toggle-preview' }], wait: 350 }
    ],
    close: [{ cmd: ['preview-toggle-open'], optional: true, wait: 200 }],
    finally: [{ cmd: ['preview-toggle-open'], optional: true, wait: 200 }, ...CLEAR_SCENE]
  },

  // P542: Scene inspector live placement hint while recording/live with live scene edits
  {
    id: 'sc-live-placement-hint',
    open: SCENE_TAB,
    steps: [
      { click: { role: 'button', name: 'Freeform' }, wait: 250 },
      { click: { role: 'button', name: 'Select Test pattern' }, wait: 250 },
      { cmd: ['studio-scene-banners-parity-seed', { liveEditMode: 'live' }], wait: 350 }
    ],
    close: [{ click: { role: 'radio', name: 'Screen only' }, opt: true, wait: 200 }],
    finally: [
      { click: { role: 'radio', name: 'Screen only' }, opt: true, wait: 200 },
      ...CLEAR_SCENE
    ]
  },

  // P844 (loading skeleton) + P842 (idle Refresh)
  {
    id: 'up-loading',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          { loaded: false, refreshing: false, error: null, events: [] }
        ],
        wait: 350
      },
      OPEN_UPCOMING
    ],
    close: [],
    finally: CLEAR_UPCOMING
  },

  // P842 (Refreshing...) + P844 (error alert) + P846 (Schedule on) + P847 (unavailable) + P848 (empty upcoming)
  {
    id: 'up-error-unavailable-empty',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            loaded: true,
            refreshing: true,
            error: 'Could not refresh YouTube scheduled streams.',
            capabilities: YT_UNAVAILABLE_CAPS,
            events: []
          }
        ],
        wait: 350
      },
      OPEN_UPCOMING
    ],
    close: [],
    finally: CLEAR_UPCOMING
  },

  // P848 (empty past)
  {
    id: 'up-past-empty',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'past',
            loaded: true,
            refreshing: false,
            error: null,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: []
          }
        ],
        wait: 350
      },
      OPEN_UPCOMING
    ],
    close: [],
    finally: CLEAR_UPCOMING
  },

  // P842, P846, P849, P850, P851, P852, P853, P854: Full Upcoming event matrix
  {
    id: 'up-events-matrix',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            refreshing: false,
            error: null,
            lastCheckedAt: '2026-11-30T11:30:00Z',
            capabilities: BOTH_AVAILABLE_CAPS,
            events: SAMPLE_EVENTS,
            candidates: SAMPLE_CANDIDATES,
            startTargets: MATCHING_YT_TARGETS
          }
        ],
        wait: 400
      },
      OPEN_UPCOMING
    ],
    close: [],
    finally: CLEAR_UPCOMING
  },

  // P853: Use for Go Live... disabled while capturing with SESSION_LOCK_REASON
  {
    id: 'up-session-locked',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            refreshing: false,
            error: null,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[0]],
            sessionActive: true
          }
        ],
        wait: 350
      },
      OPEN_UPCOMING
    ],
    close: [],
    finally: CLEAR_UPCOMING
  },

  // P855: Kebab menu on published YouTube event
  {
    id: 'up-kebab-published',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[0]]
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'More actions for Friday Dev Stream' }, wait: 300 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P855: Kebab menu on draft event (Move to Past)
  {
    id: 'up-kebab-draft',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[3]]
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'More actions for Release Launch Draft' }, wait: 300 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P856: Cancel published event dialog
  {
    id: 'up-dialog-cancel-published',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[0]]
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'More actions for Friday Dev Stream' }, wait: 250 },
      { click: { role: 'menu-item', name: 'Cancel event' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P856: Move draft to Past? dialog
  {
    id: 'up-dialog-cancel-draft',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[3]]
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'More actions for Release Launch Draft' }, wait: 250 },
      { click: { role: 'menu-item', name: 'Move to Past' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P857: Recover candidate dialog freshly opened (Tab reaches combo-box "Event to recover")
  {
    id: 'up-dialog-recover-open',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[2]],
            candidates: SAMPLE_CANDIDATES
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'Recover' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P857: Recover candidate dialog ("Find the event YouTube created") with candidate selected
  {
    id: 'up-dialog-recover',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[2]],
            candidates: SAMPLE_CANDIDATES
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'Recover' }, wait: 350 },
      { click: { role: 'combo-box', name: 'Event to recover' }, wait: 250 },
      {
        click: {
          role: 'list-box-option',
          name: 'Uncertain Broadcast · 2026-12-07T19:00:00Z · cand-yt-1'
        },
        wait: 250
      }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P857: Recover ingest stream dialog with empty candidates ("Find the stream YouTube created")
  {
    id: 'up-dialog-recover-stream-empty',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [STREAM_RECOVERY_EVENT],
            candidates: { 'ev-yt-stream-rec': [] }
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'Recover' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P858: Use for Go Live dialog with matching YouTube OAuth destination selected
  {
    id: 'up-dialog-use-go-live',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[0]],
            startTargets: MATCHING_YT_TARGETS
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'Use for Go Live…' }, wait: 350 },
      { click: { role: 'combo-box', name: 'Livestream destination' }, wait: 250 },
      { click: { role: 'list-box-option', name: 'YouTube Main' }, wait: 250 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  },

  // P859: Use for Go Live dialog with NO matching destination -> alert + Open Setup
  {
    id: 'up-dialog-no-destination',
    open: UPCOMING_TAB,
    steps: [
      {
        cmd: [
          'destinations-upcoming-parity-seed',
          {
            view: 'upcoming',
            loaded: true,
            capabilities: BOTH_AVAILABLE_CAPS,
            events: [SAMPLE_EVENTS[5]],
            startTargets: MATCHING_YT_TARGETS
          }
        ],
        wait: 300
      },
      OPEN_UPCOMING,
      { click: { role: 'button', name: 'Use for Go Live…' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_UPCOMING
  }
]

export const ROWS = [
  // Scene Stage final 2 rows
  {
    row: 'P541',
    control: 'Open Preview (Scene stage footer)',
    kind: 'control',
    states: ['sc-stage-preview-open'],
    id: 'scene-stage-toggle-preview',
    role: 'button',
    label: '^Open Preview$'
  },
  {
    row: 'P541',
    control: 'Close Preview (Scene stage footer)',
    kind: 'control',
    states: ['sc-stage-preview-close'],
    id: 'scene-stage-toggle-preview',
    role: 'button',
    label: '^Close Preview$'
  },
  {
    row: 'P542',
    control: 'Live placement hint',
    kind: 'text',
    states: ['sc-live-placement-hint'],
    role: 'label',
    label: '^Changes apply to your stream when you let go\\.$'
  },

  // Destinations Upcoming View (16 rows: P842, P844, P846-P859)
  // P841, P843, P845 (Windows): the page's header and last check, its Upcoming / Past tabs, and a section per platform
  // with its count. The Upcoming tab shares its name with the page tab above it, so the Past tab is the one named.
  {
    row: 'P841',
    control: 'Header "Upcoming streams"',
    kind: 'text',
    states: ['up-events-matrix'],
    role: 'heading',
    label: '^Upcoming streams$'
  },
  {
    row: 'P841',
    control: 'Header "Past streams"',
    kind: 'text',
    states: ['up-past-empty'],
    role: 'heading',
    label: '^Past streams$'
  },
  {
    row: 'P841',
    control: 'Last checked',
    kind: 'text',
    states: ['up-events-matrix'],
    label: '^Last checked '
  },
  {
    row: 'P843',
    control: 'Tab "Past"',
    kind: 'control',
    states: ['up-events-matrix'],
    role: 'tab',
    label: '^Past$'
  },
  {
    row: 'P845',
    control: 'Section "YouTube"',
    kind: 'text',
    states: ['up-events-matrix'],
    role: 'heading',
    label: '^YouTube$'
  },
  {
    row: 'P845',
    control: 'Section "X"',
    kind: 'text',
    states: ['up-events-matrix'],
    role: 'heading',
    label: '^X$'
  },
  {
    row: 'P842',
    control: 'Refresh button (idle)',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'upcoming-refresh',
    role: 'button',
    label: '^Refresh$'
  },
  {
    row: 'P842',
    control: 'Refreshing button (busy)',
    kind: 'text',
    states: ['up-error-unavailable-empty'],
    id: 'upcoming-refresh',
    role: 'button',
    label: '^Refreshing…$'
  },
  {
    row: 'P844',
    control: 'Loading skeleton status',
    kind: 'text',
    states: ['up-loading'],
    id: 'upcoming-loading-status',
    role: 'status',
    label: '^Loading upcoming streams…$'
  },
  {
    row: 'P844',
    control: 'Top-level error alert',
    kind: 'text',
    states: ['up-error-unavailable-empty'],
    id: 'upcoming-error',
    role: 'alert',
    label: 'Could not refresh YouTube scheduled streams'
  },
  {
    row: 'P846',
    control: 'Schedule on YouTube button',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'schedule-on-youtube',
    role: 'button',
    label: '^Schedule on YouTube$'
  },
  {
    row: 'P846',
    control: 'Schedule on X button',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'schedule-on-x',
    role: 'button',
    label: '^Schedule on X$'
  },
  {
    row: 'P847',
    control: 'Unavailable reason line',
    kind: 'text',
    states: ['up-error-unavailable-empty'],
    role: 'label',
    label:
      'Connect a YouTube account in Setup to schedule\\. Drafts for connected accounts stay available\\.'
  },
  {
    row: 'P848',
    control: 'No upcoming YouTube events empty state',
    kind: 'text',
    states: ['up-error-unavailable-empty'],
    role: 'label',
    label: '^No upcoming YouTube events\\.$'
  },
  {
    row: 'P848',
    control: 'No past YouTube events empty state',
    kind: 'text',
    states: ['up-past-empty'],
    role: 'label',
    label: '^No past YouTube events\\.$'
  },
  {
    row: 'P848',
    control: 'No past X broadcasts empty state',
    kind: 'text',
    states: ['up-past-empty'],
    role: 'label',
    label: '^No past X broadcasts\\.$'
  },
  {
    row: 'P849',
    control: 'Event row thumbnail image',
    kind: 'text',
    states: ['up-events-matrix'],
    id: 'event-thumb-ev-yt-scheduled',
    role: 'image',
    label: '^Upcoming stream thumbnail$'
  },
  {
    row: 'P849',
    control: 'Event row title',
    kind: 'text',
    states: ['up-events-matrix'],
    id: 'event-title-ev-yt-scheduled',
    role: 'label',
    label: '^Friday Dev Stream$'
  },
  {
    row: 'P849',
    control: 'Event row privacy badge',
    kind: 'text',
    states: ['up-events-matrix'],
    role: 'label',
    label: '^Unlisted$'
  },
  {
    row: 'P849',
    control: 'Event row On air live badge',
    kind: 'text',
    states: ['up-events-matrix'],
    role: 'label',
    label: '^On air$'
  },
  {
    row: 'P850',
    control: 'Event error alert with thumbnail upload prefix',
    kind: 'text',
    states: ['up-events-matrix'],
    id: 'event-error-ev-yt-thumb-err',
    role: 'alert',
    label: 'Event created; thumbnail upload failed\\. YouTube rejected the thumbnail size\\.'
  },
  {
    row: 'P850',
    control: 'Updating event status line',
    kind: 'text',
    states: ['up-events-matrix'],
    id: 'event-updating-ev-yt-thumb-err',
    role: 'status',
    label: '^Updating event…$'
  },
  {
    row: 'P851',
    control: 'Retry thumbnail button',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'retry-thumbnail-ev-yt-thumb-err',
    role: 'button',
    label: '^Retry thumbnail$'
  },
  {
    row: 'P852',
    control: 'Recover button',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'recover-ev-yt-uncertain',
    role: 'button',
    label: '^Recover$'
  },
  {
    row: 'P853',
    control: 'Use for Go Live button',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'use-for-go-live-ev-yt-scheduled',
    role: 'button',
    label: '^Use for Go Live…$'
  },
  {
    row: 'P853',
    control: 'Use for Go Live button disabled while capturing',
    kind: 'text',
    states: ['up-session-locked'],
    id: 'use-for-go-live-ev-yt-scheduled',
    role: 'button',
    label: '^Use for Go Live…$'
  },
  {
    row: 'P854',
    control: 'Schedule draft button',
    kind: 'control',
    states: ['up-events-matrix'],
    id: 'schedule-draft-ev-yt-draft',
    role: 'button',
    label: '^Schedule this draft on YouTube$'
  },
  {
    row: 'P855',
    control: 'Kebab menu trigger',
    kind: 'control',
    states: ['up-events-matrix'],
    role: 'button',
    label: '^More actions for Friday Dev Stream$'
  },
  {
    row: 'P855',
    control: 'Kebab menu Edit item',
    kind: 'text',
    states: ['up-kebab-published'],
    role: 'menu-item',
    label: '^Edit…$'
  },
  {
    row: 'P855',
    control: 'Kebab menu Duplicate item',
    kind: 'text',
    states: ['up-kebab-published'],
    role: 'menu-item',
    label: '^Duplicate$'
  },
  {
    row: 'P855',
    control: 'Kebab menu Copy link item',
    kind: 'text',
    states: ['up-kebab-published'],
    role: 'menu-item',
    label: '^Copy link$'
  },
  {
    row: 'P855',
    control: 'Kebab menu Open on YouTube item',
    kind: 'text',
    states: ['up-kebab-published'],
    role: 'menu-item',
    label: '^Open on YouTube$'
  },
  {
    row: 'P855',
    control: 'Kebab menu Cancel event item',
    kind: 'text',
    states: ['up-kebab-published'],
    role: 'menu-item',
    label: '^Cancel event$'
  },
  {
    row: 'P855',
    control: 'Kebab menu Move to Past draft item',
    kind: 'text',
    states: ['up-kebab-draft'],
    role: 'menu-item',
    label: '^Move to Past$'
  },
  {
    row: 'P856',
    control: 'Cancel published event dialog',
    kind: 'control',
    states: ['up-dialog-cancel-published'],
    id: 'scheduled-cancel-confirm',
    role: 'button',
    label: '^Cancel event$'
  },
  {
    row: 'P856',
    control: 'Move draft to Past dialog',
    kind: 'control',
    states: ['up-dialog-cancel-draft'],
    id: 'scheduled-cancel-confirm',
    role: 'button',
    label: '^Move to Past$'
  },
  {
    row: 'P857',
    control: 'Recover event dialog candidate select',
    kind: 'control',
    states: ['up-dialog-recover-open'],
    role: 'combo-box',
    label: '^Event to recover$'
  },
  {
    row: 'P857',
    control: 'Recover event dialog Use selected candidate button',
    kind: 'control',
    states: ['up-dialog-recover'],
    id: 'scheduled-recover-use',
    role: 'button',
    label: '^Use selected candidate$'
  },
  {
    row: 'P857',
    control: 'Recover stream dialog ingest select (empty)',
    kind: 'text',
    states: ['up-dialog-recover-stream-empty'],
    role: 'combo-box',
    label: '^Ingest stream to recover$'
  },
  {
    row: 'P858',
    control: 'Use for Go Live dialog destination select',
    kind: 'control',
    states: ['up-dialog-use-go-live'],
    role: 'combo-box',
    label: '^Livestream destination$'
  },
  {
    row: 'P858',
    control: 'Use for Go Live dialog Use saved event button',
    kind: 'control',
    states: ['up-dialog-use-go-live'],
    id: 'scheduled-start-use',
    role: 'button',
    label: '^Use saved event$'
  },
  {
    row: 'P859',
    control: 'No destination signs in alert',
    kind: 'text',
    states: ['up-dialog-no-destination'],
    id: 'upcoming-no-destination',
    role: 'status',
    label: '^No X destination signs in as @orcdev$'
  },
  {
    row: 'P859',
    control: 'No destination Open Setup button',
    kind: 'control',
    states: ['up-dialog-no-destination'],
    id: 'upcoming-open-setup',
    role: 'button',
    label: '^Open Setup$'
  }
]
