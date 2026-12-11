// Windows parity proof for the Guests page's Separate files section (docs/gpui/parity.md P932-P936): "Record separate
// files" with its line, the Guests consent list, the Files list for this take, the notes (a refusal, a take that
// couldn't be read), and the "Record separate files?" question with its lines, cost, "I agree…" and "Turn on separate
// files".
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area guests-iso \
//     --scenarios scripts/lib/parity-proof-guests-iso.mjs \
//     --rows scripts/lib/parity-proof-guests-iso.mjs
//
// Fake data only. The room is the debug `gallery-seed-show-stage` open room (no LiveKit, no network). Separate files
// are the backend proxy's answers to `cloud.iso.status` (`--mitm`); the take is the shared fixture
// `protocol-fixtures/cloud-source-iso.json`. The switch is pressed only while separate files are off, which only asks;
// the question is cancelled, "I agree…" is never ticked and nothing is turned on, off or spent.

import { readFileSync } from 'node:fs'

const FIXTURE = JSON.parse(
  readFileSync(new URL('../../protocol-fixtures/cloud-source-iso.json', import.meta.url), 'utf8')
)

const GUESTS = { tab: 'guests' }
const SEED = { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 2500 }
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }
const DOWN = { scroll: { dy: 5000 }, wait: 500 }
const UP = { scroll: { dy: -5000 }, wait: 300 }
const CANCEL = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]
const AVAILABLE = { enabled: true, productionQualified: true }
const status = (iso) => ({
  mitm: { 'cloud.iso.status': { ok: true, payload: { availability: AVAILABLE, iso } } }
})
const OFF = status({ request: null, guestConsent: [], takes: [] })
const ON = status({
  request: { consent: true, maxActiveEntries: 12, maxMinutes: 120, costCeilingMicros: 1440000 },
  guestConsent: [{ identity: 'g_ada', atMs: 1799999996000 }],
  lastRefusal: { reason: 'take-limit', atMs: 1800000000000 },
  takes: [
    { manifest: FIXTURE.valid, programRecordingId: 'rec_proof' },
    { manifest: { v: 1, kind: 'videorc.cloud-iso' }, programRecordingId: 'rec_broken' }
  ]
})
const SECTION = {
  check: { has: [{ role: 'switch', label: 'Record separate files' }], timeoutMs: 6000 }
}

const state = (id, mitm, steps, close = []) => ({
  id,
  open: GUESTS,
  steps: [mitm, SEED, SECTION, DOWN, ...steps],
  close,
  finally: [...CANCEL, UP, UNSEED, { mitmClear: true }]
})

export const SCENARIOS = [
  // P932: off, with the room open (the switch asks first).
  state('iso-off', OFF, []),
  // P936: the question the switch asks.
  state('iso-question', OFF, [
    { click: { name: 'Record separate files', role: 'switch' }, wait: 800 },
    { check: { has: [{ role: 'button', label: 'Turn on separate files' }], timeoutMs: 4000 } }
  ]),
  // P936: the box ticked turns its button on (Cancel closes the dialog; nothing is turned on).
  state('iso-agreed', OFF, [
    { click: { name: 'Record separate files', role: 'switch' }, wait: 800 },
    { check: { has: [{ role: 'button', label: 'Turn on separate files' }], timeoutMs: 4000 } },
    {
      click: { name: 'I agree to record separate files of this show.', role: 'check-box' },
      wait: 500
    }
  ]),
  // P932-P935: on for this show, Ada agreed, a take with its files, a refusal and a take that couldn't be read.
  state('iso-on', ON, [])
]

const control = (row, title, states, label, role, extra = {}) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role,
  ...extra
})
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

const OFF_S = ['iso-off']
const ON_S = ['iso-on']
const Q = ['iso-question']

export const ROWS = [
  text('P932', 'Section "Separate files"', OFF_S, '^Separate files$', 'heading'),
  text(
    'P932',
    'Its line',
    OFF_S,
    '^Videorc Cloud can also record each person and each source as its own file'
  ),
  control('P932', '"Record separate files"', OFF_S, '^Record separate files$', 'switch'),
  text(
    'P932',
    'Off, with the limits',
    OFF_S,
    '^Off\\. Up to 12 files at once, for up to 2 hours\\.$'
  ),
  text(
    'P932',
    'On, with the limits',
    ON_S,
    '^On for this show\\. Up to 12 files at once, for up to 2 hours\\.$'
  ),
  text('P933', 'The list "Guests"', ON_S, '^Guests$', 'list'),
  text('P933', "Ada's row", ON_S, '^Ada$', 'label'),
  text('P933', 'Her consent', ON_S, '^Agreed$'),
  text('P934', 'The list "Files"', ON_S, '^Files$', 'list'),
  text('P934', 'The host camera file', ON_S, '^Your camera$', 'label'),
  text('P934', 'Its status', ON_S, '^Saved$', 'label'),
  text('P935', 'The refusal', ON_S, '^This show has reached its number of separate recordings\\.$'),
  text('P935', 'The unreadable take', ON_S, "^A take's separate files couldn't be read\\.$"),
  text('P936', 'The question', Q, '^Record separate files\\?$', 'dialog'),
  text(
    'P936',
    'What the host gives',
    Q,
    '^• Your camera, microphone and screen, each as its own file\\.$'
  ),
  text('P936', 'What guests give', Q, '^• Each guest who agrees: '),
  text(
    'P936',
    'The limits',
    Q,
    "^Up to 12 files at once, for up to 2 hours\\. Files are kept as long as the show's recording"
  ),
  text('P936', 'The cost', Q, '^Estimated cost: up to \\$'),
  control(
    'P936',
    '"I agree…"',
    Q,
    '^I agree to record separate files of this show\\.$',
    'check-box'
  ),
  control('P936', '"Turn on separate files"', Q, '^Turn on separate files$', 'button', {
    disabled: true
  }),
  control('P936', '"Cancel"', Q, '^Cancel$', 'button'),
  control(
    'P936',
    '"I agree…" ticked',
    ['iso-agreed'],
    '^I agree to record separate files of this show\\.$',
    'check-box'
  ),
  control(
    'P936',
    '"Turn on separate files" once agreed',
    ['iso-agreed'],
    '^Turn on separate files$',
    'button'
  )
]
