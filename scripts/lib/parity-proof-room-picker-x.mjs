// Parity proof scenarios and rows for:
// - Studio Room sounds & room audio routing (P347, P348, P350-P356)
// - Remaining Studio/Scene Picker, Menu, & Screen Recording Alerts
//   (P306, P309, P324, P471, P472, P488, P489, P491-P493, P495, P497)
// - Destinations X Category & Live X Edit (P1560, P1561, P1563-P1566)
//   (P1562 is honestly left unticked: neither Go Live nor Schedule renders an X Category select.)
//
// Uses strictly debug-only allowlisted seams (`studio-room-picker-parity-seed` and
// `studio-destinations-parity-seed`) with zero live X API calls and zero cloud spend.

const STUDIO_TAB = { tab: 'studio' }
const SCENE_TAB = { tab: 'layout' }
const DEST_TAB = { tab: 'streaming' }

const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }
const CLOSE_DIALOG = [{ key: 'Escape', wait: 250 }]

const DENIED_DEVICES = [
  {
    id: 'screen:screencapturekit-permission',
    name: 'Built-in Retina Display',
    kind: 'screen',
    status: 'permission-required',
    width: 2560,
    height: 1600
  },
  {
    id: 'window:screencapturekit-permission',
    name: 'Notes',
    windowTitle: 'Show Notes',
    kind: 'window',
    status: 'permission-required',
    app: { bundleId: 'com.apple.Notes', name: 'Notes', pid: 4101 },
    width: 1280,
    height: 800
  }
]

const MAC_PICKER_DEVICES = [
  {
    id: 'screen:screencapturekit:1',
    name: 'Built-in Retina Display',
    kind: 'screen',
    status: 'available',
    width: 2560,
    height: 1600
  },
  {
    id: 'window:screencapturekit:201',
    name: 'Safari',
    windowTitle: 'Videorc Studio Docs',
    kind: 'window',
    status: 'available',
    app: { bundleId: 'com.apple.Safari', name: 'Safari', pid: 4201 },
    width: 1440,
    height: 900
  },
  {
    id: 'window:screencapturekit:202',
    name: 'Notes',
    windowTitle: 'Episode Outline',
    kind: 'window',
    status: 'available',
    app: { bundleId: 'com.apple.Notes', name: 'Notes', pid: 4202 },
    width: 1200,
    height: 800
  }
]

const X_CATEGORIES = [
  { id: 'gaming', name: 'Gaming' },
  { id: 'music', name: 'Music' },
  { id: 'sports', name: 'Sports' }
]

const ENABLE_X_TARGET = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streaming: {
          targets: [
            {
              id: 'youtube-default',
              platform: 'youtube',
              label: 'YouTube',
              enabled: true,
              authMode: 'oauth'
            },
            {
              id: 'x-default',
              platform: 'x',
              label: 'X',
              enabled: true,
              authMode: 'oauth'
            }
          ]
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
        streaming: {
          targets: [
            {
              id: 'youtube-default',
              platform: 'youtube',
              label: 'YouTube',
              enabled: true,
              authMode: 'oauth'
            },
            {
              id: 'x-default',
              platform: 'x',
              label: 'X',
              enabled: false,
              authMode: 'oauth'
            }
          ]
        }
      }
    }
  ],
  wait: 300
}

const CLEAR_ROOM_PICKER = [
  { cmd: ['studio-room-picker-parity-seed', { clear: true }], optional: true, wait: 250 }
]

const CLEAR_X = [
  { cmd: ['studio-destinations-parity-seed', { clear: true }], optional: true, wait: 250 },
  DISABLE_X_TARGET
]

// Stream details → Details for each destination (P738): X's row starts closed and
// builds its category picker only once open. Its name carries the summary, so by id.
const OPEN_X_DETAILS = {
  cmd: ['ui-click', { id: 'stream-details-x', role: 'button' }],
  wait: 400
}
const CLOSE_X_DETAILS = { ...OPEN_X_DETAILS, optional: true }

export const SCENARIOS = [
  // Group A: Studio Room sounds & room audio routing (P347, P348, P350-P356)
  {
    id: 'studio-room-sounds-default',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          {
            clear: true,
            roomAudio: {
              aux: {
                enabled: false,
                state: 'off',
                queuedVoices: []
              },
              routing: {
                takeover: false,
                systemEnabled: false,
                systemGainDb: -6,
                systemMuted: false,
                speechGain: 0.75,
                speechMuted: false,
                auxiliaryGain: 0.5,
                auxiliaryMuted: false
              }
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 900 }, wait: 300 }
    ],
    finally: [...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'studio-room-sounds-takeover-active',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          {
            clear: true,
            roomAudio: {
              aux: {
                enabled: true,
                state: 'published',
                observedCount: 2
              },
              routing: {
                takeover: true,
                systemEnabled: true,
                systemGainDb: 3,
                systemMuted: true,
                speechGain: 0.85,
                speechMuted: true,
                auxiliaryGain: 0.4,
                auxiliaryMuted: true
              }
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 900 }, wait: 300 }
    ],
    finally: [...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  // Live toggle proof for P348, P351, P353, P355 via real UI clicks.
  {
    id: 'studio-room-sounds-toggles',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          {
            clear: true,
            roomAudio: {
              aux: { enabled: false, state: 'off', queuedVoices: [] },
              routing: {
                takeover: false,
                systemEnabled: false,
                systemGainDb: 0,
                systemMuted: false,
                speechGain: 1.0,
                speechMuted: false,
                auxiliaryGain: 1.0,
                auxiliaryMuted: false
              }
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 900 }, wait: 300 },
      { click: { name: 'Try room sounds for this room', role: 'button' }, wait: 250 },
      { click: { name: 'Mute system audio', role: 'button' }, wait: 250 },
      { click: { name: 'Mute program speech', role: 'button' }, wait: 250 },
      { click: { name: 'Mute program auxiliary audio', role: 'button' }, wait: 250 }
    ],
    finally: [...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  // Group B: Studio & Scene Picker, Alerts, and Menu
  // (P306, P309, P324, P471, P472, P488, P489, P491-P493, P495, P497)
  {
    id: 'studio-on-stream-screen-alert',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: DENIED_DEVICES } }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 300 }
    ],
    finally: [...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'studio-picker-screen-alert',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: DENIED_DEVICES } }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 300 },
      { click: { name: 'Change screen…', role: 'button' }, wait: 400 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'studio-picker-windows-group',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: MAC_PICKER_DEVICES } }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 300 },
      { click: { name: 'Change screen…', role: 'button' }, wait: 400 },
      { click: { name: 'A specific window', role: 'button' }, wait: 350 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'scene-picker-screen-alert',
    platforms: ['darwin'],
    open: SCENE_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: DENIED_DEVICES } }
        ],
        wait: 350
      },
      { click: { name: 'Add scene…', role: 'button' }, wait: 400 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'scene-picker-apps-loading',
    platforms: ['darwin'],
    open: SCENE_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: false, items: [] } }
        ],
        wait: 350
      },
      { click: { name: 'Add scene…', role: 'button' }, wait: 400 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'scene-picker-empty-apps-displays',
    open: SCENE_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: [] } }
        ],
        wait: 350
      },
      { click: { name: 'Add scene…', role: 'button' }, wait: 400 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  {
    id: 'scene-picker-nothing-matches',
    platforms: ['darwin'],
    open: SCENE_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: MAC_PICKER_DEVICES } }
        ],
        wait: 350
      },
      { click: { name: 'Add scene…', role: 'button' }, wait: 400 },
      {
        cmd: [
          'ui-set-value',
          { role: 'text-input', label: 'Search apps and displays', value: 'zzz-no-match' }
        ],
        wait: 350
      }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  // P493 ("A specific window" collapsible + window list) and P497 (layout note when
  // scene uses Camera only and user picks a screen/window).
  // P497 off macOS: no "A specific window" and no app cards there (picker.rs), so Change screen… picks
  // the display card.
  {
    id: 'scene-picker-layout-note-display',
    platforms: ['win32', 'linux'],
    open: SCENE_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: MAC_PICKER_DEVICES } }
        ],
        wait: 350
      },
      { click: { name: 'Actions for Camera only', role: 'button' }, wait: 300 },
      { click: { name: 'Change screen…', role: 'menu-item' }, wait: 400 },
      { click: { name: 'Built-in Retina Display, 2560 × 1600' }, wait: 300 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },
  {
    id: 'scene-picker-specific-window-and-layout-note',
    platforms: ['darwin'],
    open: SCENE_TAB,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: MAC_PICKER_DEVICES } }
        ],
        wait: 350
      },
      { click: { name: 'Actions for Camera only', role: 'button' }, wait: 300 },
      { click: { name: 'Change screen…', role: 'menu-item' }, wait: 400 },
      { click: { name: 'A specific window', role: 'button' }, wait: 350 },
      { click: { name: 'Videorc Studio Docs', role: 'button' }, wait: 300 }
    ],
    close: CLOSE_DIALOG,
    finally: [...CLOSE_DIALOG, ...CLEAR_ROOM_PICKER, SCROLL_TOP]
  },

  // P471 ("Stop following" default on newly added macOS app scene) & P472 ("Save audio to scene").
  {
    id: 'scene-menu-stop-following-and-save-audio',
    open: SCENE_TAB,
    menuWalk: 8,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: MAC_PICKER_DEVICES } }
        ],
        wait: 350
      },
      { click: { name: 'Add scene…', role: 'button' }, wait: 350 },
      { click: { name: 'Safari, Videorc Studio Docs', role: 'button' }, wait: 250 },
      { click: { name: 'Add scene', role: 'button' }, wait: 450 },
      { click: { name: 'Actions for Safari', role: 'button' }, wait: 350 }
    ],
    close: [
      { key: 'Escape', wait: 250 },
      { click: { name: 'Actions for Safari', role: 'button' }, opt: true, wait: 250 },
      { click: { name: 'Delete', role: 'menu-item' }, opt: true, wait: 250 },
      { click: { name: 'Delete scene', role: 'button' }, opt: true, wait: 350 }
    ],
    finally: [
      { key: 'Escape', wait: 250 },
      { click: { name: 'Actions for Safari', role: 'button' }, opt: true, wait: 250 },
      { click: { name: 'Delete', role: 'menu-item' }, opt: true, wait: 250 },
      { click: { name: 'Delete scene', role: 'button' }, opt: true, wait: 350 },
      ...CLEAR_ROOM_PICKER,
      SCROLL_TOP
    ]
  },

  // Toggles "Stop following" -> "Follow the app" on a macOS app scene (P471 both labels).
  {
    id: 'scene-menu-follow-the-app',
    open: SCENE_TAB,
    menuWalk: 8,
    steps: [
      {
        cmd: [
          'studio-room-picker-parity-seed',
          { clear: true, devices: { known: true, items: MAC_PICKER_DEVICES } }
        ],
        wait: 350
      },
      { click: { name: 'Add scene…', role: 'button' }, wait: 350 },
      { click: { name: 'Safari, Videorc Studio Docs', role: 'button' }, wait: 250 },
      { click: { name: 'Add scene', role: 'button' }, wait: 450 },
      { click: { name: 'Actions for Safari', role: 'button' }, wait: 350 },
      { click: { name: 'Stop following', role: 'menu-item' }, wait: 350 },
      { click: { name: 'Actions for Safari', role: 'button' }, wait: 350 }
    ],
    close: [
      { key: 'Escape', wait: 250 },
      { click: { name: 'Actions for Safari', role: 'button' }, opt: true, wait: 250 },
      { click: { name: 'Delete', role: 'menu-item' }, opt: true, wait: 250 },
      { click: { name: 'Delete scene', role: 'button' }, opt: true, wait: 350 }
    ],
    finally: [
      { key: 'Escape', wait: 250 },
      { click: { name: 'Actions for Safari', role: 'button' }, opt: true, wait: 250 },
      { click: { name: 'Delete', role: 'menu-item' }, opt: true, wait: 250 },
      { click: { name: 'Delete scene', role: 'button' }, opt: true, wait: 350 },
      ...CLEAR_ROOM_PICKER,
      SCROLL_TOP
    ]
  },

  // Group C: Destinations X Category & Live X Edit (P1560, P1561, P1563-P1566)
  {
    id: 'dest-x-category-loading',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            xLiveCategoriesStatus: 'loading',
            xLiveCategories: [],
            xCategory: null
          }
        ],
        wait: 350
      },
      { scroll: { dy: 650 }, wait: 300 },
      OPEN_X_DETAILS
    ],
    // The next look replays the steps: close X's row again first.
    close: [CLOSE_X_DETAILS],
    finally: [...CLEAR_X, SCROLL_TOP]
  },

  {
    id: 'dest-x-category-failed-and-retry',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            xLiveCategoriesStatus: 'failed',
            xLiveCategories: [],
            xCategory: null,
            xLive: { broadcastId: '', retryCategories: X_CATEGORIES }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 650 }, wait: 300 },
      OPEN_X_DETAILS
    ],
    // The next look replays the steps: close X's row again first.
    close: [CLOSE_X_DETAILS],
    finally: [...CLEAR_X, SCROLL_TOP]
  },

  {
    id: 'dest-x-category-ready-and-gone',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            xLiveCategoriesStatus: 'ready',
            xLiveCategories: X_CATEGORIES,
            xCategory: { id: 'retro', name: 'Retro' }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 650 }, wait: 300 },
      OPEN_X_DETAILS
    ],
    // The next look replays the steps: close X's row again first.
    close: [CLOSE_X_DETAILS],
    finally: [...CLEAR_X, SCROLL_TOP]
  },

  {
    id: 'dest-x-live-edit-idle',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            draftTitle: 'Friday Stream',
            xLiveCategoriesStatus: 'ready',
            xLiveCategories: X_CATEGORIES,
            xCategory: { id: 'gaming', name: 'Gaming' },
            xLive: {
              broadcastId: 'smoke-x-live-idle',
              accountId: 'smoke-x-acc'
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 350 }, wait: 300 }
    ],
    finally: [...CLEAR_X, SCROLL_TOP]
  },

  {
    id: 'dest-x-live-edit-empty-title',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            draftTitle: 'Friday Stream',
            xLiveCategoriesStatus: 'ready',
            xLiveCategories: X_CATEGORIES,
            xCategory: { id: 'gaming', name: 'Gaming' },
            xLive: {
              broadcastId: 'smoke-x-live-empty',
              accountId: 'smoke-x-acc'
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 350 }, wait: 300 },
      { cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: '' }], wait: 300 }
    ],
    finally: [...CLEAR_X, SCROLL_TOP]
  },

  {
    id: 'dest-x-live-edit-failure',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            draftTitle: 'Friday Stream',
            xLiveCategoriesStatus: 'ready',
            xLiveCategories: X_CATEGORIES,
            xCategory: { id: 'gaming', name: 'Gaming' },
            xLive: {
              broadcastId: 'smoke-x-live-fail',
              accountId: 'smoke-x-acc',
              updateResult: { error: 'Rate limited' }
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 350 }, wait: 300 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Title', value: 'Late Night Coding' }],
        wait: 250
      },
      { click: { name: 'Update X', role: 'button' }, wait: 350 }
    ],
    finally: [...CLEAR_X, SCROLL_TOP]
  },

  {
    id: 'dest-x-live-edit-pending',
    open: DEST_TAB,
    steps: [
      ENABLE_X_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            draftTitle: 'Friday Stream',
            xLiveCategoriesStatus: 'ready',
            xLiveCategories: X_CATEGORIES,
            xCategory: { id: 'gaming', name: 'Gaming' },
            xLive: {
              broadcastId: 'smoke-x-live-pending',
              accountId: 'smoke-x-acc',
              pending: true
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 350 }, wait: 300 }
    ],
    finally: [...CLEAR_X, SCROLL_TOP]
  }
]

export const ROWS = [
  // Group A: Studio Room sounds & room audio routing (P347, P348, P350-P356)
  {
    row: 'P347',
    title: '"Room sounds · Preview" label',
    kind: 'text',
    states: ['studio-room-sounds-default'],
    label: '^Room sounds · Preview$'
  },
  {
    row: 'P347',
    title: 'Room sounds queued status with acceptance caveat',
    kind: 'text',
    states: ['studio-room-sounds-default'],
    label: '0 voices queued\\. Live acceptance has not run\\. Your speaker monitor is separate\\.',
    role: 'status'
  },
  {
    row: 'P347',
    title: 'Room sounds published status with consumer count',
    kind: 'text',
    states: ['studio-room-sounds-takeover-active'],
    label:
      'Auxiliary track published\\. Audio observed by 2 consumers\\. Live acceptance has not run\\.',
    role: 'status'
  },
  {
    row: 'P348',
    title: '"Try room sounds for this room" button',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^Try room sounds for this room$',
    role: 'button'
  },
  {
    row: 'P348',
    title: '"Turn off room sounds" button after live click',
    kind: 'control',
    states: ['studio-room-sounds-toggles'],
    label: '^Turn off room sounds$',
    role: 'button'
  },
  {
    row: 'P350',
    title: '"System gain · n dB" label',
    kind: 'text',
    states: ['studio-room-sounds-default'],
    label: '^System gain · -6 dB$'
  },
  {
    row: 'P350',
    title: 'Room system gain slider',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^System gain$',
    role: 'slider'
  },
  {
    row: 'P351',
    title: '"Mute system audio" button',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^Mute system audio$',
    role: 'button'
  },
  {
    row: 'P351',
    title: '"Unmute system audio" button after live click',
    kind: 'control',
    states: ['studio-room-sounds-toggles'],
    label: '^Unmute system audio$',
    role: 'button'
  },
  {
    row: 'P352',
    title: '"Program speech · n%" label',
    kind: 'text',
    states: ['studio-room-sounds-default'],
    label: '^Program speech · 75%$'
  },
  {
    row: 'P352',
    title: 'Program speech gain slider',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^Program speech gain$',
    role: 'slider'
  },
  {
    row: 'P353',
    title: '"Mute program speech" button',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^Mute program speech$',
    role: 'button'
  },
  {
    row: 'P353',
    title: '"Unmute program speech" button after live click',
    kind: 'control',
    states: ['studio-room-sounds-toggles'],
    label: '^Unmute program speech$',
    role: 'button'
  },
  {
    row: 'P354',
    title: '"Program music and sounds · n%" label',
    kind: 'text',
    states: ['studio-room-sounds-default'],
    label: '^Program music and sounds · 50%$'
  },
  {
    row: 'P354',
    title: 'Program auxiliary gain slider',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^Program auxiliary gain$',
    role: 'slider'
  },
  {
    row: 'P355',
    title: '"Mute program auxiliary audio" button',
    kind: 'control',
    states: ['studio-room-sounds-default'],
    label: '^Mute program auxiliary audio$',
    role: 'button'
  },
  {
    row: 'P355',
    title: '"Unmute program auxiliary audio" button after live click',
    kind: 'control',
    states: ['studio-room-sounds-toggles'],
    label: '^Unmute program auxiliary audio$',
    role: 'button'
  },
  {
    row: 'P356',
    title: 'Takeover routing note when takeover is active',
    kind: 'text',
    states: ['studio-room-sounds-takeover-active'],
    label: 'Takeover silences program speech; deliberately enabled music and sounds continue\\.'
  },

  // Group B: Studio & Scene Picker, Menu, and Screen Recording Alerts
  {
    row: 'P306',
    title: '"Windows" group in Studio Change screen picker',
    kind: 'text',
    states: ['studio-picker-windows-group'],
    label: '^Windows$',
    role: 'list'
  },
  {
    row: 'P306',
    title: 'Window row selectable inside Studio Change screen picker',
    kind: 'control',
    states: ['studio-picker-windows-group'],
    label: '^Videorc Studio Docs$',
    role: 'button'
  },
  {
    row: 'P309',
    title: 'Screen Recording alert in Studio scene-picker-dialog',
    kind: 'text',
    states: ['studio-picker-screen-alert'],
    label: 'Screen Recording|Reopen Videorc to record your screen\\.',
    role: 'status'
  },
  {
    row: 'P309',
    title: 'Screen Recording alert action button in Studio scene-picker-dialog',
    kind: 'control',
    states: ['studio-picker-screen-alert'],
    label: 'Open System Settings|Allow Screen Recording|Reopen Videorc|Quit and reopen',
    role: 'button'
  },
  {
    row: 'P324',
    title: 'Screen Recording alert inline in Studio scene-on-stream',
    kind: 'text',
    states: ['studio-on-stream-screen-alert'],
    label: 'Screen Recording|Reopen Videorc to record your screen\\.',
    role: 'status'
  },
  {
    row: 'P324',
    title: 'Screen Recording alert action button inline in Studio scene-on-stream',
    kind: 'control',
    states: ['studio-on-stream-screen-alert'],
    label: 'Open System Settings|Allow Screen Recording|Reopen Videorc|Quit and reopen',
    role: 'button'
  },
  {
    row: 'P471',
    title: '"Stop following" menu item on newly added macOS app scene',
    kind: 'menu-item',
    states: ['scene-menu-stop-following-and-save-audio'],
    label: '^Stop following$',
    role: 'menu-item'
  },
  {
    row: 'P471',
    title: '"Follow the app" menu item after toggling Stop following',
    kind: 'menu-item',
    states: ['scene-menu-follow-the-app'],
    label: '^Follow the app$',
    role: 'menu-item'
  },
  {
    row: 'P472',
    title: '"Save audio to scene" menu item',
    kind: 'menu-item',
    states: ['scene-menu-stop-following-and-save-audio'],
    label: '^Save audio to scene$',
    role: 'menu-item'
  },
  {
    row: 'P488',
    title: 'Screen Recording permission alert in Scene scene-picker-dialog',
    kind: 'text',
    states: ['scene-picker-screen-alert'],
    label: 'Screen Recording|Reopen Videorc to record your screen\\.',
    role: 'status',
    platforms: ['darwin']
  },
  {
    row: 'P488',
    title: 'Screen Recording alert action button in Scene scene-picker-dialog',
    kind: 'control',
    states: ['scene-picker-screen-alert'],
    label: 'Open System Settings|Allow Screen Recording|Reopen Videorc|Quit and reopen',
    role: 'button',
    platforms: ['darwin']
  },
  {
    row: 'P489',
    title: 'Empty "Nothing matches “{q}”." in Scene picker search',
    kind: 'text',
    states: ['scene-picker-nothing-matches'],
    label: 'Nothing matches “zzz-no-match”\\.',
    platforms: ['darwin']
  },
  {
    row: 'P491',
    title: 'Apps loading "Finding your open apps…" in Scene picker',
    kind: 'text',
    states: ['scene-picker-apps-loading'],
    label: '^Finding your open apps…$',
    platforms: ['darwin']
  },
  {
    row: 'P492',
    title: 'Empty "No app windows found" in Scene picker',
    kind: 'text',
    states: ['scene-picker-empty-apps-displays'],
    label: '^No app windows found$',
    role: 'status',
    platforms: ['darwin']
  },
  {
    row: 'P492',
    title: '"Refresh" button in empty Apps group',
    kind: 'control',
    states: ['scene-picker-empty-apps-displays'],
    label: '^Refresh$',
    role: 'button',
    platforms: ['darwin']
  },
  {
    row: 'P493',
    title: '"A specific window" collapsible button in Scene Change screen picker',
    kind: 'control',
    states: ['scene-picker-specific-window-and-layout-note'],
    label: '^A specific window$',
    role: 'button',
    platforms: ['darwin']
  },
  {
    row: 'P493',
    title: 'Window list inside "A specific window" collapsible',
    kind: 'text',
    states: ['scene-picker-specific-window-and-layout-note'],
    label: '^Windows$',
    role: 'list',
    platforms: ['darwin']
  },
  {
    row: 'P495',
    title: 'Empty "No displays found" in Scene picker',
    kind: 'text',
    states: ['scene-picker-empty-apps-displays'],
    label: '^No displays found$',
    role: 'status'
  },
  {
    row: 'P497',
    title: 'Layout note "…uses Camera only, which shows no screen…"',
    kind: 'text',
    states: ['scene-picker-specific-window-and-layout-note'],
    label: 'uses Camera only, which shows no screen',
    platforms: ['darwin']
  },
  {
    row: 'P497',
    title: 'Layout note "…uses Camera only, which shows no screen…" (a display card, off macOS)',
    kind: 'text',
    states: ['scene-picker-layout-note-display'],
    label: 'uses Camera only, which shows no screen',
    platforms: ['win32', 'linux']
  },

  // Group C: Destinations X Category & Live X Edit (P1562 left honestly unticked)
  {
    row: 'P1560',
    title:
      'Stream details X "Category" select (accessible name "X category", disabled while loading)',
    kind: 'text',
    states: ['dest-x-category-loading'],
    label: '^X category$',
    role: 'combo-box',
    disabled: true
  },
  {
    row: 'P1560',
    title: 'Stream details X "Category" select focusable when ready',
    kind: 'control',
    states: ['dest-x-category-ready-and-gone'],
    label: '^X category$',
    role: 'combo-box'
  },
  {
    row: 'P1561',
    title: 'X category failure note under select',
    kind: 'text',
    states: ['dest-x-category-failed-and-retry'],
    label: "^X's categories didn't load\\.$"
  },
  {
    row: 'P1561',
    title: 'Outline "Try again" button when X categories failed',
    kind: 'control',
    states: ['dest-x-category-failed-and-retry'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1561',
    title: 'Removed saved X category note under select',
    kind: 'text',
    states: ['dest-x-category-ready-and-gone'],
    label: 'X no longer lists “Retro”\\. Go Live leaves it out\\.'
  },
  {
    row: 'P1563',
    title: 'Destinations live X broadcast "Live on X" heading',
    kind: 'text',
    states: ['dest-x-live-edit-idle'],
    label: '^Live on X$',
    role: 'heading'
  },
  {
    row: 'P1563',
    title: '"Live on X" section description',
    kind: 'text',
    states: ['dest-x-live-edit-idle'],
    label: '^Changes go to X now\\. Your saved stream details stay as they are\\.$'
  },
  {
    row: 'P1563',
    title: '"Update X" button disabled until title or category changed',
    kind: 'text',
    states: ['dest-x-live-edit-idle'],
    label: '^Update X$',
    role: 'button',
    disabled: true
  },
  {
    row: 'P1563',
    title: '"Updating…" button while live update is pending',
    kind: 'text',
    states: ['dest-x-live-edit-pending'],
    label: '^Updating…$',
    role: 'button',
    disabled: true
  },
  {
    row: 'P1564',
    title: 'Live edit "Title" input',
    kind: 'control',
    states: ['dest-x-live-edit-idle'],
    label: '^Title$',
    role: 'text-input'
  },
  {
    row: 'P1564',
    title: '"X needs a title." error when live Title is empty',
    kind: 'text',
    states: ['dest-x-live-edit-empty-title'],
    label: '^X needs a title\\.$',
    role: 'alert'
  },
  {
    row: 'P1565',
    title: 'Live edit "Category" select ("X category")',
    kind: 'control',
    states: ['dest-x-live-edit-idle'],
    label: '^X category$',
    role: 'combo-box'
  },
  {
    row: 'P1566',
    title: 'Live edit shown status line',
    kind: 'text',
    states: ['dest-x-live-edit-idle'],
    label: '^X shows “Friday Stream” · Gaming$',
    role: 'status'
  },
  {
    row: 'P1566',
    title: 'Live edit update failure error line',
    kind: 'text',
    states: ['dest-x-live-edit-failure'],
    label: "^X didn't take the change: Rate limited$",
    role: 'alert'
  }
]
