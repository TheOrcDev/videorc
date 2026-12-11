// Parity proof scenarios and rows for the Show stage's Program card (slice D):
// - P386 the Program state badge beside the title (the program page's report:
//   "Confirmed", "Updating", "Unconfirmed", "Out of date"), its sentence on
//   hover, and no badge over a node show's return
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
// P386: the badge's sentence, hovered and shot.
const HOVER_STATE = [
  { cmd: ['ui-hover', { id: 'show-stage-program-state' }], wait: 900 },
  { shot: 'tooltip' }
]
const seedProgram = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 900 })
const SEED = { cmd: ['gallery-seed-show-stage', { kind: 'program' }], wait: 900 }
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }
const TAKEOVER = { click: { name: 'Takeover Be Right Back', role: 'button' }, wait: 900 }
const TAKEOVER_OFF = {
  click: { name: 'Takeover Be Right Back', role: 'button' },
  opt: true,
  wait: 600
}

export const SCENARIOS = [
  // P386: each report the program page can give, with the badge's sentence.
  ...['program-confirmed', 'program-updating', 'program', 'program-stale'].map((kind) => ({
    id: `program-state-${kind === 'program' ? 'unconfirmed' : kind.slice('program-'.length)}`,
    open: STUDIO,
    steps: [seedProgram(kind), ...HOVER_STATE],
    close: [UNSEED],
    finally: [UNSEED]
  })),
  // P386: a node show's Program is the runner's return, with no report and
  // no badge (the tree dump has no `show-stage-program-state`).
  {
    id: 'program-state-node-return',
    open: STUDIO,
    steps: [{ cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 900 }],
    close: [UNSEED],
    finally: [UNSEED]
  },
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
    // The chips sit under the Program frame, below the status bar at the
    // proof's window height: scroll the column up before clicking them.
    steps: [
      SEED,
      { cmd: ['ui-hover', { id: 'show-stage-scene-status' }], wait: 300 },
      { scroll: { dy: 400 }, wait: 500 },
      { click: { id: 'show-stage-program-opt-ins' }, wait: 900 }
    ],
    close: [{ cmd: ['open-tab', { tab: 'studio' }], wait: 400 }, UNSEED],
    finally: [UNSEED]
  }
]

export const ROWS = [
  {
    row: 'P386',
    title: 'Program state badge "Confirmed" (success), sentence on hover',
    kind: 'text',
    states: ['program-state-confirmed'],
    label:
      '^Confirmed\\. The program page reports drawing this stage\\. This preview is redrawn here\\.$',
    id: 'show-stage-program-state'
  },
  {
    row: 'P386',
    title: 'Program state badge "Updating" (warning), sentence on hover',
    kind: 'text',
    states: ['program-state-updating'],
    label:
      '^Updating\\. The program page still draws an earlier stage\\. Your change is on its way\\.$',
    id: 'show-stage-program-state'
  },
  {
    row: 'P386',
    title: 'Program state badge "Unconfirmed" (warning), sentence on hover',
    kind: 'text',
    states: ['program-state-unconfirmed'],
    label:
      "^Unconfirmed\\. The program page didn't say which stage it drew\\. This preview may differ\\.$",
    id: 'show-stage-program-state'
  },
  {
    row: 'P386',
    title: 'Program state badge "Out of date" (warning), sentence on hover',
    kind: 'text',
    states: ['program-state-stale'],
    label:
      '^Out of date\\. The program page has not reported for a while\\. This preview may be old\\.$',
    id: 'show-stage-program-state'
  },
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
