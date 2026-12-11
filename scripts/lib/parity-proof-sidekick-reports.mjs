// Windows parity proof for Sidekick → Reports (docs/gpui/parity.md P1218-P1227): the "Stream report" section, Markers,
// the Stream picker, the error alert with Try again, the empty state, the Sidekick-off note, the chat platform chips
// (their tooltip words), the report's lists, the summary lock, and "Show all" / "Show fewer".
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sidekick-reports \
//     --scenarios scripts/lib/parity-proof-sidekick-reports.mjs \
//     --rows scripts/lib/parity-proof-sidekick-reports.mjs
//
// Fake data only. The proof profile starts with no sessions and no report, so the empty state is the page as it
// opens. Every other state is answered by the backend proxy (`--mitm`): `sessions.list` names two ended streams and
// `cohost.report.get` answers a made-up report, then a pushed `cohost.report.saved` makes the tab ask again. The
// account is signed in on Basic, so the audience summary is locked. Markers (the Library player), the lock's View
// Premium and the picker's rows are never pressed. Nothing plays, no microphone is opened and nothing goes live.

const ACCOUNT = { status: 'signed-in', username: 'proof', displayName: 'Proof Person' }
export const LAUNCH = {
  initOverrides: {
    'account.get': { ok: true, payload: ACCOUNT }
  }
}

const REPORTS = { tab: 'ai', subTab: 'reports' }
const ok = (payload) => ({ ok: true, payload })
const fail = (code) => ({ ok: false, error: { code, message: 'Proof: the report store refused.' } })
// The tab asks again on every saved report.
const RELOAD = {
  event: 'cohost.report.saved',
  payload: { sessionId: 'proof-stream-2' },
  wait: 2500
}
const CLEAR = [{ mitmClear: true, wait: 100 }, RELOAD]

const SESSIONS = {
  sessions: [
    {
      id: 'proof-stream-2',
      title: 'Rust night',
      startedAt: '2026-12-10T20:00:00Z',
      durationMs: 5_400_000,
      mode: 'record+stream',
      status: 'completed'
    },
    {
      id: 'proof-stream-1',
      title: 'Friday stream',
      startedAt: '2026-12-04T20:00:00Z',
      durationMs: 3_600_000,
      mode: 'stream',
      status: 'completed'
    }
  ]
}

const at = (minute) => `2026-12-10T20:${String(minute).padStart(2, '0')}:00Z`
const question = (id, text, outcome, extra = {}) => ({
  id,
  text,
  priority: 'normal',
  firstSeenAt: at(10),
  outcome,
  ...extra
})
// Seven lines said on stream: one more than the list shows before "Show all".
const SAID = [
  ['greeting', 'Welcome, Ada!'],
  ['answer', '@Ada Rust today!'],
  ['manual', 'brb'],
  ['banter', 'That compile took a while.'],
  ['greeting', 'Welcome Bo and Kim!'],
  ['answer', '@Bo the keyboard is a split one.'],
  ['community', 'The schedule is on the channel page.']
].map(([trigger, text], index) => ({ id: `said-${index}`, at: at(5 + index), trigger, text }))

const REPORT = {
  version: 1,
  sessionId: 'proof-stream-2',
  startedAt: '2026-12-10T20:00:30Z',
  endedAt: '2026-12-10T21:30:00Z',
  segments: 1,
  streamTitle: 'Rust night',
  messagesSeen: 84,
  shownOnStream: 2,
  questions: {
    total: 2,
    markedAnswered: 0,
    dismissed: 0,
    replied: 1,
    answeredOnAir: 0,
    restored: 0,
    shownOnStream: 0,
    items: [
      question('q1', 'What keyboard is that?', 'replied'),
      question('q2', 'Which editor theme?', 'open', {
        askers: ['Ada', 'Grace'],
        platforms: ['twitch', 'youtube'],
        priority: 'high',
        firstSeenAt: at(20)
      })
    ]
  },
  flags: { raised: 2, dismissed: 1 },
  promises: {
    heard: 2,
    kept: 1,
    dismissed: 0,
    reminded: 1,
    open: [{ text: 'Giveaway at 100 viewers', firstSeenAt: at(5) }]
  },
  greetings: {
    firstTimers: 3,
    firstTimersGreeted: 2,
    byVoice: 1,
    byChat: 1,
    onStream: 0,
    manual: 0
  },
  alerts: [
    { kind: 'audio', peakViewers: 3, active: true, firstSeenAt: at(40) },
    { kind: 'game', peakViewers: 1, active: false, firstSeenAt: at(52) }
  ],
  recap: { offered: 1, drafted: 0, dismissed: 1 },
  commands: { highlighted: 3, cleared: 1, removed: 1 },
  posts: [
    {
      id: 'post-1',
      at: at(15),
      trigger: 'answer',
      text: '@Grace the theme is the default dark one.',
      destinations: ['twitch', 'youtube'],
      result: 'sent'
    }
  ],
  said: SAID,
  community: {
    regularsBack: 12,
    regulars: [
      { name: 'Ada', platform: 'twitch', platforms: ['twitch', 'youtube'], streams: 14 },
      { name: 'Bo', platform: 'kick', streams: 3 }
    ],
    newRegulars: 1,
    comebacks: 2,
    firstTimers: 5,
    firstTimersStayed: 3,
    milestones: [{ name: 'Kim', platform: 'twitch', milestone: { kind: 'streams', value: 10 } }],
    linksMade: 1,
    memoriesLearned: 0,
    optOuts: 1
  }
}
const MOMENTS = [
  {
    startMs: 280_000,
    endMs: 325_000,
    reason: 'Chat spiked: 9 messages in 30s',
    excerpt: 'chat is going wild right now',
    source: 'chat'
  },
  { startMs: 724_200, endMs: 754_200, reason: 'Marked', excerpt: '', source: 'manual' },
  {
    startMs: 1_275_400,
    endMs: 1_312_000,
    reason: "You said 'clip that'",
    excerpt: 'and it actually works first try',
    source: 'voice'
  }
]
const CHAT = {
  messages: 84,
  byPlatform: [
    { platform: 'twitch', messages: 60 },
    { platform: 'youtube', messages: 24 }
  ]
}
const PAYLOAD = { sessionId: 'proof-stream-2', report: REPORT, moments: MOMENTS, chat: CHAT }

const answers = (report) => ({
  mitm: { 'sessions.list': ok(SESSIONS), 'cohost.report.get': report },
  wait: 100
})
const FULL = [answers(ok(PAYLOAD)), RELOAD]
const state = (id, steps, close = CLEAR, fin = CLEAR) => ({
  id,
  open: REPORTS,
  steps,
  close,
  finally: fin
})

export const SCENARIOS = [
  // P1222: no stream yet, so the empty state.
  state('rp-empty', [], [], []),
  // P1218-P1220, P1224-P1227: a whole report.
  state('rp-full', FULL),
  // P1227: the capped list opened.
  state('rp-expanded', [...FULL, { click: { name: 'Show all 7', role: 'button' }, wait: 900 }]),
  // P1223: a stream Sidekick sat out.
  state('rp-off', [answers(ok({ ...PAYLOAD, report: null })), RELOAD]),
  // P1221: the report can't be read.
  state('rp-error', [answers(fail('report-unreadable')), RELOAD])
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
const text = (row, title, states, label, role = null, extra = {}) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role,
  ...extra
})
const FULLS = ['rp-full']
const list = (name, count) => text('P1225', `List "${name}"`, FULLS, `^${name} · ${count}$`, 'list')

export const ROWS = [
  text('P1218', 'Section "Stream report"', FULLS, '^Stream report$', 'heading'),
  control('P1219', '"Markers"', FULLS, '^Markers$', 'button'),
  control('P1220', '"Stream" picker', FULLS, '^Stream$', 'combo-box'),
  text(
    'P1221',
    'Error "Couldn\'t read this report."',
    ['rp-error'],
    "^Couldn't read this report\\.$"
  ),
  control('P1221', '"Try again"', ['rp-error'], '^Try again$', 'button'),
  text('P1222', 'Empty "No stream reports yet"', ['rp-empty'], '^No stream reports yet$'),
  text(
    'P1222',
    'Its line',
    ['rp-empty'],
    '^The report appears here after your first stream with Sidekick\\.$'
  ),
  text(
    'P1223',
    'Note "Sidekick was off for this stream."',
    ['rp-off'],
    '^Sidekick was off for this stream\\.$'
  ),
  text('P1224', 'Twitch chip says its count', FULLS, '^Twitch: 60 messages$', 'group'),
  text('P1224', 'YouTube chip says its count', FULLS, '^YouTube: 24 messages$', 'group'),
  list('Said on stream', 7),
  list('Posted as you', 1),
  list('Missed questions', 1),
  list('Open promises', 1),
  list('Moments', 3),
  list('Alerts', 2),
  text('P1225', 'Row "Commands"', FULLS, '^Commands$'),
  list('Regulars back', 2),
  list('Milestones', 1),
  text(
    'P1226',
    'Summary lock says why',
    FULLS,
    '^Sidekick writes two sentences about your audience with Premium\\.$'
  ),
  control('P1227', '"Show all 7"', FULLS, '^Show all 7$', 'button'),
  control('P1227', '"Show fewer"', ['rp-expanded'], '^Show fewer$', 'button')
]
