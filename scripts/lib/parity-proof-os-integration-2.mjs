// Visual + AccessKit parity proof scenarios and rows for macOS OS Integration Part 2:
// - P1544 / P1545: Output -> Videorc Camera extension approval ("Open System Settings") & reboot states
// - P1555: Settings -> About update row ("Check for updates", "Check again", "Restart & install {v}",
//   disabled while capturing, and Error "Try again")
//
// Full live behavioral checks for P1538-P1555, P1558, and P1559 (including real pmset assertions,
// real isolated backend PID restarts, real NSWindow sharingType & HideFromStream filter inspection,
// real multi-process restart persistence, and aux-window key forwarding) are additionally verified
// by `scripts/smoke-os-integration-2-parity.mjs`.

const ABOUT_TAB = { tab: 'settings', subTab: 'about' }
const OUTPUT_TAB = { tab: 'recording' }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }

const CLEAR_OS2 = [
  { key: 'Escape', wait: 200 },
  { cmd: ['os-integration-2-parity-seed', { clear: true }], optional: true, wait: 250 },
  { cmd: ['os-integration-parity-seed', { clear: true }], optional: true, wait: 200 },
  SCROLL_TOP
]

export const SCENARIOS = [
  // P1555: Settings -> About update row: "Check for updates" (idle)
  {
    id: 'os2-about-update-idle',
    open: ABOUT_TAB,
    steps: [
      { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 200 },
      {
        cmd: ['os-integration-2-parity-seed', { updaterStatus: { kind: 'idle' } }],
        wait: 350
      }
    ],
    close: [],
    finally: CLEAR_OS2
  },

  // P1555: Settings -> About update row: "Check again" (up to date / not-available)
  {
    id: 'os2-about-update-uptodate',
    open: ABOUT_TAB,
    steps: [
      { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 200 },
      {
        cmd: ['os-integration-2-parity-seed', { updaterStatus: { kind: 'not-available' } }],
        wait: 350
      }
    ],
    close: [],
    finally: CLEAR_OS2
  },

  // P1555: Settings -> About update row: "Restart & install 0.99.0" (downloaded, idle)
  {
    id: 'os2-about-update-ready',
    open: ABOUT_TAB,
    steps: [
      { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 200 },
      {
        cmd: [
          'os-integration-2-parity-seed',
          {
            interceptNotifications: true,
            updaterStatus: { kind: 'downloaded', version: '0.99.0' }
          }
        ],
        wait: 350
      }
    ],
    close: [],
    finally: CLEAR_OS2
  },

  // P1555: Settings -> About update row: "Restart & install 0.99.0" disabled while capturing
  {
    id: 'os2-about-update-blocked-live',
    open: ABOUT_TAB,
    steps: [
      { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 200 },
      { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 200 },
      {
        cmd: [
          'os-integration-2-parity-seed',
          {
            interceptNotifications: true,
            updaterStatus: { kind: 'downloaded', version: '0.99.0' }
          }
        ],
        wait: 350
      }
    ],
    close: [],
    finally: CLEAR_OS2
  },

  // P1555: Settings -> About update row: Error alert + "Try again"
  {
    id: 'os2-about-update-error',
    open: ABOUT_TAB,
    steps: [
      { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 200 },
      {
        cmd: [
          'os-integration-2-parity-seed',
          {
            updaterStatus: {
              kind: 'error',
              message: 'Could not reach the update server.'
            }
          }
        ],
        wait: 350
      }
    ],
    close: [],
    finally: CLEAR_OS2
  },

  // P1544 / P1545: Output -> Videorc Camera extension needs approval ("Open System Settings")
  {
    id: 'os2-output-camera-needs-approval',
    open: OUTPUT_TAB,
    steps: [
      { cmd: ['os-integration-2-parity-seed', { clear: true }], wait: 200 },
      {
        cmd: [
          'camera-extension-request',
          {
            phase: 'needs-approval',
            detail: 'Approve Videorc Camera in System Settings -> Login Items & Extensions.'
          }
        ],
        wait: 400
      },
      { scroll: { dy: 900 }, wait: 300 }
    ],
    close: [],
    finally: CLEAR_OS2
  }
]

export const ROWS = [
  {
    row: 'P1555',
    title: 'Settings -> About "Check for updates" button (idle)',
    kind: 'control',
    states: ['os2-about-update-idle'],
    label: '^Check for updates$',
    role: 'button'
  },
  {
    row: 'P1555',
    title: 'Settings -> About "Check again" button (up to date)',
    kind: 'control',
    states: ['os2-about-update-uptodate'],
    label: '^Check again$',
    role: 'button'
  },
  {
    row: 'P1555',
    title: 'Settings -> About "Restart & install 0.99.0" button (ready)',
    kind: 'control',
    states: ['os2-about-update-ready'],
    label: '^Restart & install 0\\.99\\.0$',
    role: 'button'
  },
  {
    row: 'P1555',
    title: 'Settings -> About "Restart & install 0.99.0" disabled while capturing',
    kind: 'text',
    states: ['os2-about-update-blocked-live'],
    label: '^Restart & install 0\\.99\\.0$',
    role: 'button'
  },
  {
    row: 'P1555',
    title: 'Settings -> About update error "Try again" button',
    kind: 'control',
    states: ['os2-about-update-error'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1545',
    title: 'Output -> Videorc Camera "Open System Settings" approval action',
    kind: 'control',
    states: ['os2-output-camera-needs-approval'],
    label: '^Open System Settings$',
    role: 'button'
  }
]
