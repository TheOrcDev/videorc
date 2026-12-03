// Parity proof scenarios and rows for the Show stage's Program card (slice D):
// - P387 "Muted for takeover" beside the title while a takeover is on air
// - P392 the lines under the frame (the avatar's refusal, the scene's line)
// - P393 the Avatar/Graphics opt-in chips, which open Guests
//
//   pnpm proof:parity --build <dir> --scenarios scripts/lib/parity-proof-show-stage-program.mjs \
//     --rows scripts/lib/parity-proof-show-stage-program.mjs --out <records dir>
//
// Fake data only: `gallery-seed-show-stage kind=program` is a live managed
// show whose program page reports its stage, with seeded presentation topics;
// the takeover is one of the baseline profile's own (no network, no room).

const STUDIO = { tab: 'studio' }
const SEED = { cmd: ['gallery-seed-show-stage', { kind: 'program' }], wait: 900 }
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }
const TAKEOVER = { click: { name: 'takeover-be-right-back', role: 'button' }, wait: 900 }
const TAKEOVER_OFF = {
  click: { name: 'takeover-be-right-back', role: 'button' },
  opt: true,
  wait: 600
}

export const SCENARIOS = [
  // The Program preview with its lines and chips.
  {
    id: 'program-lines-chips',
    open: STUDIO,
    steps: [SEED],
    close: [UNSEED],
    finally: [UNSEED]
  },
  // A takeover on air over the managed program: the muted badge.
  {
    id: 'program-takeover-muted',
    open: STUDIO,
    steps: [SEED, TAKEOVER],
    close: [TAKEOVER_OFF, UNSEED],
    finally: [TAKEOVER_OFF, UNSEED]
  },
  // The chips' handler: a click opens Guests.
  {
    id: 'program-chips-open-guests',
    open: STUDIO,
    steps: [SEED, { click: { id: 'show-stage-program-opt-ins' }, wait: 900 }],
    close: [{ cmd: ['open-tab', { tab: 'studio' }], wait: 400 }, UNSEED],
    finally: [UNSEED]
  }
]

export const ROWS = [
  {
    row: 'P387',
    title: 'Program "Muted for takeover" badge (takeover on air, managed program)',
    kind: 'text',
    states: ['program-takeover-muted'],
    label: '^Muted for takeover\\. Your audience can.t hear you',
    id: 'show-stage-program-muted'
  },
  {
    row: 'P392',
    title: 'Program avatar refusal line',
    kind: 'text',
    states: ['program-lines-chips'],
    label: "^The avatar couldn't be drawn on the program\\.$",
    id: 'show-stage-avatar-reason'
  },
  {
    row: 'P392',
    title: 'Program scene status line (with the background note)',
    kind: 'text',
    states: ['program-lines-chips'],
    label: '^Scene drawn by each output · Preview reconstruction · Background shows still: ',
    id: 'show-stage-scene-status'
  },
  {
    row: 'P393',
    title: 'Program opt-in chips button (Avatar on · Graphics on → Guests)',
    kind: 'control',
    states: ['program-lines-chips'],
    label: '^Avatar on · Graphics on\\. Open Guests$',
    role: 'button'
  },
  {
    row: 'P393',
    title: 'Program opt-in chips open Guests (handler effect)',
    kind: 'text',
    states: ['program-chips-open-guests'],
    // The Guests page's own Close the room (the Show stage's has its own id).
    label: '^Close the room$',
    role: 'button',
    id: 'guests-close-room'
  }
]
