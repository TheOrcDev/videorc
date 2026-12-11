// Windows parity proof for Sidekick → Chat (docs/gpui/parity.md P1174-P1183): the lock above both columns, Replies
// (Answers and Banter with their cooldowns, Write greetings with AI, Reply tone), Moderation (the chat rules, Add a
// rule, Flag sensitivity, Put comments on stream automatically) and a failed save.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sidekick-chat \
//     --scenarios scripts/lib/parity-proof-sidekick-chat.mjs \
//     --rows scripts/lib/parity-proof-sidekick-chat.mjs
//
// Fake data only, from the backend proxy (`--mitm`): a signed-in Premium account with Sidekick Live, and Sidekick's
// settings (two chat rules). The lock is a pushed `account.changed` that signs the account out; the failed save is a
// refused `cohost.settings.set` while the Banter switch is pressed once (the refusal leaves the setting as it was). No
// other control is changed and no cloud AI is asked.

const ok = (payload) => ({ ok: true, payload })
const fail = (code) => ({ ok: false, error: { code, message: 'Proof: the save was refused.' } })

const SETTINGS = {
  enabled: true,
  sensitivity: 'balanced',
  listen: false,
  tone: 'friendly',
  rules: ['No spoilers', 'English only'],
  autoHighlight: false,
  voiceHighlight: true,
  autoChat: {
    talk: 'bubble',
    answers: { enabled: true, cooldownSeconds: 60 },
    banter: { enabled: false, cooldownSeconds: 300 },
    greetings: { enabled: true, ai: true }
  }
}

export const LAUNCH = {
  initOverrides: {
    'account.get': ok({ status: 'signed-in', username: 'proof', displayName: 'Proof Person' }),
    'entitlements.get': {
      patch: {
        tier: 'premium',
        capabilities: [
          { featureId: 'live-cohost', state: 'enabled' },
          { featureId: 'cloud-ai', state: 'enabled' }
        ]
      }
    },
    'ui.settings.get': { patch: { entries: { 'videorc.aiConsent': '1' } } },
    'cohost.settings.get': ok(SETTINGS)
  }
}

const CHAT = { tab: 'ai', subTab: 'chat' }
const ACCOUNT = { status: 'signed-in', username: 'proof', displayName: 'Proof Person' }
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
const state = (id, steps, close = [], fin = []) => ({ id, open: CHAT, steps, close, finally: fin })
// Moderation sits beside Replies in a wide window and under it in a narrow one: wheel down to it.
const TO_MODERATION = { scroll: { label: 'Flag sensitivity', dy: 800 }, opt: true, wait: 500 }

export const SCENARIOS = [
  // P1175-P1182: the tab, unlocked.
  state('skc-open', []),
  state('skc-moderation', [TO_MODERATION]),
  // P1174: signed out, so both columns are locked under one alert.
  state('skc-locked', [SIGNED_OUT], [SIGNED_IN], [SIGNED_IN]),
  // P1183: the save is refused.
  state(
    'skc-save-error',
    [
      { mitm: { 'cohost.settings.set': fail('cohost-settings-unavailable') }, wait: 100 },
      { click: { name: 'Banter', role: 'switch' }, wait: 1500 }
    ],
    [{ mitmClear: true, wait: 100 }],
    [{ mitmClear: true, wait: 100 }]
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
const OPEN = ['skc-open']
const MOD = ['skc-moderation']

export const ROWS = [
  text(
    'P1174',
    'One lock alert says why',
    ['skc-locked'],
    '^Sign in to use Sidekick Live, part of Videorc Premium\\.'
  ),
  text('P1174', 'Answers locked under it', ['skc-locked'], '^Answers$', 'switch', {
    disabled: true
  }),
  text('P1175', 'Section "Replies"', OPEN, '^Replies$', 'heading'),
  control('P1175', '"Answers"', OPEN, '^Answers$', 'switch'),
  control('P1175', '"Answers cooldown"', OPEN, '^Answers cooldown$', 'slider'),
  control('P1176', '"Banter"', OPEN, '^Banter$', 'switch'),
  control('P1176', '"Banter cooldown"', OPEN, '^Banter cooldown$', 'slider'),
  control('P1177', '"Write greetings with AI"', OPEN, '^Write greetings with AI$', 'switch'),
  text('P1178', '"Reply tone"', OPEN, '^Reply tone$'),
  control('P1178', '"Friendly"', OPEN, '^Friendly$', 'radio-button'),
  control('P1178', '"Short"', OPEN, '^Short$', 'radio-button'),
  control('P1178', '"Professional"', OPEN, '^Professional$', 'radio-button'),
  text('P1179', 'Section "Moderation"', MOD, '^Moderation$', 'heading'),
  text('P1179', '"Chat rules"', MOD, '^Chat rules$'),
  control('P1179', 'Rule 1', MOD, '^Chat rule 1$', 'text-input'),
  control('P1179', 'Remove rule 1', MOD, '^Remove chat rule 1$', 'button'),
  control('P1180', '"Add a rule…"', MOD, '^Add a rule…$', 'text-input'),
  text('P1181', '"Flag sensitivity"', MOD, '^Flag sensitivity$'),
  control('P1181', '"Relaxed"', MOD, '^Relaxed$', 'radio-button'),
  control('P1181', '"Strict"', MOD, '^Strict$', 'radio-button'),
  text(
    'P1182',
    '"Put comments on stream automatically"',
    MOD,
    '^Put comments on stream automatically$'
  ),
  control('P1182', '"What I talk about"', MOD, '^What I talk about$', 'radio-button'),
  control('P1182', '"Off"', MOD, '^Off$', 'radio-button'),
  text('P1183', 'The failed save', ['skc-save-error'], "^Couldn't save")
]
