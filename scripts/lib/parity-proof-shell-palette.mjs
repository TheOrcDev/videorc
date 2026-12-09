// macOS parity proof for slice A of the 2026-12-03 "ticked but not built" lines
// (evidence/macos-ticks-not-built/RESULT.md): the Studio slab's session clock (P004, with
// P003's "shows session clock while live" and the status bar's clock, P036) and the ⌘K rows
// Green screen (P090) with the blur command (P089), Hide/Show screen (P088), Stop agents
// (P094), Hide/Show Stream Manager from stream (P100) and the Banners group (P102).
//
// Fake data only: the live session is the debug `os-integration-parity-seed`
// (`liveSessionStopTest`), the banners are the baseline profile's two fixture images, Agents is
// the Settings switch (a loopback listener, no agent connects), and nothing goes live.
//
//   pnpm proof:parity --build <dir> --area slice-a \
//     --scenarios scripts/lib/parity-proof-shell-palette.mjs --rows scripts/lib/parity-proof-shell-palette.mjs

const STUDIO = { tab: 'studio' }
const SETTINGS = { tab: 'settings' }
const PALETTE = { key: 'k', mods: ['Meta'], wait: 1200 }
const ESC = { key: 'Escape', wait: 300 }
// The search field has the focus when ⌘K opens but no accessibility node, so a row's whole
// label goes in as key presses and Enter runs the top match, as a streamer would.
const SEARCH = (text) => ({
  group: [...text].map((char) => ({ key: char === ' ' ? 'Space' : char, wait: 40 }))
})
const RUN = (label) => ({ group: [SEARCH(label), { key: 'Enter', wait: 1500 }] })
const UNDO = (label) => [ESC, PALETTE, RUN(label), ESC]
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }
const CLOCK = /^\d+:\d{2}(:\d{2})?$/

// The camera's Background rows need a camera; the baseline's fixture camera is one.
const PICK_CAMERA = { cmd: ['select-camera-device', { settleMs: 400 }], optional: true, wait: 800 }

// Agents on, through its own switch (Settings → Remote), so ⌘K offers Stop agents.
// Agents off again if a state never stopped them (Stop agents only shows while they're on).
const AGENTS_OFF = [
  ESC,
  PALETTE,
  { group: [...'Stop agents'].map((char) => ({ key: char === ' ' ? 'Space' : char, wait: 40 })) },
  { click: { name: 'Stop agents' }, opt: true },
  ESC
]
const AGENTS_ON = [
  { click: { name: 'Remote' }, opt: true, wait: 900 },
  { click: { id: 'agents-switch' }, wait: 1500 }
]

export const SCENARIOS = [
  {
    // P004 + P003: the slab carries the live dot and the clock; P036: the status bar's clock.
    id: 'a-sidebar-clock-live',
    open: STUDIO,
    steps: [LIVE_ON],
    expect: [CLOCK, 'Studio'],
    close: [],
    finally: [LIVE_OFF]
  },
  {
    // Ready: no clock, the slab keeps its shortcut slot.
    id: 'a-sidebar-ready',
    open: STUDIO,
    steps: [LIVE_OFF],
    expect: ['Studio'],
    absent: [CLOCK],
    close: []
  },
  {
    // P088, P089, P090, P100, P102 in the palette's resting state (the baseline's two banners
    // are showing, so their rows say Hide, with Hide all banners after them).
    id: 'a-palette-rows',
    open: STUDIO,
    steps: [PICK_CAMERA, PALETTE],
    expect: [
      'Hide screen',
      'Blur background',
      'Turn on green screen',
      'Hide Stream Manager from stream',
      /^(Show|Hide) banner: /,
      'Hide all banners'
    ],
    close: [ESC]
  },
  {
    // P100's effect: the row hides the (closed) Stream Manager from stream, then says Show.
    id: 'a-palette-sm-hidden',
    open: STUDIO,
    steps: [ESC, PALETTE, RUN('Hide Stream Manager from stream'), PALETTE],
    expect: ['Show Stream Manager on stream'],
    close: [ESC],
    finally: UNDO('Show Stream Manager on stream')
  },
  {
    // P102's effect: ⌘K hides one banner, and its row then says Show.
    id: 'a-palette-banner-hidden',
    open: STUDIO,
    steps: [ESC, PALETTE, RUN('Hide banner: banner-logo'), PALETTE],
    expect: ['Show banner: banner-logo', 'Hide banner: banner-lower-third', 'Hide all banners'],
    close: [ESC],
    finally: UNDO('Show banner: banner-logo')
  },
  {
    // P090's effect: Turn on green screen keys the camera, then the row turns it off.
    id: 'a-palette-green-on',
    open: STUDIO,
    steps: [ESC, PICK_CAMERA, PALETTE, RUN('Turn on green screen'), PALETTE],
    expect: ['Turn off green screen'],
    close: [ESC],
    finally: UNDO('Turn off green screen')
  },
  {
    // P094: Stop agents shows while Agents is on.
    id: 'a-palette-stop-agents',
    open: SETTINGS,
    steps: [...AGENTS_ON, PALETTE],
    expect: ['Stop agents'],
    // The steps run once per look and the switch toggles, so each look ends with Agents off.
    close: AGENTS_OFF,
    finally: AGENTS_OFF
  },
  {
    // P094's effect: after Stop agents, ⌘K no longer offers it (Agents is off).
    id: 'a-palette-agents-stopped',
    open: SETTINGS,
    steps: [...AGENTS_ON, PALETTE, RUN('Stop agents'), PALETTE],
    expect: ['Start recording'],
    absent: ['Stop agents'],
    close: [ESC],
    finally: AGENTS_OFF
  }
]

export const ROWS = [
  {
    row: 'P004',
    title: "Session clock (the slab's is aria-hidden; the status bar's carries the label)",
    kind: 'text',
    states: ['a-sidebar-clock-live'],
    label: CLOCK.source,
    role: null
  },
  {
    row: 'P003',
    title: 'Row "Studio" shows the session clock while live',
    kind: 'control',
    states: ['a-sidebar-clock-live'],
    label: '^Studio$',
    role: 'button'
  },
  {
    row: 'P088',
    title: 'Session: "Hide screen" / "Show screen"',
    kind: 'control',
    states: ['a-palette-rows'],
    label: '^(Hide screen|Show screen)$',
    role: 'button',
    id: 'hide-screen'
  },
  {
    row: 'P089',
    title: 'Session: camera background command',
    kind: 'control',
    states: ['a-palette-rows'],
    label: '^(Blur background|Turn off background effect)$',
    role: 'button'
  },
  {
    row: 'P090',
    title: 'Session: green screen command',
    kind: 'control',
    states: ['a-palette-rows', 'a-palette-green-on'],
    label: '^Turn (on|off) (green|blue) screen$',
    role: 'button'
  },
  {
    row: 'P094',
    title: 'Session: "Stop agents"',
    kind: 'control',
    states: ['a-palette-stop-agents'],
    label: '^Stop agents$',
    role: 'button'
  },
  {
    row: 'P100',
    title: 'Windows: "Hide Stream Manager from stream" / "Show Stream Manager on stream"',
    kind: 'control',
    states: ['a-palette-rows', 'a-palette-sm-hidden'],
    label: '^(Hide Stream Manager from stream|Show Stream Manager on stream)$',
    role: 'button'
  },
  {
    row: 'P102',
    title: 'Group "Banners": "Show/Hide banner: {name}", "Hide all banners"',
    kind: 'control',
    states: ['a-palette-rows', 'a-palette-banner-hidden'],
    label: '^(Show|Hide) banner: ',
    role: 'button'
  }
]
