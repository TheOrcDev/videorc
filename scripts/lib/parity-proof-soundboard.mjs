// Parity proof scenarios and rows for:
// - Studio Soundboard (P341-P346): Stop all, 6-column Tab-focusable pads, keys 1-9,
//   disconnected line, loading state, empty "No sounds yet." + "Add in Sounds"
// - Stream Manager Sounds popover (P1023-P1025): "Sounds" header + "Stop all",
//   4-per-row sound pads with stop-on-press, "Loading sounds…" / "No sounds yet. Add them in Sounds."
// - DropdownMenu per-item AccessKit focus & arrow walk (#2651, P468-P470, P472-P475)

const STUDIO_TAB = { tab: 'studio' }
const SCENE_TAB = { tab: 'layout' }
const LOWER = { scroll: { dy: 900 }, wait: 300 }
const RESET_SEED = { cmd: ['studio-soundboard-parity-seed', { reset: true }], wait: 400 }
const CLOSE_SM = { cmd: ['comments-window-close'], wait: 400 }
const WIDE_BOUNDS = { x: 80, y: 80, width: 1120, height: 720 }

export const SCENARIOS = [
  // Studio Soundboard: real starter sounds (P342, P343)
  {
    id: 'sb-studio-pads',
    open: STUDIO_TAB,
    steps: [RESET_SEED, LOWER],
    close: []
  },
  // Studio Soundboard: playing state (P341 Stop all + P342 Stop <name> ring)
  {
    id: 'sb-studio-playing',
    open: STUDIO_TAB,
    steps: [
      RESET_SEED,
      { cmd: ['studio-soundboard-parity-seed', { playingSoundIds: ['__first__'] }], wait: 350 },
      LOWER
    ],
    close: [RESET_SEED],
    finally: [RESET_SEED]
  },
  // Studio Soundboard: disconnected line + disabled pads (P344)
  {
    id: 'sb-studio-disconnected',
    open: STUDIO_TAB,
    steps: [
      RESET_SEED,
      { cmd: ['studio-soundboard-parity-seed', { disconnected: true }], wait: 350 },
      LOWER
    ],
    close: [RESET_SEED],
    finally: [RESET_SEED]
  },
  // Studio Soundboard: loading state (P345)
  {
    id: 'sb-studio-loading',
    open: STUDIO_TAB,
    steps: [{ cmd: ['studio-soundboard-parity-seed', { loading: true }], wait: 350 }, LOWER],
    close: [RESET_SEED],
    finally: [RESET_SEED]
  },
  // Studio Soundboard: empty state "No sounds yet." + "Add in Sounds" (P346)
  {
    id: 'sb-studio-empty',
    open: STUDIO_TAB,
    steps: [
      { cmd: ['studio-soundboard-parity-seed', { empty: true }], wait: 350 },
      LOWER,
      // Focus the radio button right above Soundboard so the Tab walk starts
      // inside Studio rather than from the previous scenario's status bar stop.
      { cmd: ['ui-focus', { label: 'Fill', role: 'radio-button' }], wait: 250 }
    ],
    close: [RESET_SEED],
    finally: [RESET_SEED]
  },
  // Stream Manager Sounds popover: 4-per-row pads (P1023, P1024)
  {
    id: 'sb-sm-popover-pads',
    open: STUDIO_TAB,
    steps: [
      RESET_SEED,
      { cmd: ['comments-window-open'], wait: 1000 },
      { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], wait: 800 }
    ],
    window: 'stream-manager',
    windowSteps: [
      {
        cmd: ['ui-find', { window: 'stream-manager', label: 'Sounds', role: 'button' }],
        wait: 500
      },
      { click: { name: 'Sounds', role: 'button' }, wait: 600 }
    ],
    close: [CLOSE_SM],
    finally: [CLOSE_SM, RESET_SEED]
  },
  // Stream Manager Sounds popover: playing state with "Sounds" header + "Stop all" + Stop pad (P1023, P1024)
  {
    id: 'sb-sm-popover-playing',
    open: STUDIO_TAB,
    steps: [
      RESET_SEED,
      { cmd: ['studio-soundboard-parity-seed', { playingSoundIds: ['__first__'] }], wait: 350 },
      { cmd: ['comments-window-open'], wait: 800 },
      { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], wait: 600 }
    ],
    window: 'stream-manager',
    windowSteps: [{ click: { name: 'Sounds', role: 'button' }, wait: 600 }],
    close: [CLOSE_SM, RESET_SEED],
    finally: [CLOSE_SM, RESET_SEED]
  },
  // Stream Manager Sounds popover: loading state (P1025)
  {
    id: 'sb-sm-popover-loading',
    open: STUDIO_TAB,
    steps: [
      { cmd: ['studio-soundboard-parity-seed', { loading: true }], wait: 350 },
      { cmd: ['comments-window-open'], wait: 800 },
      { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], wait: 600 }
    ],
    window: 'stream-manager',
    windowSteps: [{ click: { name: 'Sounds', role: 'button' }, wait: 600 }],
    close: [CLOSE_SM, RESET_SEED],
    finally: [CLOSE_SM, RESET_SEED]
  },
  // Stream Manager Sounds popover: empty state (P1025)
  {
    id: 'sb-sm-popover-empty',
    open: STUDIO_TAB,
    steps: [
      { cmd: ['studio-soundboard-parity-seed', { empty: true }], wait: 350 },
      { cmd: ['comments-window-open'], wait: 800 },
      { cmd: ['comments-window-set-bounds', WIDE_BOUNDS], wait: 600 }
    ],
    window: 'stream-manager',
    windowSteps: [{ click: { name: 'Sounds', role: 'button' }, wait: 600 }],
    close: [CLOSE_SM, RESET_SEED],
    finally: [CLOSE_SM, RESET_SEED]
  },
  // Scene idle for menu trigger Tab stop (#2651)
  {
    id: 'sb-scene-idle',
    open: SCENE_TAB,
    steps: [],
    close: []
  },
  // Scene actions menu arrow walk (#2651: per-item AccessKit focus & ArrowDown sync)
  {
    id: 'sb-scene-menu-walk',
    open: SCENE_TAB,
    steps: [{ click: { name: 'Actions for Demo' }, wait: 300 }],
    menuWalk: 9,
    close: [{ key: 'Escape' }]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // Studio Soundboard (P341-P346)
  {
    row: 'P341',
    title: 'Studio Soundboard "Stop all" button while playing',
    kind: 'control',
    states: ['sb-studio-playing'],
    label: '^Stop all$',
    role: 'button'
  },
  {
    row: 'P342',
    title: 'Studio Soundboard pads (6 columns, Tab-focusable "Play …")',
    kind: 'control',
    states: ['sb-studio-pads'],
    label: '^Play ',
    role: 'button'
  },
  {
    row: 'P342',
    title: 'Studio Soundboard playing pad ("Stop …")',
    kind: 'control',
    states: ['sb-studio-playing'],
    label: '^Stop (?!all$)',
    role: 'button'
  },
  {
    row: 'P344',
    title: 'Studio Soundboard disconnected line',
    kind: 'text',
    states: ['sb-studio-disconnected'],
    label: 'Sounds play once Videorc is connected\\.$',
    role: 'label'
  },
  {
    row: 'P345',
    title: 'Studio Soundboard loading state ("Loading sounds…")',
    kind: 'text',
    states: ['sb-studio-loading'],
    label: '^Loading sounds…$',
    role: 'label'
  },
  {
    row: 'P346',
    title: 'Studio Soundboard empty title ("No sounds yet.")',
    kind: 'text',
    states: ['sb-studio-empty'],
    label: '^No sounds yet\\.$',
    role: 'label'
  },
  {
    row: 'P346',
    title: 'Studio Soundboard empty CTA ("Add in Sounds")',
    kind: 'control',
    states: ['sb-studio-empty'],
    label: '^Add in Sounds$',
    role: 'button'
  },
  // Stream Manager Sounds Popover (P1023-P1025)
  {
    row: 'P1023',
    title: 'Stream Manager Sounds popover header ("Sounds")',
    kind: 'text',
    states: ['sb-sm-popover-playing', 'sb-sm-popover-pads'],
    label: '^Sounds$',
    role: 'label'
  },
  {
    row: 'P1023',
    title: 'Stream Manager Sounds popover "Stop all" button',
    kind: 'control',
    states: ['sb-sm-popover-playing'],
    label: '^Stop all$',
    role: 'button'
  },
  {
    row: 'P1024',
    title: 'Stream Manager Sounds popover pads (4 per row, "Play …")',
    kind: 'control',
    states: ['sb-sm-popover-pads'],
    label: '^Play ',
    role: 'button'
  },
  {
    row: 'P1024',
    title: 'Stream Manager Sounds popover playing pad ("Stop …")',
    kind: 'control',
    states: ['sb-sm-popover-playing'],
    label: '^Stop (?!all$)',
    role: 'button'
  },
  {
    row: 'P1025',
    title: 'Stream Manager Sounds popover loading ("Loading sounds…")',
    kind: 'text',
    states: ['sb-sm-popover-loading'],
    label: '^Loading sounds…$',
    role: 'label'
  },
  {
    row: 'P1025',
    title: 'Stream Manager Sounds popover empty ("No sounds yet. Add them in Sounds.")',
    kind: 'text',
    states: ['sb-sm-popover-empty'],
    label: '^No sounds yet\\. Add them in Sounds\\.$',
    role: 'label'
  },
  // #2651: DropdownMenu per-item AccessKit focus & ArrowDown walk
  ...[
    ['P468', 'Rename…'],
    ['P469', 'Change screen…'],
    ['P470', 'Set key…'],
    ['P472', 'Save audio to scene'],
    ['P473', 'Guests in the room…'],
    ['P474', 'Duplicate'],
    ['P475', 'Delete']
  ].map(([row, label]) => ({
    row,
    title: `Scene menu item "${label}" (#2651)`,
    kind: 'menu-item',
    states: ['sb-scene-menu-walk'],
    label: `^${label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`,
    role: 'menu-item',
    trigger: { state: 'sb-scene-idle', label: 'Actions for Demo' }
  }))
]
