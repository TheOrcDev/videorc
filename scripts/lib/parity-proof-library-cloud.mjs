// Parity proof scenarios and rows for Library player/markers, Library Cloud,
// and Output Cloud Clips (P1352-P1377). Uses local debug-only seeded state via
// `studio-library-cloud-parity-seed` so no cloud network traffic is ever sent.

const libraryTab = { tab: 'library' }
const outputTab = { tab: 'recording' }
const OPEN_CLOUD_TAB = { click: { name: 'Cloud', role: 'tab' }, wait: 350 }
// The cloud row's menu trigger, reached by Tab in the populated list (P1369's items are walked with arrows).
const TRIGGER = { state: 'library-cloud-populated', label: 'Cloud recording actions' }
const OPEN_LOCAL_TAB = { click: { name: 'Local', role: 'tab' }, wait: 300 }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }

const CLEAR_SEED = [{ cmd: ['studio-library-cloud-parity-seed', { clear: true }], wait: 250 }]

const CLOSE_DIALOG = [
  { click: { name: 'Close', role: 'button' }, opt: true, wait: 250 },
  { key: 'Escape', wait: 250 }
]

const OPEN_MARKERS_DIALOG = [
  OPEN_LOCAL_TAB,
  { click: { name: 'Session actions', role: 'button' }, wait: 350 },
  { click: { name: 'Markers', role: 'menu-item' }, wait: 450 }
]

const READY_PLAYER_SEED = {
  ready: true,
  durationMs: 120000,
  positionMs: 15000,
  playing: false,
  muted: false,
  markers: [
    {
      id: 'smoke-m-1',
      sessionId: 'smoke-session',
      atSeconds: 10,
      label: 'Intro hook',
      source: 'manual',
      createdAt: '2026-11-01T12:00:10Z',
      revision: 1
    },
    {
      id: 'smoke-m-2',
      sessionId: 'smoke-session',
      atSeconds: 60,
      label: 'Demo part 1',
      source: 'voice',
      createdAt: '2026-11-01T12:01:00Z',
      revision: 1
    },
    {
      id: 'smoke-m-3',
      sessionId: 'smoke-session',
      atSeconds: 61,
      label: 'Demo part 2',
      source: 'manual',
      createdAt: '2026-11-01T12:01:01Z',
      revision: 1
    }
  ],
  markersHasMore: true
}

const REC_DOWNLOADED = {
  id: 'rec-downloaded',
  showId: 'show-smoke-1',
  takeId: 'take-iso-1',
  associationKnown: true,
  liveIntervalIds: ['iv-1'],
  availability: 'available',
  localSessionId: 'local-session-1',
  orientation: 'h',
  startedAt: '2026-11-29T18:00:00Z',
  expiresAt: '2026-12-29T18:00:00Z',
  seconds: 1840,
  bytes: 536870912,
  format: 'segments'
}

const REC_IN_CLOUD = {
  id: 'rec-in-cloud',
  showId: 'show-smoke-1',
  takeId: 'take-iso-2',
  associationKnown: true,
  liveIntervalIds: [],
  availability: 'available',
  orientation: 'v',
  startedAt: '2026-11-28T16:00:00Z',
  expiresAt: '2026-12-28T16:00:00Z',
  seconds: 920,
  bytes: 268435456,
  format: 'segments'
}

const REC_DOWNLOADING = {
  id: 'rec-downloading',
  showId: 'show-smoke-1',
  takeId: 'take-dl-3',
  associationKnown: true,
  liveIntervalIds: ['iv-2', 'iv-3'],
  availability: 'available',
  orientation: 'h',
  startedAt: '2026-11-27T14:00:00Z',
  expiresAt: '2026-12-27T14:00:00Z',
  seconds: 600,
  bytes: 134217728,
  format: 'segments'
}

const REC_FAILED = {
  id: 'rec-failed',
  showId: 'show-smoke-1',
  takeId: 'take-fail-4',
  associationKnown: false,
  availability: 'available',
  orientation: 'h',
  startedAt: '2026-11-26T12:00:00Z',
  expiresAt: '2026-12-26T12:00:00Z',
  seconds: 300,
  bytes: 67108864,
  format: 'segments'
}

const REC_ON_WEB = {
  id: 'rec-web',
  showId: 'show-smoke-1',
  takeId: 'take-web-5',
  associationKnown: true,
  liveIntervalIds: ['iv-4', 'iv-5', 'iv-6'],
  availability: 'available',
  orientation: 'h',
  startedAt: '2026-11-25T10:00:00Z',
  expiresAt: '2026-12-25T10:00:00Z',
  seconds: 420,
  bytes: 100663296,
  format: 'mp4'
}

const POPULATED_CLOUD_SEED = {
  signedIn: true,
  activeShowId: 'show-smoke-1',
  recordings: [REC_DOWNLOADED, REC_IN_CLOUD, REC_DOWNLOADING, REC_FAILED, REC_ON_WEB],
  downloads: [
    {
      jobId: 'job-done-1',
      recordingId: 'rec-downloaded',
      state: 'done',
      localSessionId: 'local-session-1'
    },
    {
      jobId: 'job-run-3',
      recordingId: 'rec-downloading',
      state: 'running',
      doneSegments: 4,
      totalSegments: 10
    },
    {
      jobId: 'job-fail-4',
      recordingId: 'rec-failed',
      state: 'failed',
      error: 'The recording download stopped. Try again.'
    }
  ],
  cloudMarkers: {
    showId: 'show-smoke-1',
    clips: {
      available: true,
      enabled: true,
      generation: 'gen-smoke-1',
      state: 'ready',
      reason: 'Cloud Clips active.'
    },
    marks: [
      {
        id: 'cm-1',
        showId: 'show-smoke-1',
        atSeconds: 75,
        kind: 'clip',
        label: 'Big announcement',
        source: 'voice',
        target: { takeIds: ['take-iso-1'] }
      },
      {
        id: 'cm-2',
        showId: 'show-smoke-1',
        atSeconds: 140,
        kind: 'marker',
        label: 'Q&A start',
        source: 'manual',
        target: { takeIds: [] }
      }
    ]
  },
  isoTakes: [
    {
      takeId: 'take-iso-1',
      running: false,
      actionLabel: 'Import separate files',
      rows: [
        {
          entryId: 'guest-cam',
          title: 'Alex camera',
          context: 'Guest camera · 1080p',
          bytes: 125829120,
          partial: true,
          overlap: false,
          layoutUnknown: false,
          localSessionId: 'local-session-1'
        },
        {
          entryId: 'guest-mic',
          title: 'Alex audio',
          context: 'Guest microphone',
          bytes: 18874368,
          partial: false,
          overlap: true,
          layoutUnknown: false,
          statusLabel: 'Downloading 45%',
          statusTone: 'active'
        },
        {
          entryId: 'host-cam',
          title: 'Host camera',
          context: 'Host camera',
          bytes: 94371840,
          partial: false,
          overlap: false,
          layoutUnknown: true,
          statusLabel: 'Saved',
          statusTone: 'ok',
          localSessionId: 'should-not-open'
        }
      ]
    },
    {
      takeId: 'take-iso-2',
      running: true,
      jobId: 'iso-job-2',
      rows: [
        {
          entryId: 'guest-screen',
          title: 'Guest screen',
          context: 'Screen share',
          bytes: 62914560,
          partial: false,
          overlap: false,
          layoutUnknown: false,
          statusLabel: 'Importing…',
          statusTone: 'active'
        }
      ]
    }
  ],
  archive: {
    showId: 'show-smoke-1',
    available: true,
    reason: 'Ready to archive the open cloud room.',
    jobs: [
      {
        id: 'arch-copy-1',
        showId: 'show-smoke-1',
        state: 'copying',
        reason: 'Copying cloud program segments.',
        bytes: 12582912,
        segments: 14,
        localSessionId: null
      },
      {
        id: 'arch-int-2',
        showId: 'show-smoke-1',
        state: 'interrupted',
        reason: 'Connection paused before final segment.',
        bytes: 4194304,
        segments: 5,
        localSessionId: null
      }
    ]
  }
}

const CLOUD_CLIPS_SEED = {
  showId: 'show-smoke-1',
  status: {
    available: true,
    enabled: false,
    generation: null,
    state: 'off',
    reason: 'Cloud Clips is ready to enable for this room.'
  },
  jobs: [
    {
      id: 'clip-job-1',
      showId: 'show-smoke-1',
      markerId: 'cm-1',
      state: 'downloading',
      reason: 'Downloading clip segments.'
    },
    {
      id: 'clip-job-2',
      showId: 'show-smoke-1',
      markerId: 'cm-2',
      state: 'interrupted',
      reason: 'Network interrupted while saving.'
    }
  ]
}

// Clips on for the room (generation gen-1), with one job of each kind: running (Cancel clip), interrupted (Retry clip,
// Discard staging files), complete (Dismiss job) and cancelled (Discard staging files).
const CLOUD_CLIPS_ON_SEED = {
  showId: 'show-smoke-1',
  status: {
    available: true,
    enabled: true,
    generation: 'gen-1',
    state: 'buffering',
    reason: 'Cloud Clips is buffering the program.'
  },
  jobs: [
    {
      id: 'clip-job-1',
      showId: 'show-smoke-1',
      markerId: 'cm-1',
      state: 'downloading',
      reason: 'Downloading clip segments.'
    },
    {
      id: 'clip-job-2',
      showId: 'show-smoke-1',
      markerId: 'cm-2',
      state: 'interrupted',
      reason: 'Network interrupted while saving.'
    },
    {
      id: 'clip-job-3',
      showId: 'show-smoke-1',
      markerId: 'cm-3',
      state: 'complete',
      reason: 'Saved to Library.'
    }
  ]
}
const CLOUD_CLIPS_ON = [
  { cmd: ['studio-library-cloud-parity-seed', { cloudClips: CLOUD_CLIPS_ON_SEED }], wait: 350 },
  { scroll: { dy: 650 }, wait: 250 }
]

// P1353 (gap B5): the player proven by its picture, not its tree. A real take of the test pattern, recorded once a run
// (the first look) and long enough to still play through both reads, opened in the Library's player like a person does
// (its row's Session actions, then Markers) and played; the runner reads the slot twice (`picture`) through
// `session-player-sample`, and the row fails a black slot or a picture that did not move. macOS and Windows: the window
// capture isn't written for Linux yet (plan 260 gap 3), where the line is still read from the tree.
const PICTURE_TAKE_MS = 9000
const RECORD_PICTURE_TAKE = [
  { cmd: ['enable-synthetic-source', { settleMs: 1000 }], firstLook: true, wait: 500 },
  { cmd: ['studio-record', { timeoutMs: 30000 }], firstLook: true, wait: PICTURE_TAKE_MS },
  { cmd: ['studio-stop', { timeoutMs: 60000 }], firstLook: true, wait: 2500 },
  { cmd: ['open-tab', libraryTab], firstLook: true, wait: 1200 }
]

export const SCENARIOS = [
  {
    id: 'library-player-picture',
    open: libraryTab,
    platforms: ['darwin', 'win32'],
    picture: { samples: 2, gapMs: 1200 },
    steps: [
      ...RECORD_PICTURE_TAKE,
      ...OPEN_MARKERS_DIALOG,
      // The player opens the take before Play is enabled.
      { gone: 'Loading recording…', timeoutMs: 15000 },
      { click: { name: 'Play', role: 'button' }, wait: 1500 }
    ],
    close: CLOSE_DIALOG
  },
  // Library player and markers (P1352-P1361)
  {
    id: 'library-player-markers-ready',
    open: libraryTab,
    steps: [
      { cmd: ['studio-library-cloud-parity-seed', { player: READY_PLAYER_SEED }], wait: 300 },
      ...OPEN_MARKERS_DIALOG
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'library-player-controls-and-keys',
    open: libraryTab,
    steps: [
      { cmd: ['studio-library-cloud-parity-seed', { player: READY_PLAYER_SEED }], wait: 300 },
      ...OPEN_MARKERS_DIALOG,
      { click: { name: 'Play', role: 'button' }, wait: 250 },
      { click: { name: 'Mute', role: 'button' }, wait: 250 },
      { cmd: ['ui-focus', { role: 'group', label: 'Recording player' }], wait: 200 },
      { key: 'Home', wait: 200 },
      { key: 'ArrowRight', wait: 250 },
      { click: { name: '2 markers near 1:00', role: 'button' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }, ...CLOSE_DIALOG],
    finally: CLEAR_SEED
  },
  // P1359: the marker cluster's menu, walked with arrows. Play and Mute are never pressed (the player is a synthetic
  // seed with no media).
  {
    id: 'library-player-cluster-menu',
    open: libraryTab,
    menuWalk: 4,
    steps: [
      { cmd: ['studio-library-cloud-parity-seed', { player: READY_PLAYER_SEED }], wait: 300 },
      ...OPEN_MARKERS_DIALOG,
      { click: { name: '2 markers near 1:00', role: 'button' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }, ...CLOSE_DIALOG],
    finally: CLEAR_SEED
  },
  {
    id: 'library-player-marker-edit-delete',
    open: libraryTab,
    steps: [
      { cmd: ['studio-library-cloud-parity-seed', { player: READY_PLAYER_SEED }], wait: 300 },
      ...OPEN_MARKERS_DIALOG,
      { click: { name: 'Load more markers', role: 'button' }, wait: 300 },
      { click: { name: 'Rename Intro hook', role: 'button' }, wait: 300 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Marker title', value: 'Opening hook' }],
        wait: 250
      },
      { key: 'Enter', wait: 300 },
      { click: { name: 'Delete Demo part 2', role: 'button' }, wait: 350 }
    ],
    close: [{ click: { name: 'Undo', role: 'button' }, opt: true, wait: 250 }, ...CLOSE_DIALOG],
    finally: CLEAR_SEED
  },
  {
    id: 'library-player-error',
    open: libraryTab,
    steps: [
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            player: {
              ready: false,
              error: "Couldn't play this recording.",
              markersEmpty: true
            }
          }
        ],
        wait: 300
      },
      ...OPEN_MARKERS_DIALOG
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'library-markers-error',
    open: libraryTab,
    steps: [
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            player: {
              ready: true,
              durationMs: 120000,
              positionMs: 15000,
              markersError: "The markers list couldn't be read."
            }
          }
        ],
        wait: 300
      },
      ...OPEN_MARKERS_DIALOG
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },

  // Library -> Cloud states (P1362-P1374)
  {
    id: 'library-cloud-signed-out',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      { cmd: ['studio-library-cloud-parity-seed', { cloud: { signedIn: false } }], wait: 350 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-loading',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: ['studio-library-cloud-parity-seed', { cloud: { signedIn: true, loading: true } }],
        wait: 350
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-error',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          { cloud: { signedIn: true, error: "Couldn't load your cloud recordings." } }
        ],
        wait: 350
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-empty',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: ['studio-library-cloud-parity-seed', { cloud: { signedIn: true, recordings: [] } }],
        wait: 350
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-populated',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      { cmd: ['studio-library-cloud-parity-seed', { cloud: POPULATED_CLOUD_SEED }], wait: 400 },
      SCROLL_TOP,
      { cmd: ['ui-focus', { role: 'group', label: 'Cloud recordings' }], wait: 200 },
      { key: 'ArrowDown', wait: 250 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-archive',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            cloud: {
              ...POPULATED_CLOUD_SEED,
              recordings: [REC_DOWNLOADED],
              isoTakes: []
            }
          }
        ],
        wait: 400
      },
      { scroll: { dy: 600 }, wait: 250 },
      { click: { name: 'Vertical', role: 'button' }, wait: 250 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-menu-downloaded',
    menuWalk: 8,
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            cloud: {
              signedIn: true,
              activeShowId: 'show-smoke-1',
              recordings: [REC_DOWNLOADED],
              downloads: [
                {
                  jobId: 'job-done-1',
                  recordingId: 'rec-downloaded',
                  state: 'done',
                  localSessionId: 'local-session-1'
                }
              ]
            }
          }
        ],
        wait: 350
      },
      SCROLL_TOP,
      { click: { name: 'Cloud recording actions', role: 'button' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-menu-in-cloud',
    menuWalk: 8,
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            cloud: {
              signedIn: true,
              activeShowId: 'show-smoke-1',
              recordings: [REC_IN_CLOUD]
            }
          }
        ],
        wait: 350
      },
      SCROLL_TOP,
      { click: { name: 'Cloud recording actions', role: 'button' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-menu-failed',
    menuWalk: 8,
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            cloud: {
              signedIn: true,
              activeShowId: 'show-smoke-1',
              recordings: [REC_FAILED],
              downloads: [
                {
                  jobId: 'job-fail-4',
                  recordingId: 'rec-failed',
                  state: 'failed',
                  error: 'The recording download stopped. Try again.'
                }
              ]
            }
          }
        ],
        wait: 350
      },
      SCROLL_TOP,
      { click: { name: 'Cloud recording actions', role: 'button' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-menu-downloading',
    menuWalk: 8,
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            cloud: {
              signedIn: true,
              activeShowId: 'show-smoke-1',
              recordings: [REC_DOWNLOADING],
              downloads: [
                {
                  jobId: 'job-run-3',
                  recordingId: 'rec-downloading',
                  state: 'running',
                  doneSegments: 4,
                  totalSegments: 10
                }
              ]
            }
          }
        ],
        wait: 350
      },
      SCROLL_TOP,
      { click: { name: 'Cloud recording actions', role: 'button' }, wait: 350 }
    ],
    close: [{ key: 'Escape', wait: 200 }],
    finally: CLEAR_SEED
  },
  {
    id: 'library-cloud-markers-dialog',
    open: libraryTab,
    steps: [
      OPEN_CLOUD_TAB,
      { cmd: ['studio-library-cloud-parity-seed', { cloud: POPULATED_CLOUD_SEED }], wait: 350 },
      SCROLL_TOP,
      { click: { name: 'Show markers', role: 'button' }, wait: 400 }
    ],
    close: [{ key: 'Escape', wait: 250 }],
    finally: CLEAR_SEED
  },

  // Output page -> Cloud Clips (P1375-P1377)
  {
    id: 'output-cloud-clips-ready',
    open: outputTab,
    steps: [
      { cmd: ['studio-library-cloud-parity-seed', { cloudClips: CLOUD_CLIPS_SEED }], wait: 350 },
      { scroll: { dy: 650 }, wait: 250 }
    ],
    finally: CLEAR_SEED
  },
  // P667, P668: Clips on, with each job's buttons.
  { id: 'output-cloud-clips-on', open: outputTab, steps: CLOUD_CLIPS_ON, finally: CLEAR_SEED },
  // P668: a clip action that failed (the seed's error, the words a refused action leaves): the error alert.
  {
    id: 'output-cloud-clips-failed',
    open: outputTab,
    steps: [
      {
        cmd: [
          'studio-library-cloud-parity-seed',
          {
            cloudClips: {
              ...CLOUD_CLIPS_ON_SEED,
              error:
                'The clip action could not finish. Check the current buffer and job status before retrying.'
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 650 }, wait: 250 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'output-cloud-clips-active',
    open: outputTab,
    steps: [
      { cmd: ['studio-library-cloud-parity-seed', { cloudClips: CLOUD_CLIPS_SEED }], wait: 350 },
      { scroll: { dy: 650 }, wait: 250 },
      { click: { name: 'Vertical', role: 'button' }, wait: 250 },
      { click: { name: 'Enable cloud Clips', role: 'button' }, wait: 300 }
    ],
    finally: CLEAR_SEED
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // Library player, markers and cloud markers (P1352-P1363)
  {
    row: 'P1352',
    title: 'Dialog "Markers · {title}"',
    kind: 'text',
    states: ['library-player-markers-ready'],
    label: '^Markers · ',
    role: 'dialog'
  },
  {
    row: 'P1353',
    title: '"Recording player" video slot plays a lit, moving picture',
    kind: 'text',
    states: ['library-player-picture'],
    label: '^Recording player$',
    role: 'group',
    picture: true,
    platforms: ['darwin', 'win32']
  },
  {
    row: 'P1353',
    title: '"Recording player" video slot (tree only: no window capture on Linux yet)',
    kind: 'text',
    states: ['library-player-markers-ready'],
    label: '^Recording player$',
    role: 'group',
    platforms: ['linux']
  },
  {
    row: 'P1354',
    title: '"Play" button when paused',
    kind: 'control',
    states: ['library-player-markers-ready'],
    label: '^Play$',
    role: 'button'
  },
  {
    row: 'P1354',
    title: '"Pause" button after clicking Play',
    kind: 'control',
    states: ['library-player-controls-and-keys'],
    label: '^Pause$',
    role: 'button'
  },
  {
    row: 'P1355',
    title: '"Playhead" slider',
    kind: 'control',
    states: ['library-player-markers-ready'],
    label: '^Playhead: 0:15 of 2:00$',
    role: 'slider'
  },
  {
    row: 'P1356',
    title: '"Mute" button',
    kind: 'control',
    states: ['library-player-markers-ready'],
    label: '^Mute$',
    role: 'button'
  },
  {
    row: 'P1356',
    title: '"Unmute" button after clicking Mute',
    kind: 'control',
    states: ['library-player-controls-and-keys'],
    label: '^Unmute$',
    role: 'button'
  },
  {
    row: 'P1357',
    title: 'Player keys Home + ArrowRight seek playhead to 0:05',
    kind: 'control',
    states: ['library-player-controls-and-keys'],
    label: '^Playhead: 0:05 of 2:00$',
    role: 'slider'
  },
  {
    row: 'P1358',
    title: 'Player error "Try again"',
    kind: 'control',
    states: ['library-player-error'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1358',
    title: 'Player error "Open in default player"',
    kind: 'control',
    states: ['library-player-error'],
    label: '^Open in default player$',
    role: 'button'
  },
  {
    row: 'P1358',
    title: 'Player error "Show in Finder"',
    kind: 'control',
    states: ['library-player-error'],
    label: '^Show in (Finder|Explorer|folder)$',
    role: 'button'
  },
  {
    row: 'P1359',
    title: '"Marker timeline" group',
    kind: 'text',
    states: ['library-player-markers-ready'],
    label: '^Marker timeline$',
    role: 'group'
  },
  {
    row: 'P1359',
    title: 'Single marker pin button',
    kind: 'control',
    states: ['library-player-markers-ready'],
    label: 'Intro hook',
    role: 'button'
  },
  {
    row: 'P1359',
    title: 'Cluster dropdown menu items',
    kind: 'menu-item',
    states: ['library-player-cluster-menu'],
    label: '^1:00 · Demo part 1$',
    role: 'menu-item',
    trigger: { state: 'library-player-markers-ready', label: '2 markers near 1:00' }
  },
  {
    row: 'P1360',
    title: '"Saved markers" list',
    kind: 'text',
    states: ['library-player-markers-ready'],
    label: '^Saved markers$'
  },
  {
    row: 'P1360',
    title: 'Renamed marker persists after Enter',
    kind: 'control',
    states: ['library-player-marker-edit-delete'],
    label: '^Rename Opening hook$',
    role: 'button'
  },
  {
    row: 'P1360',
    title: 'Deleted marker shows "Undo" toast button',
    kind: 'text',
    states: ['library-player-marker-edit-delete'],
    label: '^Undo$',
    role: 'button'
  },
  {
    row: 'P1361',
    title: '"Load more markers" button',
    kind: 'control',
    states: ['library-player-markers-ready'],
    label: '^Load more markers$',
    role: 'button'
  },
  {
    row: 'P1361',
    title: 'Loaded page-2 marker after "Load more markers"',
    kind: 'control',
    states: ['library-player-marker-edit-delete'],
    label: '^Rename Outro$',
    role: 'button'
  },
  {
    row: 'P1361',
    title: 'Empty state "No markers yet"',
    kind: 'text',
    states: ['library-player-error'],
    label: '^No markers yet$',
    role: 'group'
  },
  {
    row: 'P1361',
    title: 'Markers error alert + "Try again"',
    kind: 'control',
    states: ['library-markers-error'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1362',
    title: '"Show markers" dialog',
    kind: 'text',
    states: ['library-cloud-markers-dialog'],
    label: '^Show markers$',
    role: 'dialog'
  },
  {
    row: 'P1363',
    title: 'Cloud marker "Save clip" button',
    kind: 'control',
    states: ['library-cloud-markers-dialog'],
    label: '^Save clip$',
    role: 'button'
  },
  {
    row: 'P1363',
    title: 'Cloud marker "Remove" button',
    kind: 'control',
    states: ['library-cloud-markers-dialog'],
    label: '^Remove$',
    role: 'button'
  },
  {
    row: 'P1363',
    title: 'Cloud markers "Refresh" button',
    kind: 'control',
    states: ['library-cloud-markers-dialog'],
    label: '^Refresh$',
    role: 'button'
  },

  // Library -> Cloud (P1364-P1374)
  {
    row: 'P1364',
    title: 'Header "Cloud recordings"',
    kind: 'text',
    states: ['library-cloud-populated'],
    label: '^Cloud recordings$',
    role: 'label'
  },
  {
    row: 'P1364',
    title: 'Header "Refresh" button',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Refresh$',
    role: 'button'
  },
  {
    row: 'P1364',
    title: 'Header "Show markers" button',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Show markers$',
    role: 'button'
  },
  {
    row: 'P1365',
    title: 'Sign-in lock "Sign in to see your cloud recordings."',
    kind: 'text',
    states: ['library-cloud-signed-out'],
    label: '^Sign in to see your cloud recordings\\.$'
  },
  {
    row: 'P1366',
    title: 'Loading state "Loading cloud recordings…"',
    kind: 'text',
    states: ['library-cloud-loading'],
    label: '^Loading cloud recordings…$'
  },
  {
    row: 'P1366',
    title: 'Error state "Try again" button',
    kind: 'control',
    states: ['library-cloud-error'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1366',
    title: 'Empty state "No cloud recordings yet"',
    kind: 'text',
    states: ['library-cloud-empty'],
    label: '^No cloud recordings yet$',
    role: 'group'
  },
  {
    row: 'P1367',
    title: '"Cloud recordings" grid with deletion date ("Kept until")',
    kind: 'text',
    states: ['library-cloud-populated'],
    label: 'Kept until',
    role: 'list-item'
  },
  {
    row: 'P1368',
    title: 'Row primary button "Open in Library"',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Open in Library$',
    role: 'button'
  },
  {
    row: 'P1368',
    title: 'Row primary button "Download"',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Download$',
    role: 'button'
  },
  {
    row: 'P1368',
    title: 'Row primary button "Cancel download"',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Cancel download$',
    role: 'button'
  },
  {
    row: 'P1368',
    title: 'Row primary button "Try again"',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1368',
    title: 'Row primary button "Open on videorc.com"',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Open on videorc\\.com$',
    role: 'button'
  },
  {
    row: 'P1369',
    title: 'Menu "Open in Library"',
    kind: 'menu-item',
    states: ['library-cloud-menu-downloaded'],
    label: '^Open in Library$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1369',
    title: 'Menu "Show in Finder"',
    kind: 'menu-item',
    states: ['library-cloud-menu-downloaded'],
    label: '^Show in (Finder|Explorer|folder)$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1369',
    title: 'Menu "Open on videorc.com"',
    kind: 'menu-item',
    states: ['library-cloud-menu-downloaded'],
    label: '^Open on videorc\\.com$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1369',
    title: 'Menu "Show markers"',
    kind: 'menu-item',
    states: ['library-cloud-menu-downloaded'],
    label: '^Show markers$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1369',
    title: 'Menu "Download to Library"',
    kind: 'menu-item',
    states: ['library-cloud-menu-in-cloud'],
    label: '^Download to Library$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1369',
    title: 'Menu "Try the download again"',
    kind: 'menu-item',
    states: ['library-cloud-menu-failed'],
    label: '^Try the download again$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1369',
    title: 'Menu "Cancel download"',
    kind: 'menu-item',
    states: ['library-cloud-menu-downloading'],
    label: '^Cancel download$',
    role: 'menu-item',
    trigger: TRIGGER
  },
  {
    row: 'P1370',
    title: 'Footer count and total size',
    kind: 'text',
    states: ['library-cloud-populated'],
    label: '^5 cloud recordings · ',
    role: 'label'
  },
  {
    row: 'P1371',
    title: 'ISO "Separate files" section + "Import separate files"',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Import separate files$',
    role: 'button'
  },
  {
    row: 'P1371',
    title: 'ISO running import "Cancel" button',
    kind: 'control',
    states: ['library-cloud-populated'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P1372',
    title: 'ISO file row status dot ("Downloading 45%")',
    kind: 'text',
    states: ['library-cloud-populated'],
    label: '^Downloading 45%$'
  },
  {
    row: 'P1372',
    title: 'ISO file row "Saved" status dot on layout-unknown host camera',
    kind: 'text',
    states: ['library-cloud-populated'],
    label: '^Saved$'
  },
  {
    row: 'P1373',
    title: '"Local program archive" "Horizontal" toggle',
    kind: 'control',
    states: ['library-cloud-archive'],
    label: '^Horizontal$',
    role: 'button'
  },
  {
    row: 'P1373',
    title: '"Local program archive" "Vertical" toggle',
    kind: 'control',
    states: ['library-cloud-archive'],
    label: '^Vertical$',
    role: 'button'
  },
  {
    row: 'P1373',
    title: '"Enable local archive" button',
    kind: 'text',
    states: ['library-cloud-archive'],
    label: '^Enable local archive$',
    role: 'button'
  },
  {
    row: 'P1374',
    title: '"Stop archive" button',
    kind: 'control',
    states: ['library-cloud-archive'],
    label: '^Stop archive$',
    role: 'button'
  },
  {
    row: 'P1374',
    title: '"Cancel archive" button',
    kind: 'control',
    states: ['library-cloud-archive'],
    label: '^Cancel archive$',
    role: 'button'
  },
  {
    row: 'P1374',
    title: '"Resume archive" button',
    kind: 'control',
    states: ['library-cloud-archive'],
    label: '^Resume archive$',
    role: 'button'
  },
  {
    row: 'P1374',
    title: '"Discard staging files" button',
    kind: 'control',
    states: ['library-cloud-archive'],
    label: '^Discard staging files$',
    role: 'button'
  },

  // Output page -> Cloud Clips (P1375-P1377)
  {
    row: 'P1375',
    title: 'Cloud Clips "Horizontal" toggle',
    kind: 'control',
    states: ['output-cloud-clips-ready'],
    label: '^Horizontal$',
    role: 'button'
  },
  {
    row: 'P1375',
    title: 'Cloud Clips "Vertical" toggle',
    kind: 'control',
    states: ['output-cloud-clips-ready'],
    label: '^Vertical$',
    role: 'button'
  },
  {
    row: 'P1376',
    title: '"Enable cloud Clips" button',
    kind: 'control',
    states: ['output-cloud-clips-ready'],
    label: '^Enable cloud Clips$',
    role: 'button'
  },
  {
    row: 'P1376',
    title: '"Disable Clips" button when enabled',
    kind: 'control',
    states: ['output-cloud-clips-active'],
    label: '^Disable Clips$',
    role: 'button'
  },
  {
    row: 'P1377',
    title: 'Clip status alert "Cancel clip"',
    kind: 'control',
    states: ['output-cloud-clips-active'],
    label: '^Cancel clip$',
    role: 'button'
  },
  {
    row: 'P1377',
    title: 'Clip status alert "Retry clip"',
    kind: 'control',
    states: ['output-cloud-clips-active'],
    label: '^Retry clip$',
    role: 'button'
  },
  // The same section while a room is open (P666-P668).
  {
    row: 'P666',
    title: '"Horizontal"',
    kind: 'control',
    states: ['output-cloud-clips-ready'],
    label: '^Horizontal$',
    role: 'button'
  },
  {
    row: 'P666',
    title: '"Vertical"',
    kind: 'control',
    states: ['output-cloud-clips-ready'],
    label: '^Vertical$',
    role: 'button'
  },
  {
    row: 'P667',
    title: '"Enable cloud Clips"',
    kind: 'control',
    states: ['output-cloud-clips-ready'],
    label: '^Enable cloud Clips$',
    role: 'button'
  },
  {
    row: 'P667',
    title: '"Disable Clips"',
    kind: 'control',
    states: ['output-cloud-clips-on'],
    label: '^Disable Clips$',
    role: 'button'
  },
  {
    row: 'P668',
    title: '"Cancel clip"',
    kind: 'control',
    states: ['output-cloud-clips-on'],
    label: '^Cancel clip$',
    role: 'button'
  },
  {
    row: 'P668',
    title: '"Retry clip"',
    kind: 'control',
    states: ['output-cloud-clips-on'],
    label: '^Retry clip$',
    role: 'button'
  },
  {
    row: 'P668',
    title: '"Dismiss job"',
    kind: 'control',
    states: ['output-cloud-clips-on'],
    label: '^Dismiss job$',
    role: 'button'
  },
  {
    row: 'P668',
    title: '"Discard staging files"',
    kind: 'control',
    states: ['output-cloud-clips-on'],
    label: '^Discard staging files$',
    role: 'button'
  },
  {
    row: 'P668',
    title: 'The error alert',
    kind: 'text',
    states: ['output-cloud-clips-failed'],
    label: '^The clip action could not finish'
  }
]
