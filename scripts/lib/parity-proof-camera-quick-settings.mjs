// Parity proof scenarios and rows for Quick settings camera lines (P250, P251,
// P253, P254) and the Camera background popover + Choose an image dialog
// (P257-P263). Uses the debug-only allowlisted `studio-camera-state-seed`
// command plus `studio-room-fixture-devices` and `studio-capture-configure`.

const seedCamera = [
  { cmd: ['studio-room-fixture-devices', {}] },
  {
    cmd: [
      'studio-capture-configure',
      {
        config: {
          sources: {
            cameraId: 'parity-camera',
            cameraName: 'Parity camera',
            cameraOff: false,
            wantedCameraId: null,
            wantedCameraName: null
          }
        }
      }
    ]
  }
]

const clearCamera = [
  { key: 'Escape', wait: 250 },
  { key: 'Escape', wait: 250 },
  { cmd: ['studio-camera-state-seed', { clear: true }] },
  {
    cmd: [
      'studio-capture-configure',
      {
        config: {
          sources: {
            cameraId: null,
            cameraName: null,
            cameraOff: true,
            wantedCameraId: null,
            wantedCameraName: null
          }
        }
      }
    ]
  }
]

export const SCENARIOS = [
  {
    id: 'camera-quick-settings-lines',
    steps: [
      { cmd: ['studio-room-fixture-devices', {}] },
      {
        cmd: [
          'studio-capture-configure',
          {
            config: {
              sources: {
                cameraId: 'parity-camera',
                cameraName: 'Parity camera',
                cameraOff: false,
                wantedCameraId: 'camera:missing-usb',
                wantedCameraName: 'Elgato Facecam'
              }
            }
          }
        ]
      },
      {
        cmd: [
          'studio-camera-state-seed',
          {
            cameraReason: 'Checking source…',
            previewCamera: {
              state: 'live',
              systemEffect: {
                provider: 'macos-video-effects',
                backgroundBlur: true,
                backgroundReplacement: false,
                studioLight: false,
                turnedOffByVideorc: false
              },
              cameraBackground: {
                mode: 'blur',
                state: 'cover',
                processedFrames: 10,
                coverFrames: 90,
                coverForMs: 2500
              }
            }
          }
        ]
      }
    ],
    finally: clearCamera
  },
  {
    id: 'camera-background-popover',
    steps: [
      ...seedCamera,
      { click: { id: 'quick-settings-background-trigger' } },
      // Blur shows the caveat (P261). Off macOS the blur tile is disabled (no effects there yet), so it stays Off.
      ...(process.platform === 'darwin' ? [{ click: { name: 'Slight blur' } }] : [])
    ],
    close: clearCamera,
    finally: clearCamera
  },
  {
    id: 'camera-choose-image-dialog',
    steps: [
      ...seedCamera,
      { click: { id: 'quick-settings-background-trigger' } },
      { click: { name: 'Choose…' } }
    ],
    close: [{ click: { name: 'Done' }, opt: true }, ...clearCamera],
    finally: clearCamera
  }
]

export const ROWS = [
  {
    row: 'P250',
    title: 'Camera switch status',
    kind: 'text',
    states: ['camera-quick-settings-lines'],
    label: '^Checking source…$',
    role: null
  },
  {
    row: 'P251',
    title: 'Stand-in line',
    kind: 'text',
    states: ['camera-quick-settings-lines'],
    label: "^Elgato Facecam isn't connected · using Parity camera$",
    role: null
  },
  {
    row: 'P253',
    title: 'Background stage warning line',
    kind: 'text',
    states: ['camera-quick-settings-lines'],
    label:
      "^Background is catching up\\. Viewers see your whole camera blurred until it's back\\.$",
    role: null
  },
  {
    row: 'P254',
    title: 'System effect info line',
    kind: 'text',
    states: ['camera-quick-settings-lines'],
    label:
      "^macOS is blurring this camera \\(Video menu, Portrait\\)\\. Turn it off there to use Videorc's background\\.$",
    role: null
  },
  {
    row: 'P257',
    title: '"What viewers see" live viewer',
    kind: 'text',
    states: ['camera-background-popover'],
    label: '^What viewers see$',
    role: null
  },
  {
    row: 'P258',
    title: 'Tile "Off"',
    kind: 'control',
    states: ['camera-background-popover'],
    label: '^Off$',
    role: 'button'
  },
  {
    row: 'P258',
    title: 'Tile "Slight blur"',
    kind: 'control',
    states: ['camera-background-popover'],
    label: '^Slight blur$',
    role: 'button',
    platforms: ['darwin']
  },
  {
    row: 'P258',
    title: 'Tile "Strong blur"',
    kind: 'control',
    states: ['camera-background-popover'],
    label: '^Strong blur$',
    role: 'button',
    platforms: ['darwin']
  },
  {
    row: 'P259',
    title: 'Image tiles + "Choose…"',
    kind: 'control',
    states: ['camera-background-popover'],
    label: '^Choose…$',
    role: 'button'
  },
  {
    row: 'P260',
    title: 'Tile "Green screen"',
    kind: 'control',
    states: ['camera-background-popover'],
    label: '^Green screen$',
    role: 'button'
  },
  {
    row: 'P260',
    title: 'Tile "Blue screen"',
    kind: 'control',
    states: ['camera-background-popover'],
    label: '^Blue screen$',
    role: 'button'
  },
  {
    row: 'P261',
    title: 'Blur caveat line',
    kind: 'text',
    states: ['camera-background-popover'],
    label:
      '^A blur can still show large shapes and colors behind you\\. For full privacy, pick a picture\\.$',
    role: null
  },
  {
    row: 'P262',
    title: 'Lock line',
    kind: 'text',
    states: ['camera-background-popover'],
    // The device noun is the platform's (`lock_line`): Mac, PC or computer.
    label: '^Done on this (Mac|PC|computer), before anything is recorded or sent\\.$',
    role: null
  },
  {
    row: 'P262',
    title: '"Settings" button',
    kind: 'control',
    states: ['camera-background-popover'],
    id: 'camera-background-settings',
    label: '^Settings$',
    role: 'button'
  },
  {
    row: 'P263',
    title: 'Dialog "Choose an image"',
    kind: 'text',
    states: ['camera-choose-image-dialog'],
    label: '^Choose an image$',
    role: 'dialog'
  },
  {
    row: 'P263',
    title: 'Dialog "Choose an image" -> "Open Images"',
    kind: 'control',
    states: ['camera-choose-image-dialog'],
    label: '^Open Images$',
    role: 'button'
  },
  {
    row: 'P263',
    title: 'Dialog "Choose an image" -> "Done"',
    kind: 'control',
    states: ['camera-choose-image-dialog'],
    label: '^Done$',
    role: 'button'
  },
  // Windows and Linux have no background effects yet (plan 258 D13; their stages are S10 and S11), so as in
  // Electron the blur tiles are disabled and say why. These rows prove that; the macOS rows above
  // prove the enabled tiles.
  {
    row: 'P258',
    title: 'Tile "Slight blur" (Windows: disabled, says why)',
    kind: 'text',
    states: ['camera-background-popover'],
    label: '^Slight blur$',
    role: 'button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  },
  {
    row: 'P258',
    title: 'Tile "Strong blur" (Windows: disabled, says why)',
    kind: 'text',
    states: ['camera-background-popover'],
    label: '^Strong blur$',
    role: 'button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  }
]
