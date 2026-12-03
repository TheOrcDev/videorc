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
// The search field has the focus when ⌘K opens but no accessibility node, so the query goes in
// as key presses (a space is the key "space"), bringing a row into the list's view.
const SEARCH = (text) => ({
  group: [...text].map((char) => ({ key: char === ' ' ? 'space' : char, wait: 60 }))
})
const RUN = (name) => ({ click: { name }, wait: 1500 })
const UNDO = (text, name) => [ESC, PALETTE, SEARCH(text), { click: { name }, opt: true }, ESC]
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }
const CLOCK = /^\d+:\d{2}(:\d{2})?$/

// The camera's Background rows need a camera; the baseline's fixture camera is one.
const PICK_CAMERA = { cmd: ['select-camera-device', { settleMs: 400 }], optional: true, wait: 800 }

// Agents on, through its own switch (Settings → Remote), so ⌘K offers Stop agents.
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
    steps: [ESC, PALETTE, SEARCH('manager'), RUN('Hide Stream Manager from stream'), PALETTE],
    expect: ['Show Stream Manager on stream'],
    close: [ESC],
    finally: UNDO('manager', 'Show Stream Manager on stream')
  },
  {
    // P102's effect: ⌘K hides one banner, and its row then says Show.
    id: 'a-palette-banner-hidden',
    open: STUDIO,
    steps: [ESC, PALETTE, SEARCH('logo'), RUN('Hide banner: banner-logo'), PALETTE],
    expect: ['Show banner: banner-logo', 'Hide banner: banner-lower-third', 'Hide all banners'],
    close: [ESC],
    finally: UNDO('logo', 'Show banner: banner-logo')
  },
  {
    // P090's effect: Turn on green screen keys the camera, then the row turns it off.
    id: 'a-palette-green-on',
    open: STUDIO,
    steps: [ESC, PICK_CAMERA, PALETTE, SEARCH('green'), RUN('Turn on green screen'), PALETTE],
    expect: ['Turn off green screen'],
    close: [ESC],
    finally: UNDO('green', 'Turn off green screen')
  },
  {
    // P094: Stop agents shows while Agents is on.
    id: 'a-palette-stop-agents',
    open: SETTINGS,
    steps: [...AGENTS_ON, PALETTE],
    expect: ['Stop agents'],
    close: [ESC]
  },
  {
    // P094's effect: after Stop agents, ⌘K no longer offers it (Agents is off).
    id: 'a-palette-agents-stopped',
    open: SETTINGS,
    steps: [ESC, PALETTE, SEARCH('agents'), RUN('Stop agents'), PALETTE],
    expect: ['Start recording'],
    close: [ESC]
  }
]

export const ROWS = [
  {
    row: 'P004',
    title: 'Studio row session clock (live dot + elapsed time)',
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
    role: null
  },
  {
    row: 'P089',
    title: 'Session: camera background command',
    kind: 'control',
    states: ['a-palette-rows'],
    label: '^(Blur background|Turn off background effect)$',
    role: null
  },
  {
    row: 'P090',
    title: 'Session: green screen command',
    kind: 'control',
    states: ['a-palette-rows', 'a-palette-green-on'],
    label: '^Turn (on|off) (green|blue) screen$',
    role: null
  },
  {
    row: 'P094',
    title: 'Session: "Stop agents"',
    kind: 'control',
    states: ['a-palette-stop-agents'],
    label: '^Stop agents$',
    role: null
  },
  {
    row: 'P100',
    title: 'Windows: "Hide Stream Manager from stream" / "Show Stream Manager on stream"',
    kind: 'control',
    states: ['a-palette-rows', 'a-palette-sm-hidden'],
    label: '^(Hide Stream Manager from stream|Show Stream Manager on stream)$',
    role: null
  },
  {
    row: 'P102',
    title: 'Group "Banners": "Show/Hide banner: {name}", "Hide all banners"',
    kind: 'control',
    states: ['a-palette-rows', 'a-palette-banner-hidden'],
    label: '^(Show|Hide) banner: ',
    role: null
  }
]
