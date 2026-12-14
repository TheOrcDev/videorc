// Parity proof scenarios and rows for Sidekick → Clean cut and its review (P1228-P1255, the lines not proved yet on
// Windows): the lock, the auto switch, the recordings list, the kinds of cut, the job's states and actions, cloud-AI
// consent, and the review's toolbar, chips, transcript, footer and fallback states.
//
//   pnpm proof:parity --mitm --build <dir> --area clean-cut \
//     --scenarios scripts/lib/parity-proof-clean-cut.mjs \
//     --rows scripts/lib/parity-proof-clean-cut.mjs --out <records dir>
//
// Fake data only, answered by the backend proxy (`--mitm`): a signed-in Premium account with cloud AI, the recordings
// (their files don't exist, so the review's player has nothing to play, except in P1247's two states below), the cut jobs, the cut list and the
// transcript. Nothing is cut, rendered, saved, discarded, revealed or opened: the consent dialog and Leave without
// saving are cancelled, and Show in Explorer and Open in Library are never pressed. The kinds-of-cut chip pressed in
// the review changes only the unsaved draft, which Leave without saving keeps.
//
// P1247's play and seek keys need a player with something to play, so two states (`cc-review-play-key`,
// `cc-review-seek-keys`) give "Building a Rust CLI" the newest of the seeding launch's own takes: its id and file, read
// from the proof profile's database, stand in for rec-1 in the same fake answers, and the real backend plays it. That
// take is the seed's 12 s test pattern. Before Space plays it the player is muted, and the state checks the button reads
// Unmute, so nothing is heard; it pauses at once. ← → seek it paused. Ask the owner before running the Space state anyway.

import { existsSync } from 'node:fs'
import { join } from 'node:path'

const CLEAN_CUT = { tab: 'ai', subTab: 'clean-cut' }
const ok = (payload) => ({ ok: true, payload })
const fail = (code) => ({ ok: false, error: { code, message: 'Proof: no network.' } })
const day = (n, hour = 14) => `2026-12-${String(n).padStart(2, '0')}T${hour}:00:00Z`

const recording = (id, title, n, durationMs = 600_000) => ({
  id,
  title,
  startedAt: day(n),
  status: 'completed',
  mode: 'record',
  mp4Path: `C:/nonexistent/${id}.mp4`,
  durationMs,
  finalizationState: 'finalized',
  healthEventCount: 0,
  sessionLogCount: 0,
  aiArtifactCount: 0,
  commentCount: 0
})
const RECORDINGS = [
  recording('rec-1', 'Building a Rust CLI', 9, 2_530_000),
  recording('rec-2', 'Synth build', 8),
  recording('rec-3', 'Pedal teardown', 7),
  recording('rec-4', 'Kitchen timer', 6),
  recording('rec-5', 'Q and A', 5),
  recording('rec-6', 'Sunday stream', 4),
  recording('rec-7', 'First stream', 3),
  {
    ...recording('out-1', 'Building a Rust CLI (clean cut)', 9, 1_865_000),
    startedAt: day(9, 15),
    cleanCutOfSessionId: 'rec-1',
    cleanCutMode: 'clean'
  }
]
const BY_KIND = [
  { kind: 'filler', count: 1, ms: 300 },
  { kind: 'retake', count: 1, ms: 2000 }
]
const JOB_DONE = {
  id: 'job-done',
  sourceSessionId: 'rec-1',
  mode: 'clean',
  state: 'completed',
  progress: 1,
  edlRevision: 1,
  edlSummary: { durationMs: 2_530_000, keptMs: 1_865_000, removalCount: 2, byKind: BY_KIND },
  outputSessionId: 'out-1',
  createdAt: day(9, 15),
  updatedAt: day(9, 16)
}
const JOB_RUNNING = {
  id: 'job-run',
  sourceSessionId: 'rec-2',
  mode: 'clean',
  state: 'transcribing',
  progress: 0.4,
  edlRevision: 0,
  createdAt: day(8, 15),
  updatedAt: day(8, 16)
}
const JOB_FAILED = {
  id: 'job-fail',
  sourceSessionId: 'rec-3',
  mode: 'clean',
  state: 'failed',
  progress: 0.9,
  edlRevision: 1,
  edlSummary: { durationMs: 600_000, keptMs: 500_000, removalCount: 3, byKind: [] },
  errorCode: 'render-invalid',
  errorMessage: 'Proof: the render failed.',
  createdAt: day(7, 15),
  updatedAt: day(7, 16)
}
// A condensed cut of the same recording: the Condensed side offers "Make again".
const JOB_CONDENSED = {
  ...JOB_DONE,
  id: 'job-condensed',
  mode: 'condensed',
  outputSessionId: undefined,
  createdAt: day(9, 14),
  updatedAt: day(9, 14)
}
const removal = (id, startMs, endMs, kind, reason, enabled = true) => ({
  id,
  startMs,
  endMs,
  startFrame: Math.round((startMs * 30) / 1000),
  endFrame: Math.round((endMs * 30) / 1000),
  kind,
  reason,
  enabled
})
const EDL = {
  version: 1,
  sourceIdentity: { path: 'C:/nonexistent/rec-1.mp4', sizeBytes: 1000 },
  frameRate: { num: 30, den: 1 },
  durationMs: 10_000,
  removals: [
    removal('r-filler', 400, 700, 'filler', 'um'),
    removal('r-retake', 800, 2800, 'retake', 'said again below'),
    removal('r-silence', 2800, 4000, 'silence', '', false)
  ],
  stats: { keptMs: 7700, byKind: BY_KIND }
}
// The condensed cut: one part left out (2.8–4 s); the review shows each part's header with its own button.
const EDL_CONDENSED = {
  ...EDL,
  removals: [removal('c-1', 2800, 4000, 'condensed', 'off topic')],
  stats: { keptMs: 8800, byKind: BY_KIND }
}
const WORDS = [
  ['So', 0, 300],
  ['um', 400, 700, true],
  ['today', 800, 1200],
  ['we', 1300, 1500],
  ['build', 1600, 2000],
  ['a', 2100, 2200],
  ['synth', 2300, 2700],
  ['today', 4000, 4400],
  ['we', 4500, 4700],
  ['build', 4800, 5200],
  ['a', 5300, 5400],
  ['tiny', 5500, 5900],
  ['synth', 6000, 6500]
].map(([text, startMs, endMs, filler]) => ({ text, startMs, endMs, ...(filler ? { filler } : {}) }))
const TRANSCRIPT = {
  jobId: 'job-done',
  language: 'en',
  words: WORDS,
  segments: [
    { id: 's1', startMs: 0, endMs: 2700 },
    { id: 's2', startMs: 4000, endMs: 6500 }
  ]
}
const REPORT = {
  moments: [
    { source: 'voice', reason: 'Good take', excerpt: 'tiny synth', startMs: 5500, endMs: 6500 }
  ]
}

// The app reads a signed-in account only with a username (`Account::from_snapshot`); a fake one, never a real login.
const PROOF_ACCOUNT = { status: 'signed-in', username: 'proof', displayName: 'Proof' }
// A signed-in Premium account with cloud AI; consent and the auto switch as each state needs.
const base = ({ consent = true, auto = false } = {}) => ({
  'account.get': ok(PROOF_ACCOUNT),
  'entitlements.get': {
    patch: {
      tier: 'premium',
      capabilities: [
        { featureId: 'live-cohost', state: 'enabled' },
        { featureId: 'cloud-ai', state: 'enabled' }
      ]
    }
  },
  'ai.capabilities.get': ok({
    cleanCut: {
      supported: true,
      available: true,
      monthlySecondsLimit: 36_000,
      remainingSeconds: 30_000
    }
  }),
  'ui.settings.get': {
    patch: {
      entries: {
        'videorc.aiConsent': consent ? '1' : '0',
        'videorc.cleanCutAuto': auto ? '1' : '0'
      }
    }
  },
  'sessions.list': ok({ items: RECORDINGS }),
  'cleanCut.list': ok([JOB_DONE, JOB_CONDENSED, JOB_RUNNING, JOB_FAILED]),
  'cleanCut.get': ok({ sessionId: 'rec-1', jobs: [{ job: JOB_DONE, edl: EDL }] }),
  'cleanCut.transcript': ok(TRANSCRIPT),
  'cohost.report.get': ok(REPORT)
})
// Sidekick reads the account as it starts; the account's change has it read the open tab again. The app's account store
// (which Sidekick follows since W187) takes the account from the event itself, so the event carries the account the
// state's `account.get` answers: signed out where it answers none (a cleared proxy, the real backend's own).
const reload = (overrides) => {
  const account = overrides?.['account.get']?.payload ?? { status: 'signed-out' }
  const reason = account.status === 'signed-in' ? 'signed-in' : 'signed-out'
  return { event: 'account.changed', payload: { account, reason }, wait: 2500 }
}
// The card keeps its own choices across a reload (the open recording, the kind of cut, Show all), so each state starts
// from the newest recording, Clean and the short list.
const RESET = [
  {
    cmd: ['ui-set-value', { role: 'text-input', label: 'Search recordings', value: '' }],
    optional: true,
    wait: 400
  },
  { click: { name: 'Show fewer', role: 'button' }, opt: true, wait: 400 },
  { click: { name: 'Building a Rust CLI', role: 'button' }, opt: true, wait: 500 },
  { click: { name: 'Clean', role: 'radio-button' }, opt: true, wait: 500 }
]
const answer = (overrides) => [{ mitm: overrides, wait: 100 }, reload(overrides), ...RESET]
const CLEAR = [{ mitmClear: true, wait: 100 }, reload(null)]
const CANCEL = [
  { click: { name: 'Not now', role: 'button' }, opt: true, wait: 400 },
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]
const REVIEW = { click: { name: 'Review', role: 'button' }, wait: 2500 }
// P1247: the newest seeded take stands in for rec-1 (its id, and its file where the fakes name rec-1's), so the review's
// player opens a real recording. Every exact 'rec-1' and rec-1 path in the fake answers is swapped; nothing else is.
const swapped = (value, swaps) =>
  typeof value === 'string'
    ? (swaps.get(value) ?? value)
    : Array.isArray(value)
      ? value.map((item) => swapped(item, swaps))
      : value && typeof value === 'object'
        ? Object.fromEntries(
            Object.entries(value).map(([key, item]) => [key, swapped(item, swaps)])
          )
        : value
const REAL_TAKE = {
  run: async ({ mitm, sleep, profileDir }) => {
    const { DatabaseSync } = await import('node:sqlite')
    const db = new DatabaseSync(join(profileDir, 'videorc.sqlite3'), { readOnly: true })
    let take
    try {
      take = db
        .prepare(
          "SELECT id, mp4_path AS path FROM sessions WHERE status = 'completed' AND mp4_path <> '' ORDER BY started_at DESC LIMIT 1"
        )
        .get()
    } finally {
      db.close()
    }
    if (!take?.path || !existsSync(take.path))
      throw new Error(
        'No seeded take with a file in the proof profile: the review has nothing to play.'
      )
    const swaps = new Map([
      ['rec-1', take.id],
      ['C:/nonexistent/rec-1.mp4', take.path]
    ])
    const overrides = swapped(base(), swaps)
    const { event, payload, wait } = reload(overrides)
    await mitm.set(overrides)
    await mitm.push(event, payload)
    await sleep(wait)
  }
}
const realReview = () => [REAL_TAKE, ...RESET, REVIEW]
// The player has opened the take: its Play button takes a press.
const PLAYER_READY = { check: { enabled: ['Play'], timeoutMs: 15_000 } }
// A drag from the second "we" to "tiny" selects four words for Cut selection.
const SELECT_WORDS = { drag: { from: { name: 'we', index: 1 }, to: { name: 'tiny' } }, wait: 600 }
// Out of the review; an unsaved draft asks first and keeps editing, then the change is left unsaved in the draft.
const LEAVE_REVIEW = [
  { click: { name: 'Keep editing', role: 'button' }, opt: true, wait: 400 },
  { click: { name: 'Back to Clean cut', role: 'button' }, opt: true, wait: 800 },
  { click: { name: 'Discard changes', role: 'button' }, opt: true, wait: 800 }
]
// Consent is the app's own setting (the debug consent command); the auto switch is pressed.
const CONSENT = (consent) => ({ cmd: ['studio-ai-consent', { consent }], wait: 600 })
const AUTO_SWITCH = {
  click: { name: 'Make a clean cut of every recording', role: 'switch' },
  wait: 800
}
// The last look's close has run before `finally`: a close that toggles (the auto switch) passes `fin` without itself.
const scenario = (id, steps, close = [], fin = [...close, ...CLEAR]) => ({
  id,
  open: CLEAN_CUT,
  steps,
  close,
  finally: fin
})
const pick = (title) => ({ click: { name: title, role: 'button' }, wait: 900 })

export const SCENARIOS = [
  // P1228: signed out, Clean cut is locked.
  scenario('cc-locked', answer({ 'account.get': ok({ status: 'signed-out' }) })),
  // P1229-P1232, P1234, P1236, P1237: the newest recording's cut is ready.
  scenario('cc-ready', answer(base())),
  scenario('cc-show-all', [...answer(base()), pick('Show all (7)')]),
  // P1233: Condensed and its length.
  scenario('cc-condensed', [
    ...answer(base()),
    { click: { name: 'Condensed', role: 'radio-button' }, wait: 700 }
  ]),
  // P1234: a recording with no cut yet.
  scenario('cc-fresh', [...answer(base()), pick('Kitchen timer')]),
  // P1234: Condensed on a long recording with no condensed cut (the 42-minute one has one, so the 25-minute floor rules
  // out the others): the button names the kind.
  scenario('cc-fresh-condensed', [
    ...answer({ ...base(), 'cleanCut.list': ok([JOB_DONE, JOB_RUNNING, JOB_FAILED]) }),
    { click: { name: 'Condensed', role: 'radio-button' }, wait: 700 }
  ]),
  // P1235: a cut being made.
  scenario('cc-running', [...answer(base()), pick('Synth build')]),
  // P1239: a failed cut.
  scenario('cc-failed', [...answer(base()), pick('Pedal teardown')]),
  // P1240: Allow cloud AI… asks first (Not now); then the switch goes off again as below.
  scenario(
    'cc-consent-dialog',
    [
      CONSENT(true),
      ...answer(base()),
      AUTO_SWITCH,
      CONSENT(false),
      { click: { name: 'Allow cloud AI…', role: 'button' }, wait: 900 }
    ],
    [...CANCEL, CONSENT(true), AUTO_SWITCH, CONSENT(false)],
    CLEAR
  ),
  // P1238: the auto switch turned on with consent, then consent taken back: it asks for cloud AI. Each look turns the
  // switch off again.
  scenario(
    'cc-needs-consent',
    [CONSENT(true), ...answer(base()), AUTO_SWITCH, CONSENT(false)],
    [CONSENT(true), AUTO_SWITCH, CONSENT(false)],
    CLEAR
  ),
  // P1241-P1250, P1252, P1253: the review.
  scenario('cc-review', [...answer(base()), REVIEW], LEAVE_REVIEW),
  // P1250: the condensed review, each part with its Drop / Bring back button.
  scenario(
    'cc-review-condensed',
    [
      ...answer({
        ...base(),
        'cleanCut.get': ok({
          sessionId: 'rec-1',
          jobs: [
            { job: JOB_DONE, edl: EDL },
            { job: JOB_CONDENSED, edl: EDL_CONDENSED }
          ]
        })
      }),
      { click: { name: 'Condensed', role: 'radio-button' }, wait: 700 },
      REVIEW
    ],
    LEAVE_REVIEW
  ),
  // P1245, P1252, P1253: a change in the draft (the Ums chip): Undo and Save changes come on.
  scenario(
    'cc-review-edited',
    [...answer(base()), REVIEW, { click: { name: 'Ums', role: 'button' }, wait: 700 }],
    LEAVE_REVIEW
  ),
  // P1245: the change undone: Redo comes on.
  scenario(
    'cc-review-undone',
    [
      ...answer(base()),
      REVIEW,
      { click: { name: 'Ums', role: 'button' }, wait: 700 },
      { click: { name: 'Undo', role: 'button' }, wait: 700 }
    ],
    LEAVE_REVIEW
  ),
  // P1244: a drag over four words ("we build a tiny", 4.5–5.9 s, in no cut) selects them: Cut selection comes on.
  scenario('cc-review-selected', [...answer(base()), REVIEW, SELECT_WORDS], LEAVE_REVIEW),
  // P1244: Backspace cuts the selection into the draft: Undo comes on.
  scenario(
    'cc-review-cut-key',
    [...answer(base()), REVIEW, SELECT_WORDS, { key: 'Backspace', wait: 700 }],
    LEAVE_REVIEW
  ),
  // P1247: from the review's body, ↓ selects the first cut and Enter keeps it (the draft changes: Undo comes on).
  scenario(
    'cc-review-step-enter',
    [...answer(base()), REVIEW, { key: 'ArrowDown', wait: 500 }, { key: 'Enter', wait: 700 }],
    LEAVE_REVIEW
  ),
  // P1247: on a real take, Space plays (the player's button reads Pause) and Space again pauses (Play).
  scenario(
    'cc-review-play-key',
    [
      ...realReview(),
      PLAYER_READY,
      // Muted first, and proved muted, so Space plays nothing a person hears.
      { click: { name: 'Mute', role: 'button' }, opt: true, wait: 400 },
      { check: { has: ['Unmute'], lacks: ['Mute'], timeoutMs: 3000 } },
      // The press on Mute took the keys; a click on the first word ("So", 0:00) gives them back to the review.
      { click: { name: 'So' }, wait: 500 },
      { key: 'Space', wait: 0 },
      { check: { has: ['Pause'], timeoutMs: 5000 }, wait: 0 },
      { key: 'Space', wait: 0 },
      { check: { has: ['Play'], lacks: ['Pause'], timeoutMs: 5000 } }
    ],
    LEAVE_REVIEW
  ),
  // P1247: on a real take, → → seek 5 s each (0:10) and ← seeks back (0:05). A seek may land a frame early.
  scenario(
    'cc-review-seek-keys',
    [
      ...realReview(),
      PLAYER_READY,
      { key: 'ArrowRight', wait: 0 },
      { check: { has: [/^0:0[45]$/], timeoutMs: 5000 }, wait: 0 },
      { key: 'ArrowRight', wait: 0 },
      { check: { has: [/^0:(09|10)$/], timeoutMs: 5000 }, wait: 0 },
      { key: 'ArrowLeft', wait: 0 },
      { check: { has: [/^0:0[45]$/], lacks: [/^0:(09|10)$/], timeoutMs: 5000 } }
    ],
    LEAVE_REVIEW
  ),
  // P1252: a failed cut's review offers Retry.
  scenario(
    'cc-review-failed',
    [
      ...answer({
        ...base(),
        'cleanCut.get': ok({ sessionId: 'rec-3', jobs: [{ job: JOB_FAILED, edl: EDL }] })
      }),
      pick('Pedal teardown'),
      REVIEW
    ],
    LEAVE_REVIEW
  ),
  // P1254: a change, then Back asks first (Keep editing).
  scenario(
    'cc-review-leave',
    [
      ...answer(base()),
      REVIEW,
      { click: { name: 'Ums', role: 'button' }, opt: true, wait: 600 },
      { click: { name: 'Back to Clean cut', role: 'button' }, wait: 800 }
    ],
    LEAVE_REVIEW
  ),
  // P1251: the transcript can't be read.
  scenario(
    'cc-review-unreadable',
    [...answer({ ...base(), 'cleanCut.transcript': fail('network') }), REVIEW],
    LEAVE_REVIEW
  ),
  // P1251: nothing to lay out.
  scenario(
    'cc-review-no-speech',
    [
      ...answer({
        ...base(),
        'cleanCut.get': ok({
          sessionId: 'rec-1',
          jobs: [{ job: JOB_DONE, edl: { ...EDL, removals: [] } }]
        }),
        'cleanCut.transcript': ok({ ...TRANSCRIPT, words: [], segments: [] }),
        'cohost.report.get': fail('network')
      }),
      REVIEW
    ],
    LEAVE_REVIEW
  ),
  // P1255: the cut can't be opened.
  scenario(
    'cc-review-cant-open',
    [...answer({ ...base(), 'cleanCut.get': fail('network') }), REVIEW],
    LEAVE_REVIEW
  ),
  // P1255: the cut list isn't ready yet.
  scenario(
    'cc-review-waiting',
    [
      ...answer({
        ...base(),
        'cleanCut.get': ok({ sessionId: 'rec-1', jobs: [{ job: JOB_DONE }] })
      }),
      REVIEW
    ],
    LEAVE_REVIEW
  ),
  scenario('cc-no-match', [
    ...answer(base()),
    { type: { selector: { name: 'Search recordings' }, text: 'zzzz-no-match' }, wait: 600 }
  ])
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
const READY = ['cc-ready']
const R = ['cc-review']

export const ROWS = [
  text('P1228', 'Lock alert', ['cc-locked'], '^Sign in to use Clean cut', 'status'),
  control(
    'P1229',
    '"Make a clean cut of every recording"',
    READY,
    '^Make a clean cut of every recording$',
    'switch'
  ),
  control('P1230', '"Search recordings…"', READY, '^Search recordings$', 'text-input'),
  control('P1231', 'Recording row', READY, '^Synth build', 'button'),
  control('P1231', '"Show all (7)"', READY, '^Show all \\(7\\)$', 'button'),
  control('P1231', '"Show fewer"', ['cc-show-all'], '^Show fewer$', 'button'),
  text('P1231', '"No recordings match"', ['cc-no-match'], '^No recordings match'),
  text('P1232', '"Kind of cut"', READY, '^Kind of cut$', 'radio-group'),
  control('P1232', '"Clean"', READY, '^Clean$', 'radio-button'),
  text('P1233', '"Condensed length"', ['cc-condensed'], '^Condensed length$', 'radio-group'),
  control('P1233', '"10 min"', ['cc-condensed'], '^10 min$', 'radio-button'),
  control('P1233', '"Make again"', ['cc-condensed'], '^Make again$', 'button'),
  control('P1234', '"Make a clean cut"', ['cc-fresh'], '^Make a clean cut$', 'button'),
  control(
    'P1234',
    '"Make a condensed cut"',
    ['cc-fresh-condensed'],
    '^Make a condensed cut$',
    'button'
  ),
  control('P1235', '"Review"', READY, '^Review$', 'button'),
  control('P1235', '"Cancel" (while busy)', ['cc-running'], '^Cancel$', 'button'),
  control('P1236', '"Show in Explorer"', READY, '^Show in Explorer$', 'button'),
  control('P1237', '"Open in Library"', READY, '^Open in Library$', 'button'),
  control('P1238', '"Allow cloud AI…"', ['cc-needs-consent'], '^Allow cloud AI…$', 'button'),
  text('P1239', 'Failed alert', ['cc-failed'], '^The clean cut failed', 'alert'),
  control('P1239', '"Retry"', ['cc-failed'], '^Retry$', 'button'),
  text(
    'P1240',
    'Consent dialog',
    ['cc-consent-dialog'],
    '^(Turn on Clean cut|Make a clean cut)\\?$'
  ),
  control(
    'P1240',
    '"Allow and …"',
    ['cc-consent-dialog'],
    '^Allow and (turn on|make it)$',
    'button'
  ),
  control('P1241', 'Back button', R, '^Back to Clean cut$', 'button'),
  text('P1242', 'Review "Kind of cut"', R, '^Kind of cut$', 'radio-group'),
  text('P1243', '"What plays"', R, '^What plays$', 'radio-group'),
  control('P1243', '"Preview the cut"', R, '^Preview the cut$', 'radio-button'),
  control(
    'P1244',
    '"Cut selection" (words selected)',
    ['cc-review-selected'],
    '^Cut selection$',
    'button'
  ),
  control(
    'P1244',
    'Backspace cuts the selection (Undo comes on)',
    ['cc-review-cut-key'],
    '^Undo$',
    'button'
  ),
  control(
    'P1247',
    '↓ then Enter keeps the first cut (Undo comes on)',
    ['cc-review-step-enter'],
    '^Undo$',
    'button'
  ),
  control(
    'P1247',
    'Space plays (Pause showed), Space again pauses',
    ['cc-review-play-key'],
    '^Play$',
    'button'
  ),
  text(
    'P1247',
    '→ → then ← seek ±5 s (the playhead reads 0:05)',
    ['cc-review-seek-keys'],
    '^0:0[45]$'
  ),
  control('P1245', '"Undo"', ['cc-review-edited'], '^Undo$', 'button'),
  control('P1245', '"Redo"', ['cc-review-undone'], '^Redo$', 'button'),
  control('P1246', '"Follow playback"', R, '^Follow playback$', 'switch'),
  control('P1248', 'Chip "Ums"', R, '^Ums', 'button'),
  control('P1248', 'Chip "Retakes"', R, '^Retakes', 'button'),
  control('P1249', 'Timeline pin', R, 'Good take', 'button'),
  text('P1250', 'Transcript words', R, 'tiny'),
  // The keep/cut button is each condensed part's (Electron's `BlockRow`).
  control(
    'P1250',
    'Part keep/cut button',
    ['cc-review-condensed'],
    '^(Drop|Keep|Leave out|Bring back)$',
    'button'
  ),
  text(
    'P1251',
    'Transcript-unreadable alert',
    ['cc-review-unreadable'],
    "^The transcript couldn't be read",
    'status'
  ),
  control('P1251', '"Try again"', ['cc-review-unreadable'], '^Try again$', 'button'),
  text('P1251', '"No speech found"', ['cc-review-no-speech'], '^No speech found$'),
  control('P1252', 'Footer "Open in Library"', R, '^Open in Library$', 'button'),
  control('P1252', 'Footer "Retry"', ['cc-review-failed'], '^Retry$', 'button'),
  control('P1252', 'Footer "Discard"', ['cc-review-edited'], '^Discard', 'button'),
  control('P1253', '"Save changes"', ['cc-review-edited'], '^Save changes$', 'button'),
  text(
    'P1254',
    'Confirm "Leave without saving?"',
    ['cc-review-leave'],
    '^Leave without saving\\?$'
  ),
  control('P1254', '"Keep editing"', ['cc-review-leave'], '^Keep editing$', 'button'),
  control('P1254', '"Discard changes"', ['cc-review-leave'], '^Discard changes$', 'button'),
  text('P1255', '"Couldn\'t open the cut"', ['cc-review-cant-open'], "^Couldn't open the cut$"),
  control('P1255', '"Try again"', ['cc-review-cant-open'], '^Try again$', 'button'),
  text(
    'P1255',
    'Waiting state',
    ['cc-review-waiting'],
    '^The review opens when the cut list is ready\\.$'
  )
]
