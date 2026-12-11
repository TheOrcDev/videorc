// Parity proof scenarios and rows for Guests → Room "On the program" and the
// people's thumbs (slice F):
// - P902 "Avatar on the program", P903 "Show the avatar to guests",
//   P904 "Graphics on the program" switches (a managed show)
// - P917 the person thumb on Who's here rows
//
//   pnpm proof:parity --build <dir> --scenarios scripts/lib/parity-proof-guests-program.mjs \
//     --rows scripts/lib/parity-proof-guests-program.mjs --out <records dir>
//
// Fake data only: `gallery-seed-show-stage kind=program` is a live managed
// show with seeded presentation topics (no network, no room). The switches'
// handler effect is proven from the app log by the lane's handler-effect run.

const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }

export const SCENARIOS = [
  {
    id: 'guests-on-the-program',
    open: { tab: 'studio' },
    steps: [
      { cmd: ['gallery-seed-show-stage', { kind: 'program' }], wait: 1200 },
      { cmd: ['open-tab', { tab: 'guests' }], wait: 1200 }
    ],
    close: [{ cmd: ['open-tab', { tab: 'studio' }], wait: 400 }, UNSEED],
    finally: [UNSEED]
  },
  {
    id: 'guests-people-thumbs',
    open: { tab: 'studio' },
    steps: [
      { cmd: ['gallery-seed-show-stage', { kind: 'program' }], wait: 1200 },
      { cmd: ['open-tab', { tab: 'guests' }], wait: 1200 },
      { scroll: { dy: 700 }, wait: 400 }
    ],
    close: [{ cmd: ['open-tab', { tab: 'studio' }], wait: 400 }, UNSEED],
    finally: [UNSEED]
  }
]

export const ROWS = [
  {
    row: 'P902',
    title: 'Guests "Avatar on the program" switch',
    kind: 'control',
    states: ['guests-on-the-program'],
    label: '^Avatar on the program$',
    id: 'guests-program-avatar-switch'
  },
  {
    row: 'P903',
    title: 'Guests "Show the avatar to guests" switch (while the avatar is on)',
    kind: 'control',
    states: ['guests-on-the-program'],
    label: '^Show the avatar to guests$',
    id: 'guests-program-avatar-guests-switch'
  },
  {
    row: 'P904',
    title: 'Guests "Graphics on the program" switch',
    kind: 'control',
    states: ['guests-on-the-program'],
    label: '^Graphics on the program$',
    id: 'guests-program-graphics-switch'
  },
  {
    row: 'P917',
    title: 'Guests person thumb (camera, or the camera-off letter)',
    kind: 'text',
    states: ['guests-people-thumbs', 'guests-on-the-program'],
    label: '^Grace: Camera off$',
    id: 'guests-person-thumb-g_grace'
  }
]
