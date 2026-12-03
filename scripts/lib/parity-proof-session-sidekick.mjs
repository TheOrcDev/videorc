// macOS parity proof for slice C of the 2026-12-03 "ticked but not built" lines
// (evidence/macos-ticks-not-built/RESULT.md): the Studio Session's "Sidekick" row while live
// (P164), Sidekick's presence or a viewers' alert, its hint, and its door to the Stream Manager.
//
// Fake data only: the live session is the debug `os-integration-parity-seed`
// (`liveSessionStopTest`), and Sidekick's state is the debug `studio-cohost-parity-seed`'s
// `cohost.state` (the local Co-host mock, zero cloud AI). Nothing goes live.
//
//   pnpm proof:parity --build <dir> --area slice-c \
//     --scenarios scripts/lib/parity-proof-session-sidekick.mjs --rows scripts/lib/parity-proof-session-sidekick.mjs

const STUDIO = { tab: 'studio' }
const LIVE_ON = { cmd: ['os-integration-parity-seed', { liveSessionStopTest: true }], wait: 1500 }
const LIVE_OFF = { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }
const COHOST_CLEAR = { cmd: ['studio-cohost-parity-seed', { clear: true }], optional: true }
const CLOSE_SM = { cmd: ['comments-window-close'], optional: true, wait: 400 }

const cohost = (state) => ({
  cmd: ['studio-cohost-parity-seed', { premium: true, state: { tickSeq: 9000, ...state } }],
  wait: 1200
})

const LISTENING = cohost({
  status: 'listening',
  questions: [
    { id: 'q1', text: 'What mic is that?' },
    { id: 'q2', text: 'When is the next stream?' }
  ]
})
// A viewers' alert: corroborated and not expired (seen "in the future", so it never ages out
// while the three looks are shot).
const ALERTED = cohost({
  status: 'listening',
  // Well past the listening seeds (one per look), so `applyCohostState` takes it as newer.
  tickSeq: 50000,
  alerts: [{ kind: 'audio', viewers: 3, active: true, lastSeenAt: '2099-01-01T00:00:00Z' }]
})

export const SCENARIOS = [
  {
    id: 'c-session-sidekick-listening',
    open: STUDIO,
    steps: [LIVE_ON, LISTENING],
    expect: ['Sidekick, 2 questions'],
    close: [],
    finally: [COHOST_CLEAR, LIVE_OFF]
  },
  {
    id: 'c-session-sidekick-alert',
    open: STUDIO,
    steps: [LIVE_ON, ALERTED],
    expect: ['Sidekick, Chat says: no audio · 3 viewers'],
    close: [],
    finally: [COHOST_CLEAR, LIVE_OFF]
  },
  {
    // The row's hint: the alert, then where the row goes.
    id: 'c-session-sidekick-hint',
    open: STUDIO,
    steps: [LIVE_ON, ALERTED, { cmd: ['ui-hover', { id: 'sidekick' }], wait: 1500 }],
    // The kit tooltip draws its lines with no text node yet, so this state is proven by its
    // shots: "Chat says: no audio · 3 viewers" over "Open Stream Manager".
    close: [],
    finally: [COHOST_CLEAR, LIVE_OFF]
  },
  {
    // Its effect: the click opens the Stream Manager window.
    id: 'c-session-sidekick-opens-sm',
    open: STUDIO,
    steps: [LIVE_ON, LISTENING, { click: { id: 'sidekick' }, wait: 2000 }],
    window: 'stream-manager',
    windowSteps: [],
    close: [CLOSE_SM],
    finally: [CLOSE_SM, COHOST_CLEAR, LIVE_OFF]
  },
  {
    // Not live: no Sidekick row (`{live ? <CohostSessionRow /> : null}`).
    id: 'c-session-not-live',
    open: STUDIO,
    steps: [LIVE_OFF],
    close: []
  }
]

export const ROWS = [
  {
    row: 'P164',
    title: '"Sidekick" (co-host) row (live): presence',
    kind: 'control',
    states: ['c-session-sidekick-listening'],
    label: '^Sidekick, 2 questions$',
    role: 'button',
    id: 'sidekick'
  },
  {
    row: 'P164',
    title: '"Sidekick" row: viewers\' alert',
    kind: 'control',
    states: ['c-session-sidekick-alert'],
    label: '^Sidekick, Chat says: no audio · 3 viewers$',
    role: 'button',
    id: 'sidekick'
  }
]
