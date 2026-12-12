// Windows parity proof of the Library's cloud recording watch (docs/gpui/parity.md P397): a cloud recording that stops
// while the window watches shows on Library → Cloud as the latest take, saving in the cloud, until its take is listed.
//
//   node scripts/parity-proof.mjs --mitm --build target/debug --area library-cloud-watch \
//     --scenarios scripts/lib/parity-proof-library-cloud-watch.mjs \
//     --rows scripts/lib/parity-proof-library-cloud-watch.mjs --out <records dir>
//
// The Cloud list is the debug `studio-library-cloud-parity-seed` (signed in, one recording), so its re-read after the
// stop sends nothing anywhere. The recording's start and stop are `cloud.state` events pushed through the backend
// proxy (`--mitm`); nothing records, goes live or plays a sound.

const LIBRARY = { tab: 'library' }
const CLOUD_TAB = { click: { name: 'Cloud', role: 'tab' }, wait: 400 }
const LOCAL_TAB = { click: { name: 'Local', role: 'tab' }, opt: true, wait: 300 }

const RECORDING = {
  id: 'rec-watch-1',
  showId: 'show-watch',
  takeId: 'take-watch-1',
  associationKnown: true,
  liveIntervalIds: [],
  availability: 'available',
  orientation: 'h',
  startedAt: '2026-11-20T12:00:00Z',
  expiresAt: '2026-12-20T12:00:00Z',
  seconds: 300,
  bytes: 67108864,
  format: 'segments'
}
const SEED = {
  cmd: [
    'studio-library-cloud-parity-seed',
    {
      cloud: { signedIn: true, activeShowId: 'show-watch', recordings: [RECORDING], downloads: [] }
    }
  ],
  wait: 500
}
const CLEAR_SEED = {
  cmd: ['studio-library-cloud-parity-seed', { clear: true }],
  optional: true,
  wait: 300
}
const CLOUD_STATE = (recording) => ({ event: 'cloud.state', payload: { recording }, wait: 700 })

export const SCENARIOS = [
  {
    // P397: a cloud recording starts (a minute ago) and stops while Library → Cloud is open.
    id: 'lcw-stopped',
    open: LIBRARY,
    steps: [
      CLOUD_TAB,
      SEED,
      { check: { lacks: ['Saving in the cloud…'] } },
      CLOUD_STATE({ active: true, since: new Date(Date.now() - 60_000).toISOString() }),
      CLOUD_STATE({ active: false }),
      { check: { has: ['Latest take', 'Saving in the cloud…', 'Processing'], timeoutMs: 6000 } }
    ],
    close: [CLEAR_SEED, LOCAL_TAB],
    finally: [CLEAR_SEED, LOCAL_TAB]
  }
]

const text = (title, label) => ({
  row: 'P397',
  title,
  kind: 'text',
  states: ['lcw-stopped'],
  label
})

export const ROWS = [
  text('The stopped recording\'s row "Latest take"', '^Latest take$'),
  text('Its line "Saving in the cloud…"', '^Saving in the cloud…$'),
  text('Its tag "Processing"', '^Processing$')
]
