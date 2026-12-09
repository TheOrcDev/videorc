// Parity proof scenarios and rows for Studio Scene dialogs (P310, P311, P315, P316),
// Scene on stream fields (P323, P328), and Screen privacy control (P331-P333).

const BROKEN_SCENE_ID = 'smoke-broken-scene'
const BROKEN_SCENE = {
  id: BROKEN_SCENE_ID,
  name: 'Broken scene',
  createdAt: '2026-11-29T20:00:00Z',
  updatedAt: '2026-11-29T20:00:00Z',
  shows: {
    kind: 'display',
    screenId: 'screen:smoke-missing-display',
    screenName: 'Missing Monitor'
  },
  layouts: {
    horizontal: { layoutPreset: 'screen-only' },
    vertical: { layoutPreset: 'vertical-screen-only' }
  },
  background: {
    assetId: 'smokebg1',
    fileName: 'smokebg1.png'
  }
}

const PICKER_FIXTURE_DEVICES = [
  {
    id: 'screen:screencapturekit:smoke-fixture-display',
    name: 'Fixture Display',
    kind: 'screen',
    status: 'available',
    width: 1920,
    height: 1080
  },
  {
    id: 'window:screencapturekit:smoke-fixture-app',
    name: 'Fixture App - Main',
    kind: 'window',
    status: 'available',
    windowTitle: 'Main',
    app: {
      bundleId: 'com.videorc.fixture.app',
      name: 'Fixture App',
      pid: 99999
    }
  }
]

const closeDialog = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 350 },
  { key: 'Escape', wait: 300 }
]

const closeBrokenDialog = [
  ...closeDialog,
  { cmd: ['studio-scene-delete', { id: BROKEN_SCENE_ID }] }
]

const clearPrivacyAndSources = [
  { cmd: ['studio-screen-privacy-seed', { clear: true }] },
  { cmd: ['studio-live-sources-seed', {}] },
  {
    cmd: [
      'studio-capture-configure',
      {
        config: {
          sources: {
            wantedScreenId: null,
            wantedScreenName: null
          }
        }
      }
    ]
  },
  { cmd: ['gallery-seed-vertical-stream', { on: false }] }
]

export const SCENARIOS = [
  {
    id: 'scene-picker-no-match',
    // The search field is macOS only (picker.rs), so this state is too.
    platforms: ['darwin'],
    steps: [
      {
        cmd: ['studio-screen-privacy-seed', { clear: true, fixtureDevices: PICKER_FIXTURE_DEVICES }]
      },
      { click: { name: 'Add scene…' }, wait: 500 },
      {
        type: {
          selector: { name: 'Search apps and displays' },
          text: 'zzzz-no-match'
        },
        wait: 400
      }
    ],
    close: closeDialog,
    finally: [...closeDialog, { cmd: ['studio-screen-privacy-seed', { clear: true }] }]
  },
  {
    id: 'scene-picker-layout-note',
    steps: [
      {
        cmd: ['studio-screen-privacy-seed', { clear: true, fixtureDevices: PICKER_FIXTURE_DEVICES }]
      },
      { scroll: { dy: 350 }, wait: 300 },
      { click: { name: 'Actions for Camera only' }, wait: 350 },
      { click: { name: 'Change screen…', role: 'menu-item' }, wait: 500 },
      // Off macOS the picker has no search field and no app cards (picker.rs): pick the display card.
      ...(process.platform === 'darwin'
        ? [
            {
              type: {
                selector: { name: 'Search apps, windows and displays' },
                text: 'Fixture'
              },
              wait: 350
            },
            { click: { name: 'Fixture App, Main' }, wait: 350 }
          ]
        : [{ click: { name: 'Fixture Display, 1920 × 1080' }, wait: 350 }])
    ],
    close: closeDialog,
    finally: [...closeDialog, { cmd: ['studio-screen-privacy-seed', { clear: true }] }]
  },
  {
    id: 'scene-resolve-sources',
    steps: [
      { cmd: ['studio-scene-insert', { scenes: [BROKEN_SCENE] }], wait: 400 },
      { scroll: { dy: 350 }, wait: 300 },
      { click: { name: 'Broken scene' }, wait: 500 }
    ],
    close: closeBrokenDialog,
    finally: closeDialog
  },
  {
    id: 'scene-resolve-omit-bg',
    steps: [
      { cmd: ['studio-scene-insert', { scenes: [BROKEN_SCENE] }], wait: 400 },
      { scroll: { dy: 350 }, wait: 300 },
      { click: { name: 'Broken scene' }, wait: 500 },
      { click: { name: 'Apply without background' }, wait: 350 }
    ],
    close: closeBrokenDialog,
    finally: closeDialog
  },
  {
    id: 'scene-on-stream-capture-status',
    steps: [
      { cmd: ['studio-screen-privacy-seed', { clear: true }] },
      {
        cmd: [
          'studio-live-sources-seed',
          {
            outputPending: true,
            error: "Videorc couldn't check your sources. Check again to reconnect.",
            errorKind: 'capture'
          }
        ]
      },
      {
        cmd: [
          'studio-capture-configure',
          {
            config: {
              sources: {
                screenId: 'screen:smoke-standin',
                screenName: 'Built-in Display',
                wantedScreenId: 'screen:smoke-unplugged',
                wantedScreenName: 'Studio Monitor'
              }
            }
          }
        ]
      },
      { scroll: { dy: 900 }, wait: 400 }
    ],
    finally: clearPrivacyAndSources
  },
  {
    id: 'scene-on-stream-vertical',
    steps: [
      { cmd: ['gallery-seed-vertical-stream', { on: true }], wait: 400 },
      { scroll: { dy: 1100 }, wait: 400 }
    ],
    finally: clearPrivacyAndSources
  },
  {
    id: 'scene-privacy-disabled',
    steps: [
      {
        cmd: [
          'studio-screen-privacy-seed',
          {
            clear: true,
            privacy: {
              hidden: false,
              unavailable: "Hide screen isn't available on this recording. Stop and record again."
            }
          }
        ]
      },
      { scroll: { dy: 900 }, wait: 400 }
    ],
    finally: clearPrivacyAndSources
  },
  {
    id: 'scene-privacy-room-chip',
    steps: [
      {
        cmd: [
          'studio-screen-privacy-seed',
          {
            clear: true,
            room: {
              hidden: true,
              status: 'observed',
              sourceBlockedAt: '2026-11-29T20:00:00Z',
              observations: ['Guest Alex']
            }
          }
        ]
      },
      { scroll: { dy: 900 }, wait: 400 }
    ],
    finally: clearPrivacyAndSources
  }
]

export const ROWS = [
  {
    row: 'P310',
    title: 'Picker no-match empty "Nothing matches …."',
    kind: 'text',
    states: ['scene-picker-no-match'],
    label: '^Nothing matches \u201czzzz-no-match\u201d\\.$',
    role: null,
    platforms: ['darwin']
  },
  {
    row: 'P311',
    title: 'Layout hides-screen note in Change screen picker',
    kind: 'text',
    states: ['scene-picker-layout-note'],
    id: 'scene-picker-layout-note-text',
    label:
      '^\u201cCamera only\u201d uses Camera only, which shows no screen\\. Change its layout to show it\\.$',
    role: null
  },
  {
    row: 'P311',
    title: '"Cancel" button in Change screen picker',
    kind: 'control',
    states: ['scene-picker-layout-note'],
    id: 'scene-picker-cancel',
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P315',
    title: 'Dialog "Resolve scene sources"',
    kind: 'text',
    states: ['scene-resolve-sources'],
    label: '^Resolve scene sources$',
    role: 'dialog'
  },
  {
    row: 'P315',
    title: 'Resolve dialog "Camera" picker',
    kind: 'control',
    states: ['scene-resolve-sources'],
    label: '^Camera$',
    role: 'combo-box'
  },
  {
    row: 'P315',
    title: 'Resolve dialog "Screen / window" picker',
    kind: 'control',
    states: ['scene-resolve-sources'],
    label: '^Screen / window$',
    role: 'combo-box'
  },
  {
    row: 'P315',
    title: 'Resolve dialog "Apply scene" action',
    kind: 'text',
    states: ['scene-resolve-sources'],
    id: 'resolve-apply',
    label: '^Apply scene$',
    role: 'button'
  },
  {
    row: 'P316',
    title: '"Apply without background" toggle in Resolve dialog',
    kind: 'control',
    states: ['scene-resolve-sources'],
    id: 'resolve-without-background',
    label: '^Apply without background$',
    role: 'button'
  },
  {
    row: 'P316',
    title: '"Background omitted" state after toggle',
    kind: 'control',
    states: ['scene-resolve-omit-bg'],
    id: 'resolve-without-background',
    label: '^Background omitted$',
    role: 'button'
  },
  {
    row: 'P323',
    title: 'Capture switch status message',
    kind: 'text',
    states: ['scene-on-stream-capture-status'],
    id: 'scene-capture-status-text',
    label: "^Videorc couldn't check your sources\\. Check again to reconnect\\.$",
    role: null
  },
  {
    row: 'P323',
    title: 'Capture switch "Check again" button',
    kind: 'control',
    states: ['scene-on-stream-capture-status'],
    id: 'scene-capture-check-again',
    label: '^Check again$',
    role: 'button'
  },
  {
    row: 'P323',
    title: 'Capture stand-in screen line',
    kind: 'text',
    states: ['scene-on-stream-capture-status'],
    label: "^Studio Monitor isn't connected · using Built-in Display$",
    role: null
  },
  {
    row: 'P328',
    title: '"Vertical stream" subsection heading',
    kind: 'text',
    states: ['scene-on-stream-vertical'],
    id: 'scene-vertical-stream-heading',
    label: '^Vertical stream$',
    role: 'heading'
  },
  {
    row: 'P328',
    title: '"Vertical stream layout" 9:16 select',
    kind: 'control',
    states: ['scene-on-stream-vertical'],
    label: '^Vertical stream layout$',
    role: 'combo-box'
  },
  {
    row: 'P331',
    title: 'Default Hide screen shortcut chip (Control+Alt+H -> ^⌥H)',
    kind: 'text',
    states: ['scene-on-stream-capture-status'],
    id: 'scene-hide-screen-shortcut',
    label: '^(⌃⌥H|CtrlAltH|Ctrl\\+Alt\\+H)$',
    role: null
  },
  {
    row: 'P332',
    title: 'Hide screen disabled reason (refused hide)',
    kind: 'text',
    states: ['scene-privacy-disabled'],
    id: 'scene-hide-screen-reason',
    label: "^Hide screen isn't available on this recording\\. Stop and record again\\.$",
    role: 'group'
  },
  {
    row: 'P333',
    title: 'Room privacy chip + observations tooltip detail',
    kind: 'text',
    states: ['scene-privacy-room-chip'],
    id: 'scene-screen-hidden',
    label:
      '^Frost observed · others unconfirmed\\. Source blocked: 2026-11-29T20:00:00Z\\. Applied frost observations: Guest Alex\\. Other receivers remain unconfirmed\\.$',
    role: 'status'
  }
]
