// Windows parity proof of the Schedule / Edit dialog (P860-P876, #2786).
//
// Fake data only: the capabilities and the event are the debug `destinations-upcoming-parity-seed`, and every save
// (`scheduledStreams.saveDraft`, `.create`, `.update`, `.schedule`) is a refused mitm answer, so nothing is saved or
// scheduled and no platform is asked. Open event on YouTube is never pressed.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area schedule-dialog \
//     --scenarios scripts/lib/parity-proof-schedule-dialog.mjs --rows scripts/lib/parity-proof-schedule-dialog.mjs

const LIVE = { tab: 'live' }
const OPEN_UPCOMING = { click: { role: 'tab', name: 'Upcoming' }, wait: 400 }
const ESC = { key: 'Escape', wait: 250 }

const ACCOUNTS = {
  youtube: [{ accountId: 'acct-yt-1', accountLabel: 'OrcDev Channel' }],
  x: [{ accountId: 'acct-x-1', accountLabel: '@orcdev' }]
}
const caps = (youtube = ACCOUNTS.youtube) => ({
  available: true,
  reason: null,
  accounts: ACCOUNTS.youtube,
  providers: [
    { provider: 'youtube', available: true, reason: null, accounts: youtube },
    { provider: 'x', available: true, reason: null, accounts: ACCOUNTS.x }
  ]
})

const PUBLISHED = {
  id: 'ev-yt-scheduled',
  provider: 'youtube',
  revision: 3,
  schemaVersion: 1,
  lifecycle: 'scheduled',
  operationState: 'idle',
  createUncertain: false,
  providerEventId: 'yt-bc-101',
  accountId: 'acct-yt-1',
  accountLabel: 'OrcDev Channel',
  startUtc: '2027-01-08T19:00:00Z',
  requested: {
    title: 'Friday Dev Stream',
    description: 'Live coding session',
    privacy: 'unlisted',
    madeForKids: false,
    localStart: '2027-01-08T19:00',
    timeZone: 'UTC'
  },
  watchUrl: 'https://youtube.com/watch?v=yt-bc-101',
  thumbnailState: 'none',
  lastSyncedAt: '2026-11-30T11:30:00Z'
}

const SEED = (extra = {}) => ({
  cmd: [
    'destinations-upcoming-parity-seed',
    {
      view: 'upcoming',
      loaded: true,
      refreshing: false,
      error: null,
      capabilities: caps(),
      events: [],
      interceptUrls: true,
      ...extra
    }
  ],
  wait: 400
})
const CLEAR = [
  ESC,
  ESC,
  { cmd: ['destinations-upcoming-parity-seed', { clear: true }], optional: true, wait: 300 }
]

const fail = (code, message) => ({ ok: false, error: { code, message } })
const REFUSE = (code, message) => ({
  mitm: {
    'scheduledStreams.saveDraft': fail(code, message),
    'scheduledStreams.create': fail(code, message),
    'scheduledStreams.update': fail(code, message),
    'scheduledStreams.schedule': fail(code, message),
    'scheduledStreams.get': fail('proof', 'Proof: no read back.'),
    'scheduledStreams.operation': fail('proof', 'Proof: no operation.')
  },
  wait: 200
})
const SET = (label, value) => ({ cmd: ['ui-set-value', { label, value }], wait: 500 })
const OPEN_NEW_YT = [OPEN_UPCOMING, { click: { name: 'Schedule on YouTube' }, wait: 900 }]
const OPEN_EDIT = [
  OPEN_UPCOMING,
  { click: { name: 'More actions for Friday Dev Stream' }, wait: 500 },
  { click: { name: 'Edit…' }, wait: 900 }
]
const UNREFUSE = { mitmClear: true, wait: 200 }

export const SCENARIOS = [
  {
    id: 'sch-yt-new',
    open: LIVE,
    steps: [SEED(), OPEN_UPCOMING, { click: { name: 'Schedule on YouTube' }, wait: 900 }],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-x-new',
    open: LIVE,
    steps: [SEED(), OPEN_UPCOMING, { click: { name: 'Schedule on X' }, wait: 900 }],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-yt-no-account',
    open: LIVE,
    steps: [
      SEED({ capabilities: caps([]) }),
      OPEN_UPCOMING,
      { click: { name: 'Schedule on YouTube' }, wait: 900 }
    ],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-edit',
    open: LIVE,
    steps: [
      SEED({ events: [PUBLISHED] }),
      OPEN_UPCOMING,
      { click: { name: 'More actions for Friday Dev Stream' }, wait: 500 },
      { click: { name: 'Edit…' }, wait: 900 }
    ],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-x-filled',
    open: LIVE,
    steps: [
      SEED(),
      OPEN_UPCOMING,
      { click: { name: 'Schedule on X' }, wait: 900 },
      SET('Title', 'Proof stream')
    ],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-zone-search',
    open: LIVE,
    steps: [
      SEED(),
      ...OPEN_NEW_YT,
      { click: { name: 'Time zone' }, wait: 600 },
      SET('Search time zones…', 'zzzq')
    ],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-twice',
    open: LIVE,
    steps: [
      SEED(),
      ...OPEN_NEW_YT,
      SET('Date and time', '2026-11-01T01:30'),
      { key: 'Tab', wait: 800 }
    ],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-capability',
    open: LIVE,
    steps: [
      SEED({
        capabilities: {
          ...caps(),
          providers: [
            {
              provider: 'youtube',
              available: true,
              reason: 'Proof: YouTube asks you to verify the channel before scheduling.',
              accounts: ACCOUNTS.youtube
            },
            { provider: 'x', available: true, reason: null, accounts: ACCOUNTS.x }
          ]
        }
      }),
      ...OPEN_NEW_YT
    ],
    close: CLEAR,
    finally: CLEAR
  },
  {
    id: 'sch-error',
    open: LIVE,
    steps: [
      SEED({ events: [PUBLISHED] }),
      REFUSE('proof', 'Proof: the platform refused the change.'),
      ...OPEN_EDIT,
      // Ctrl+Enter submits from inside the form (a field holds the focus).
      SET('Title', 'Friday Dev Stream, edited'),
      { key: 'Enter', mods: ['Meta'], wait: 1500 }
    ],
    close: [...CLEAR, UNREFUSE],
    finally: [UNREFUSE]
  },
  {
    id: 'sch-conflict',
    open: LIVE,
    steps: [
      SEED({ events: [PUBLISHED] }),
      REFUSE('external-change', 'Event changed. Reload before editing.'),
      ...OPEN_EDIT,
      // Ctrl+Enter submits from inside the form (a field holds the focus).
      SET('Title', 'Friday Dev Stream, edited'),
      { key: 'Enter', mods: ['Meta'], wait: 1500 }
    ],
    close: [...CLEAR, UNREFUSE],
    finally: [UNREFUSE]
  },
  {
    id: 'sch-discard',
    open: LIVE,
    steps: [
      SEED({ events: [PUBLISHED] }),
      ...OPEN_EDIT,
      SET('Title', 'Friday Dev Stream, edited'),
      { key: 'Escape', wait: 700 }
    ],
    close: [{ click: { name: 'Discard changes' }, opt: true, wait: 500 }, ...CLEAR],
    finally: CLEAR
  }
]

const control = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})
const text = (row, title, states, label, role = null, extra = {}) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role,
  ...extra
})
// A control the dialog locks: judged as words that must be disabled (a disabled control never passes as a control).
const locked = (row, title, states, label, role) =>
  text(row, title, states, label, role, { disabled: true })
const YT = ['sch-yt-new']
const X = ['sch-x-new']
const EDIT = ['sch-edit']

export const ROWS = [
  text('P860', 'Title "Schedule on YouTube"', YT, '^Schedule on YouTube$', 'dialog'),
  text('P860', 'Title "Edit YouTube event"', EDIT, '^Edit YouTube event$', 'dialog'),
  control('P861', '"YouTube channel"', YT, '^YouTube channel$', 'combo-box'),
  control('P861', '"X account"', X, '^X account$', 'combo-box'),
  locked('P861', 'Locked when editing', EDIT, '^YouTube channel$', 'combo-box'),
  text(
    'P862',
    '"Sign in to YouTube … first."',
    ['sch-yt-no-account'],
    '^Sign in to YouTube in Destinations → Setup first\\.$'
  ),
  control('P862', '"Open Setup"', ['sch-yt-no-account'], '^Open Setup$', 'button'),
  control('P863', '"Title"', YT, '^Title$', 'text-input'),
  control('P863', '"Description"', YT, '^Description$', 'multiline-text-input'),
  text('P863', '"Privacy"', YT, '^Privacy$', 'radio-group'),
  control('P863', 'Privacy "Unlisted"', YT, '^Unlisted$', 'radio-button'),
  control('P864', '"Date and time"', YT, '^Date and time$', 'text-input'),
  text('P864', 'Its summary', YT, '^[A-Z][a-z]{2}, [A-Z][a-z]{2} \\d+, \\d+:\\d{2} [AP]M'),
  control('P865', '"Planned end"', X, '^Planned end$', 'text-input'),
  control('P866', '"Time zone"', YT, '^Time zone$', 'button'),
  control(
    'P866',
    '"Search time zones…"',
    ['sch-zone-search'],
    '^Search time zones…$',
    'text-input'
  ),
  text('P866', '"No time zones found."', ['sch-zone-search'], '^No time zones found\\.$'),
  control(
    'P867',
    '"This time happens twice"',
    ['sch-twice'],
    '^This time happens twice$',
    'combo-box'
  ),
  text('P867', 'Its alert', ['sch-twice'], '^This local time occurs twice\\.', 'alert'),
  control('P868', '"Keep replay available"', X, '^Keep replay available$', 'switch'),
  control('P869', '"Made for kids"', YT, '^Made for kids$', 'combo-box'),
  locked('P869', 'Locked once published', EDIT, '^Made for kids$', 'combo-box'),
  text('P869', 'Why it is locked', EDIT, '^Change audience in YouTube Studio, then refresh\\.$'),
  control('P870', '"Choose thumbnail…"', YT, '^Choose thumbnail…$', 'button'),
  text('P870', 'Its hint', YT, '^JPEG or PNG, 16:9\\.'),
  text('P871', '"Event created."', EDIT, '^Event created\\.$', 'status'),
  control('P871', '"Open event on YouTube"', EDIT, '^Open event on YouTube$', 'button'),
  text(
    'P872',
    '"This event changed while you were editing"',
    ['sch-conflict'],
    '^This event changed while you were editing$',
    'status'
  ),
  control('P872', '"Reload latest changes"', ['sch-conflict'], '^Reload latest changes$', 'button'),
  text('P873', 'Save failure', ['sch-error'], "^Couldn't update the event\\.", 'alert'),
  text(
    'P873',
    'Capability warning',
    ['sch-capability'],
    '^Proof: YouTube asks you to verify',
    'status'
  ),
  control('P874', '"Cancel"', ['sch-x-filled'], '^Cancel$', 'button'),
  control('P874', '"Save draft"', ['sch-x-filled'], '^Save draft$', 'button'),
  control('P875', '"Schedule on X"', ['sch-x-filled'], '^Schedule on X$', 'button'),
  control('P875', '"Update event"', EDIT, '^Update event$', 'button'),
  text('P875', 'Its Ctrl+Enter chip', EDIT, '^Ctrl\\+Enter$'),
  text(
    'P875',
    'Ctrl+Enter submits from a field',
    ['sch-error'],
    "^Couldn't update the event\\.",
    'alert'
  ),
  text('P876', 'Dialog "Discard changes?"', ['sch-discard'], '^Discard changes\\?$', 'dialog'),
  control('P876', '"Keep editing"', ['sch-discard'], '^Keep editing$', 'button'),
  control('P876', '"Discard changes"', ['sch-discard'], '^Discard changes$', 'button')
]
