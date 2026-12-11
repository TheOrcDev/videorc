// Windows parity proof for the Sidekick page's shell and Overview (docs/gpui/parity.md P1162-P1173): the page key, the
// tab strip, the status row, the Sidekick Live switch and its reason, Open Stream Manager, the lock alert, the Sidekick
// Live section and its listening switch, What Sidekick does, Cloud AI, the consent dialog, and the toast with Retry
// when turning on fails.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sidekick-overview \
//     --scenarios scripts/lib/parity-proof-sidekick-overview.mjs \
//     --rows scripts/lib/parity-proof-sidekick-overview.mjs
//
// Fake data only. The locked page is the proof profile as it starts (signed out, Basic). Every other state is the
// debug `studio-cohost-parity-seed`, which answers Premium and the Sidekick settings and state inside the app (no cloud
// AI is asked). The consent dialog is answered Not now; the failed turn-on is a refused `ui.settings.set` from the
// backend proxy (`--mitm`), and its toast is dismissed, never retried. Open Stream Manager, Sign in and View Premium
// are never pressed. No microphone is opened and nothing goes live.

const ACCOUNT = { status: 'signed-in', username: 'proof', displayName: 'Proof Person' }
// Signed in for the whole run (Sidekick reads the account as it starts); the seed adds Premium.
export const LAUNCH = {
  initOverrides: {
    'account.get': { ok: true, payload: ACCOUNT }
  }
}

const SIDEKICK = { tab: 'ai' }
const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 400 }
const SIGNED_OUT = {
  event: 'account.changed',
  payload: { account: { status: 'signed-out' }, reason: 'signed-out' },
  wait: 1500
}
const SIGNED_IN = {
  event: 'account.changed',
  payload: { account: ACCOUNT, reason: 'signed-in' },
  wait: 1500
}
const fail = (code) => ({
  ok: false,
  error: { code, message: 'Proof: the settings store refused.' }
})
const SEED = (params) => ({ cmd: ['studio-cohost-parity-seed', params], wait: 1500 })
const UNSEED = { cmd: ['studio-cohost-parity-seed', { clear: true }], optional: true, wait: 800 }
const ON = SEED({ premium: true, aiConsent: true })
// Premium, but Sidekick Live off and cloud AI not allowed yet: the switch asks first.
const OFF_NO_CONSENT = SEED({
  premium: true,
  aiConsent: false,
  settings: { enabled: false },
  state: { enabled: false, status: 'off' }
})
const SWITCH = { click: { name: 'Sidekick Live', role: 'switch' }, wait: 1200 }
const NOT_NOW = { click: { name: 'Not now', role: 'button' }, opt: true, wait: 800 }
// With nothing focused the shell's keys don't arrive: Tab first (see the Preview stage section in parity.md).
const KEY = (key, mods = ['cmd']) => [
  { key: 'Tab', wait: 300 },
  { key, mods, wait: 1500 }
]
const state = (id, steps, close = [], fin = [UNSEED], open = SIDEKICK) => ({
  id,
  open,
  steps,
  close,
  finally: fin
})

export const SCENARIOS = [
  // P1162: the page key from the Studio.
  state('sk-key', KEY('8'), [], [], STUDIO),
  // P1165, P1167: signed in on Basic, so the page is locked and offers View Premium.
  state('sk-locked', []),
  // P1167: signed out, so it offers Sign in.
  state('sk-locked-out', [SIGNED_OUT], [SIGNED_IN], [SIGNED_IN, UNSEED]),
  // P1163, P1164, P1165, P1166, P1168-P1171: Premium, consented, Sidekick Live on.
  state('sk-on', [ON], [], [UNSEED]),
  // P1172: the switch asks for cloud AI first.
  state('sk-consent', [OFF_NO_CONSENT, SWITCH], [NOT_NOW], [NOT_NOW, UNSEED]),
  // P1173: the consent's write is refused, so the toast offers Retry. Last: the refused write stays queued.
  state(
    'sk-retry',
    [
      OFF_NO_CONSENT,
      { mitm: { 'ui.settings.set': fail('settings-unavailable') }, wait: 100 },
      SWITCH,
      { click: { name: 'Allow and turn on', role: 'button' }, wait: 1800 }
    ],
    [{ mitmClear: true, wait: 100 }, ESC],
    [{ mitmClear: true, wait: 100 }, ESC, UNSEED]
  )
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
const ONS = ['sk-on']
const tab = (name) => control('P1163', `Tab "${name}"`, ONS, `^${name}$`, 'tab')
const power = (title, tabLabel) =>
  control(
    'P1170',
    `"${title}" → ${tabLabel}`,
    ONS,
    `^Open ${tabLabel} settings for ${title}$`,
    'button'
  )

export const ROWS = [
  text('P1162', 'Ctrl+8 opens "Sidekick"', ['sk-key'], '^Sidekick$', 'heading'),
  tab('Overview'),
  tab('Chat'),
  tab('Community'),
  tab('Voice'),
  tab('Reports'),
  tab('Clean cut'),
  text('P1164', 'Status "On"', ONS, '^On$'),
  text('P1164', 'Its reason', ONS, '^Joins your next stream$'),
  control('P1165', '"Sidekick Live" switch', ONS, '^Sidekick Live$', 'switch'),
  text('P1165', 'Locked, with its reason', ['sk-locked'], '^Sidekick Live$', 'switch', {
    disabled: true
  }),
  control('P1166', '"Open Stream Manager"', ONS, '^Open Stream Manager$', 'button'),
  text(
    'P1167',
    'Lock alert says why (Basic)',
    ['sk-locked'],
    '^Sidekick Live is part of Videorc Premium\\.$'
  ),
  text(
    'P1167',
    'Lock alert says why (signed out)',
    ['sk-locked-out'],
    '^Sign in to use Sidekick Live, part of Videorc Premium\\.$'
  ),
  control('P1167', '"Sign in"', ['sk-locked-out'], '^Sign in$', 'button'),
  control('P1167', '"View Premium"', ['sk-locked'], '^View Premium$', 'button'),
  text('P1168', 'Section "Sidekick Live"', ONS, '^Sidekick Live$', 'heading'),
  text('P1168', 'Badge "Alpha"', ONS, '^Alpha$'),
  control('P1169', 'Listening switch', ONS, "^Sidekick hears you while you're live$", 'switch'),
  text('P1170', '"What Sidekick does"', ONS, '^What Sidekick does$'),
  text('P1170', 'A power', ONS, '^Never miss a question$'),
  power('Never miss a question', 'Chat'),
  power('Talk to Sidekick', 'Voice'),
  text('P1171', 'Section "Cloud AI"', ONS, '^Cloud AI$', 'heading'),
  control('P1171', '"Allow cloud AI"', ONS, '^Allow cloud AI$', 'switch'),
  text('P1172', 'Dialog "Turn on Sidekick Live?"', ['sk-consent'], '^Turn on Sidekick Live\\?$'),
  control('P1172', '"Not now"', ['sk-consent'], '^Not now$', 'button'),
  control('P1172', '"Allow and turn on"', ['sk-consent'], '^Allow and turn on$', 'button'),
  text(
    'P1173',
    'Toast "Couldn\'t turn on Sidekick Live"',
    ['sk-retry'],
    "^Couldn't turn on Sidekick Live"
  ),
  control('P1173', '"Retry"', ['sk-retry'], '^Retry$', 'button')
]
