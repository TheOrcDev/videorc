// Parity proof scenarios and rows for Resolve scene sources (P481-P485),
// Scene Canvas / Freeform Stage Editor (P516-P534, P536, P538), and
// Scene Shortcuts (P622-P623).
//
// Uses the debug-only allowlisted `scene-stage-parity-seed` command for
// Resolve scene sources states (missing sources + background + failed apply)
// and macOS layout-only note variants (Pop out Preview / Show Preview /
// Open Preview), plus `studio-scene-banners-parity-seed` for the empty-stage
// state. Live behavioral assertions (drag, 8-handle resize, Shift/Alt
// modifiers, Alt+edge crop, snap guides, corner drop, Escape/blur/scroll/resize
// cancel, Arrow/Shift+Arrow nudge, overlay & banner drag/resize, Cmd+Z undo
// guards, auto-open docked preview, and global-shortcut firing) are additionally
// verified by `scripts/smoke-scene-stage-parity.mjs`.

const SCENE_TAB = { tab: 'layout' }
const SETTINGS_SHORTCUTS = { tab: 'settings', subTab: 'shortcuts' }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }
const SCROLL_CANVAS = { scroll: { dy: 450 }, wait: 300 }

const RESET_STAGE = [
  { cmd: ['scene-stage-parity-seed', { reset: true }], optional: true },
  { cmd: ['studio-scene-banners-parity-seed', { clear: true }], optional: true },
  {
    cmd: [
      'studio-scene-layout',
      { patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' } }
    ],
    optional: true
  },
  { cmd: ['preview-window-close', {}], optional: true },
  SCROLL_TOP
]

const CLOSE_DIALOG = [{ key: 'Escape', wait: 250 }]

export const SCENARIOS = [
  // P481 (Camera picker, none label "Off"), P482 (Screen / window picker,
  // none label "None", searchable), P483 ("Apply without background"),
  // P484 ("Cancel").
  {
    id: 'resolve-with-background',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      {
        cmd: [
          'scene-stage-parity-seed',
          { resolve: { open: true, withBackground: true, applyFailed: false } }
        ],
        wait: 400
      }
    ],
    finally: [
      ...CLOSE_DIALOG,
      { cmd: ['scene-stage-parity-seed', { reset: true }], optional: true }
    ]
  },

  // P483 ("Background omitted" toggled), P484 ("Apply scene" enabled),
  // P485 (Repair error "The scene couldn't be put on stream...").
  {
    id: 'resolve-omitted-error',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      {
        cmd: [
          'scene-stage-parity-seed',
          {
            resolve: {
              open: true,
              withBackground: true,
              withoutBackground: true,
              applyFailed: true
            }
          }
        ],
        wait: 400
      }
    ],
    finally: [
      ...CLOSE_DIALOG,
      { cmd: ['scene-stage-parity-seed', { reset: true }], optional: true }
    ]
  },

  // P529: Empty "No sources in the scene yet..." + "Open Sources".
  {
    id: 'stage-empty',
    open: SCENE_TAB,
    steps: [
      {
        cmd: ['studio-scene-banners-parity-seed', { emptyScene: true, bannersMode: 'empty' }],
        wait: 400
      },
      SCROLL_CANVAS
    ],
    finally: RESET_STAGE
  },

  // P530: Layout-only note when Preview is open & docked ("Pop out Preview").
  {
    id: 'stage-layout-only-docked',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { cmd: ['scene-stage-parity-seed', { layoutOnly: false }], wait: 200 },
      SCROLL_CANVAS,
      // `closeDock()` closes Preview before each look; click "Show preview here"
      // to open it docked, then flip layout-only on. Windows has no "Show preview here" (P540 is n/a there): dock the
      // Preview in the Studio panel and open it the way the menu does.
      ...(process.platform === 'win32'
        ? [
            { cmd: ['preview-window-close', {}], wait: 300 },
            { cmd: ['preview-toggle-open', {}], wait: 600 }
          ]
        : [{ click: { name: 'Show preview here', role: 'button' }, opt: true, wait: 300 }]),
      { cmd: ['scene-stage-parity-seed', { layoutOnly: true }], wait: 350 }
    ],
    close: [{ cmd: ['scene-stage-parity-seed', { reset: true }], optional: true }],
    finally: RESET_STAGE
  },

  // P530: Layout-only note when Preview is floating ("Show Preview").
  {
    id: 'stage-layout-only-floating',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { cmd: ['scene-stage-parity-seed', { layoutOnly: false }], wait: 200 },
      SCROLL_CANVAS,
      { click: { name: 'Show preview here', role: 'button' }, opt: true, wait: 250 },
      { cmd: ['preview-window-open', {}], wait: 350 },
      { cmd: ['scene-stage-parity-seed', { layoutOnly: true }], wait: 350 }
    ],
    close: [
      { cmd: ['scene-stage-parity-seed', { reset: true }], optional: true },
      { cmd: ['preview-window-close', {}], optional: true }
    ],
    finally: RESET_STAGE
  },

  // P530: Layout-only note when Preview is closed ("Open Preview").
  // `closeDock()` already leaves Preview closed before each look.
  {
    id: 'stage-layout-only-closed',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { cmd: ['scene-stage-parity-seed', { layoutOnly: true }], wait: 350 },
      SCROLL_CANVAS
    ],
    close: [{ cmd: ['scene-stage-parity-seed', { reset: true }], optional: true }],
    finally: RESET_STAGE
  },

  // P516 (focusable canvas), P518 (8 resize handles "Resize {id}"),
  // P531 (live canvas docked in stage), P534 (footer key hints: nudge,
  // constrain / aspect / bigger nudge, no snap / crop edge, cancel).
  {
    id: 'stage-live-canvas-handles',
    open: SCENE_TAB,
    steps: [
      { cmd: ['scene-stage-parity-seed', { reset: true }], wait: 200 },
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { cmd: ['select-camera-device', { settleMs: 250 }], wait: 350 },
      {
        cmd: [
          'studio-scene-layout',
          { patch: { layoutPreset: 'screen-camera', arrangementMode: 'freeform' } }
        ],
        wait: 400
      },
      {
        cmd: [
          'studio-capture-configure',
          {
            config: {
              sources: {
                screenId: 'display:smoke-stage',
                screenName: 'Smoke Display',
                testPattern: false
              }
            }
          }
        ],
        wait: 450
      },
      SCROLL_CANVAS,
      // Open docked preview so live canvas is active ("Pop out" shown, P531).
      { click: { name: 'Show preview here', role: 'button' }, opt: true, wait: 350 },
      { click: { name: 'Select Screen capture' }, wait: 300 },
      // Turn on Snap so footer shows "no snap / crop edge" (P534).
      { click: { name: 'Snap', role: 'button' }, wait: 250 }
    ],
    // The screen stays between looks (`finally` puts the test pattern back): a look that set it back to the test pattern
    // left the next look on "Test pattern" on Windows, with no "Select Screen capture" to click.
    close: [{ click: { name: 'Snap', role: 'button' }, opt: true, wait: 200 }],
    finally: [
      { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true },
      {
        cmd: [
          'studio-capture-configure',
          { config: { sources: { screenId: null, screenName: null, testPattern: true } } }
        ],
        optional: true
      },
      ...RESET_STAGE
    ]
  },

  // P533: Live hint in footer while viewing Vertical stream overlays.
  {
    id: 'stage-live-vertical-hint',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { cmd: ['gallery-seed-vertical-stream', {}], wait: 400 },
      SCROLL_CANVAS,
      { click: { name: 'Vertical' }, wait: 350 }
    ],
    finally: [
      { click: { name: 'Horizontal' }, opt: true, wait: 200 },
      {
        cmd: ['studio-capture-configure', { config: { vertical: { enabled: false } } }],
        optional: true
      },
      ...RESET_STAGE
    ]
  },

  // P538: "Make freeform" button after grabbing a preset-owned box.
  {
    id: 'stage-make-freeform',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      {
        cmd: [
          'studio-scene-layout',
          { patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' } }
        ],
        wait: 350
      },
      SCROLL_CANVAS,
      { click: { id: 'scene-canvas-box' }, wait: 350 }
    ],
    finally: RESET_STAGE
  },

  // P623: "Set key..." dialog open from a saved scene's menu.
  {
    id: 'scene-set-key-dialog',
    open: SCENE_TAB,
    steps: [
      SCROLL_TOP,
      { cmd: ['studio-put-setting', { key: 'globalShortcuts', value: {} }], wait: 250 },
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { click: { name: 'Actions for Demo', role: 'button' }, wait: 300 },
      { click: { name: 'Set key…', role: 'menu-item' }, wait: 350 }
    ],
    finally: CLOSE_DIALOG
  },

  // P622 (scene position keys 1-9) and P623 (custom per-scene key listed in
  // Settings -> Shortcuts after recording via "Set key...").
  {
    id: 'scene-shortcuts-settings',
    open: SCENE_TAB,
    steps: [
      SCROLL_TOP,
      { cmd: ['studio-put-setting', { key: 'globalShortcuts', value: {} }], wait: 250 },
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      { click: { name: 'Actions for Demo', role: 'button' }, wait: 300 },
      { click: { name: 'Set key…', role: 'menu-item' }, wait: 350 },
      { click: { name: 'Key: Unassigned', role: 'button' }, wait: 250 },
      { key: 'k', mods: ['control', 'alt', 'shift'], wait: 350 },
      { click: { name: 'Done', role: 'button' }, wait: 300 },
      { cmd: ['open-tab', SETTINGS_SHORTCUTS], wait: 400 }
    ],
    finally: [
      {
        cmd: ['studio-put-setting', { key: 'globalShortcuts', value: {} }],
        optional: true
      },
      ...RESET_STAGE
    ]
  }
]

export const ROWS = [
  // Resolve scene sources (P481-P485)
  {
    row: 'P481',
    title: 'Dialog "Resolve scene sources": "Camera" picker (none label "Off")',
    kind: 'control',
    states: ['resolve-with-background'],
    label: '^Camera$',
    role: 'combo-box'
  },
  {
    row: 'P482',
    title: 'Resolve: "Screen / window" picker (none label "None"), searchable',
    kind: 'control',
    states: ['resolve-with-background'],
    label: '^Screen / window$',
    role: 'combo-box'
  },
  {
    row: 'P483',
    title: 'Resolve: "Apply without background" toggle',
    kind: 'control',
    states: ['resolve-with-background'],
    label: '^Apply without background$',
    role: 'button'
  },
  {
    row: 'P483',
    title: 'Resolve: "Background omitted" toggled state',
    kind: 'control',
    states: ['resolve-omitted-error'],
    label: '^Background omitted$',
    role: 'button'
  },
  {
    row: 'P484',
    title: 'Resolve: "Cancel" button',
    kind: 'control',
    states: ['resolve-with-background'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P484',
    title: 'Resolve: "Apply scene" button',
    kind: 'control',
    states: ['resolve-omitted-error'],
    label: '^Apply scene$',
    role: 'button'
  },
  {
    row: 'P485',
    title: 'Repair error "The scene couldn\'t be put on stream..."',
    kind: 'text',
    states: ['resolve-omitted-error'],
    label: "^The scene couldn't be put on stream\\. Check its sources and background\\.$"
  },

  // Scene Canvas / Freeform Stage Editor (P516, P518, P529, P530, P531, P533, P534, P538)
  {
    row: 'P516',
    title: 'Scene canvas focusable interactive group',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Scene canvas$'
  },
  {
    row: 'P518',
    title: 'Resize handle nw',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize nw$'
  },
  {
    row: 'P518',
    title: 'Resize handle n',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize n$'
  },
  {
    row: 'P518',
    title: 'Resize handle ne',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize ne$'
  },
  {
    row: 'P518',
    title: 'Resize handle e',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize e$'
  },
  {
    row: 'P518',
    title: 'Resize handle se',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize se$'
  },
  {
    row: 'P518',
    title: 'Resize handle s',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize s$'
  },
  {
    row: 'P518',
    title: 'Resize handle sw',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize sw$'
  },
  {
    row: 'P518',
    title: 'Resize handle w',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^Resize w$'
  },
  {
    row: 'P529',
    title: 'Empty stage copy "No sources in the scene yet..."',
    kind: 'text',
    states: ['stage-empty'],
    label: '^No sources in the scene yet\\. Choose a screen or a camera in Sources\\.$'
  },
  {
    row: 'P529',
    title: 'Empty stage "Open Sources" button',
    kind: 'control',
    states: ['stage-empty'],
    label: '^Open Sources$',
    role: 'button'
  },
  {
    row: 'P530',
    title: 'Layout-only note (docked preview)',
    kind: 'text',
    states: ['stage-layout-only-docked'],
    label: '^Layout only\\. The Preview is stuck to the Studio panel\\.$'
  },
  {
    row: 'P530',
    title: 'Layout-only "Pop out Preview" button',
    kind: 'control',
    states: ['stage-layout-only-docked'],
    label: '^Pop out Preview$',
    role: 'button'
  },
  {
    row: 'P530',
    title: 'Layout-only note (floating preview)',
    kind: 'text',
    states: ['stage-layout-only-floating'],
    label: '^Layout only\\. The picture is in the Preview\\.$'
  },
  {
    row: 'P530',
    title: 'Layout-only "Show Preview" button',
    kind: 'control',
    states: ['stage-layout-only-floating'],
    label: '^Show Preview$',
    role: 'button'
  },
  {
    row: 'P530',
    title: 'Layout-only "Open Preview" button',
    kind: 'control',
    states: ['stage-layout-only-closed'],
    label: '^Open Preview$',
    role: 'button'
  },
  {
    row: 'P531',
    title: 'Live canvas docked in stage ("Pop out" available)',
    kind: 'control',
    states: ['stage-live-canvas-handles'],
    label: '^Pop out$',
    role: 'button'
  },
  {
    row: 'P533',
    title: 'Live hint for vertical view',
    kind: 'text',
    states: ['stage-live-vertical-hint'],
    label: '^Vertical stream: overlay placement only\\.$'
  },
  {
    row: 'P534',
    title: 'Footer key hint: nudge',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^nudge$'
  },
  {
    row: 'P534',
    title: 'Footer key hint: constrain / aspect / bigger nudge',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^constrain / aspect / bigger nudge$'
  },
  {
    row: 'P534',
    title: 'Footer key hint: no snap / crop edge',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^no snap / crop edge$'
  },
  {
    row: 'P534',
    title: 'Footer key hint: cancel',
    kind: 'text',
    states: ['stage-live-canvas-handles'],
    label: '^cancel$'
  },
  {
    row: 'P538',
    title: '"Make freeform" button after preset grab',
    kind: 'control',
    states: ['stage-make-freeform'],
    label: '^Make freeform$',
    role: 'button'
  },

  // Scene shortcuts (P622-P623)
  {
    row: 'P622',
    title: 'Scene position key 1 in Settings -> Shortcuts',
    kind: 'control',
    states: ['scene-shortcuts-settings'],
    label: '^Scene 1 ·',
    role: 'button'
  },
  {
    row: 'P623',
    title: '"Set key" dialog recorder control',
    kind: 'control',
    states: ['scene-set-key-dialog'],
    label: '^Key: Unassigned$',
    role: 'button'
  },
  {
    row: 'P623',
    title: 'Custom per-scene key recorded in Settings -> Shortcuts',
    kind: 'control',
    states: ['scene-shortcuts-settings'],
    label: '^Demo:.*K$',
    role: 'button'
  }
]
