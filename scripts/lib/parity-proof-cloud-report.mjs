// Windows parity proof for two Destinations sections (docs/gpui/parity.md P777-P781, P791-P796): Videorc Cloud (its
// Premium and not-on locks, "Stream through Videorc Cloud" with the hours, "Test Videorc Cloud" with Testing… and a
// result, "If this computer drops, show" and "End the stream after") and "After the stream" (the signed-out lock, the
// email switch, Try again, the history switch, "Your streams" with Open, and "Send the last one" with Sending… and the
// line it leaves).
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area cloud-report \
//     --scenarios scripts/lib/parity-proof-cloud-report.mjs \
//     --rows scripts/lib/parity-proof-cloud-report.mjs
//
// Fake data only. Videorc Cloud is a pushed `cloud.state` (pushed twice, as the backend's own may land after it). The
// report's settings are the backend proxy's answers to `streamReport.email.get`, read again on a pushed
// `account.changed`; the launch's read is refused, so the section opens on Try again. Send is pressed only while the
// proxy answers `streamReport.email.sendLast` itself, so nothing is emailed. Test, Open, Sign in and View Premium are
// never pressed, and no switch or choice is changed.

export const LAUNCH = {
  initOverrides: {
    'streamReport.email.get': {
      ok: false,
      error: { code: 'proof', message: 'Proof: the read was refused.' }
    }
  }
}

const DESTINATIONS = { tab: 'streaming' }
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
const NOW = '2026-12-11T09:00:00.000Z'

const SETTINGS = {
  enabled: true,
  holdMaxSeconds: 300,
  holdMaxChoices: [60, 300, 900],
  holdImageScreenId: null
}
const ALLOWANCE = {
  enabled: true,
  secondsPerMonth: 36000,
  secondsUsed: 7200,
  overageSeconds: 0,
  resetAt: '2027-01-01T00:00:00.000Z'
}
const cloud = (extra) => ({
  phase: 'off',
  entitled: true,
  plan: 'premium',
  connected: false,
  settings: SETTINGS,
  allowance: ALLOWANCE,
  ...extra
})
const push = (payload) => [
  { event: 'cloud.state', payload, wait: 900 },
  { event: 'cloud.state', payload, wait: 900 }
]
const BASIC = cloud({ entitled: false, plan: null, settings: { ...SETTINGS, enabled: false } })
const NOT_ON = cloud({
  entitled: false,
  plan: 'premium',
  settings: { ...SETTINGS, enabled: false }
})
const ON = cloud({})
const TESTING = cloud({ test: { phase: 'running', startedAt: NOW, result: null } })
const TESTED = cloud({
  test: {
    phase: 'done',
    startedAt: NOW,
    result: { ok: true, timeToLiveMs: 4200, uploads: [] }
  }
})
const OFF_AGAIN = push(BASIC)

const report = (payload) => ({
  mitm: { 'streamReport.email.get': { ok: true, payload } },
  wait: 200
})
const REREAD = { event: 'account.changed', payload: {}, wait: 2000 }
const SIGNED_IN = {
  signedIn: true,
  email: 'proof@example.com',
  enabled: true,
  history: true,
  envDisabled: false
}
const SIGNED_OUT = {
  signedIn: false,
  email: null,
  enabled: null,
  history: null,
  envDisabled: false
}
const REFUSED = { mitmClear: true, wait: 200 }

const state = (id, steps, fin = []) => ({
  id,
  open: DESTINATIONS,
  steps: [SCROLL_TOP, ...steps],
  close: [],
  finally: [...fin, SCROLL_TOP]
})

export const SCENARIOS = [
  // P777: no plan.
  state('cl-basic', [...push(BASIC)]),
  // P777: a plan whose cloud isn't on yet.
  state('cl-not-on', [...push(NOT_ON)], OFF_AGAIN),
  // P778, P780, P781: on, with the hours.
  state('cl-on', [...push(ON)], OFF_AGAIN),
  // P779: a test running.
  state('cl-testing', [...push(TESTING)], OFF_AGAIN),
  // P779: its result.
  state('cl-tested', [...push(TESTED)], OFF_AGAIN),
  // P793: the launch's read was refused (and its retries).
  state('sr-try-again', []),
  // P791: signed out.
  state('sr-signed-out', [report(SIGNED_OUT), REREAD], [REFUSED]),
  // P792, P794-P796: signed in, both choices on.
  state('sr-signed-in', [report(SIGNED_IN), REREAD], [REFUSED]),
  // P796: Send while the proxy holds the send.
  state(
    'sr-sending',
    [
      report(SIGNED_IN),
      REREAD,
      {
        mitm: {
          'streamReport.email.sendLast': {
            ok: false,
            error: { code: 'proof', message: 'Proof: the send was held.' },
            delayMs: 8000
          }
        },
        wait: 200
      },
      // A later look can still find the send held (Sending…): pressed only when it is there.
      { click: { name: 'Send', role: 'button' }, opt: true, wait: 800 }
    ],
    [{ mitmClear: true, wait: 8500 }]
  ),
  // P796: the line a send leaves.
  state(
    'sr-sent',
    [
      report(SIGNED_IN),
      REREAD,
      {
        mitm: {
          'streamReport.email.sendLast': {
            ok: true,
            payload: { status: 'sent', email: 'proof@example.com' }
          }
        },
        wait: 200
      },
      { click: { name: 'Send', role: 'button' }, wait: 1200 }
    ],
    [REFUSED]
  )
]

const control = (row, title, states, label, role) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})
const ON_STATES = ['cl-on']
const IN = ['sr-signed-in']

export const ROWS = [
  text('P777', 'Premium lock', ['cl-basic'], '^Videorc Cloud is part of Videorc Premium\\.$'),
  control('P777', 'Its "View Premium"', ['cl-basic'], '^View Premium$', 'button'),
  text('P777', 'Not on yet', ['cl-not-on'], "^Videorc Cloud isn't"),
  control(
    'P778',
    '"Stream through Videorc Cloud"',
    ON_STATES,
    '^Stream through Videorc Cloud$',
    'switch'
  ),
  text('P778', 'The hours', ON_STATES, '^\\d+ of \\d+ cloud hours left · resets '),
  control('P779', '"Test"', ON_STATES, '^Test$', 'button'),
  { ...control('P779', '"Testing…"', ['cl-testing'], '^Testing…$', 'button'), disabled: true },
  text('P779', 'The result', ['cl-tested'], '^Videorc Cloud works from here\\. Live in '),
  control(
    'P780',
    '"If this computer drops, show"',
    ON_STATES,
    '^If this computer drops, show$',
    'combo-box'
  ),
  control('P781', '"End the stream after"', ON_STATES, '^End the stream after$', 'combo-box'),
  text(
    'P791',
    'Signed-out lock',
    ['sr-signed-out'],
    "^Stream reports go to your Videorc account's email\\.$"
  ),
  control('P791', 'Its "Sign in"', ['sr-signed-out'], '^Sign in$', 'button'),
  control(
    'P792',
    '"Email me a report after each stream"',
    IN,
    '^Email me a report after each stream$',
    'switch'
  ),
  control('P793', '"Try again"', ['sr-try-again'], '^Try again$', 'button'),
  control(
    'P794',
    '"Save my streams on videorc.com"',
    IN,
    '^Save my streams on videorc\\.com$',
    'switch'
  ),
  text('P795', '"Your streams"', IN, '^Your streams$'),
  control('P795', 'Its "Open"', IN, '^Open$', 'button'),
  control('P796', '"Send"', IN, '^Send$', 'button'),
  { ...control('P796', '"Sending…"', ['sr-sending'], '^Sending…$', 'button'), disabled: true },
  text('P796', 'The line a send leaves', ['sr-sent'], '^Sent to proof@example\\.com\\.$')
]
