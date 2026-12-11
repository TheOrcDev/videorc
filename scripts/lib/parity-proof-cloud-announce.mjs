// Windows parity proof for "Videorc Cloud is on" and its Open Destinations (docs/gpui/parity.md P782): the notice
// shows once the cloud status says it is due (`announce`), and Open Destinations brings Destinations' Videorc Cloud
// section into view.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area cloud-announce \
//     --scenarios scripts/lib/parity-proof-cloud-announce.mjs --rows scripts/lib/parity-proof-cloud-announce.mjs
//
// Fake data only: the cloud status is a pushed `cloud.state` event, and the proxy answers `cloud.announce.seen` (the
// app telling the backend it showed) with the same status, no longer due. Nothing reaches Videorc Cloud.

const STUDIO = { tab: 'studio' }
const BELL = { cmd: ['ui-click', { id: 'notification-bell' }], wait: 1200 }

const CLOUD = {
  entitled: true,
  plan: 'premium',
  connected: true,
  settings: { enabled: true },
  allowance: { enabled: true, talkShows: true }
}
const ANNOUNCE = [
  { mitm: { 'cloud.announce.seen': { ok: true, payload: { ...CLOUD, announce: false } } } },
  { event: 'cloud.state', payload: { ...CLOUD, announce: true }, wait: 1500 }
]
const TITLE = 'Videorc Cloud is on'

export const SCENARIOS = [
  // The notice, read in the notification centre.
  {
    id: 'ca-announced',
    open: STUDIO,
    steps: [...ANNOUNCE, BELL, { check: { has: [TITLE] } }],
    // The bell closes the centre it opened (Escape leaves it open for the next look's bell, which would close it).
    close: [BELL],
    finally: [{ mitmClear: true }]
  },
  // Its Open Destinations: Destinations, at Videorc Cloud.
  {
    id: 'ca-open-destinations',
    open: STUDIO,
    steps: [
      ...ANNOUNCE,
      BELL,
      { click: { name: 'Open Destinations', role: 'button' }, wait: 1500 },
      { check: { has: [{ role: 'heading', label: 'Destinations' }] } }
    ],
    finally: [{ mitmClear: true }]
  }
]

const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role
})

export const ROWS = [
  text('P782', '"Videorc Cloud is on"', ['ca-announced'], '^Videorc Cloud is on$'),
  text('P782', 'Destinations at Videorc Cloud', ['ca-open-destinations'], '^Videorc Cloud$')
]
