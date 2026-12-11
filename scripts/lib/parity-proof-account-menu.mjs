// Windows parity proof for the sidebar's account row and its menu (docs/gpui/parity.md P024-P034): the trigger (its
// name, or "Sign in"), the warning dot while chat waits on the Videorc sign-in, the menu's header and plan badge, its
// rows signed out and signed in, and Sign out locked while recording, with its reason.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area account-menu \
//     --scenarios scripts/lib/parity-proof-account-menu.mjs --rows scripts/lib/parity-proof-account-menu.mjs
//
// Fake data only. The profile starts signed out; "signed in" is a pushed `account.changed` (no sign-in, no web
// request), and the plan is a launch override of `entitlements.get` (Premium). Chat waiting on the sign-in is a pushed
// `liveChat.snapshot` with one provider that reads `needs-videorc-sign-in`; the recording is a pushed
// `recording.status` (nothing records). No row is pressed: Sign in, Account, View Premium and Sign out would leave the
// app or change the account, and the menu closes with Escape.

export const LAUNCH = {
  initOverrides: {
    'entitlements.get': { patch: { tier: 'premium' } }
  }
}

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 500 }
const ACCOUNT = {
  status: 'signed-in',
  username: 'proof',
  displayName: 'Proof Person',
  email: null,
  avatarUrl: null
}
const SIGNED_IN = {
  event: 'account.changed',
  payload: { account: ACCOUNT, reason: 'signed-in' },
  wait: 900
}
const SIGNED_OUT = {
  event: 'account.changed',
  payload: { account: { status: 'signed-out' }, reason: 'signed-out' },
  wait: 900
}
const CHAT_WAITS = {
  event: 'liveChat.snapshot',
  payload: {
    sessionId: 'account-proof-1',
    providers: [
      {
        id: 'x:main',
        platform: 'x',
        targetId: 'x-1',
        state: 'waiting',
        read: 'needs-videorc-sign-in',
        write: 'read-only',
        message: 'Sign in to Videorc to read X chat.'
      }
    ],
    messages: [],
    updatedAt: '2026-12-11T10:00:00Z'
  },
  wait: 900
}
const CHAT_CLEARED = { event: 'liveChat.cleared', payload: {}, wait: 600 }
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-account',
    startedAt: '2026-12-11T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const open = (name) => ({ click: { name, role: 'button' }, wait: 1000 })
// P024: ↓ on the focused trigger opens the menu as a click does.
const openByKey = (name) => [
  { cmd: ['ui-focus', { label: name, role: 'button' }], wait: 300 },
  { key: 'ArrowDown', wait: 1000 }
]
const state = (id, steps, close = [ESC], fin = [ESC], extra = {}) => ({
  id,
  open: STUDIO,
  steps,
  close,
  finally: fin,
  ...extra
})
// An open menu is walked with arrows (the WAI-ARIA menu pattern), not Tab.
const MENU = { menuWalk: 8 }

export const SCENARIOS = [
  // P024: the signed-out trigger.
  state('acct-trigger-out', [], [], []),
  // P026, P027, P029-P032: the signed-out menu.
  state('acct-menu-out', [open('Sign in')], [ESC], [ESC], MENU),
  // P024: ↓ opens it too.
  state('acct-menu-key', openByKey('Sign in'), [ESC], [ESC], MENU),
  // P025: chat waits on the Videorc sign-in; the dot shows and the trigger keeps its name.
  state('acct-dot', [CHAT_WAITS], [CHAT_CLEARED], [CHAT_CLEARED]),
  // P024, P026-P028, P030-P033: signed in.
  state(
    'acct-menu-in',
    [SIGNED_IN, open('Proof Person')],
    [ESC, SIGNED_OUT],
    [ESC, SIGNED_OUT],
    MENU
  ),
  // P033, P034: signed in while recording: Sign out is locked, with its reason.
  state(
    'acct-menu-recording',
    [SIGNED_IN, RECORDING, open('Proof Person')],
    [ESC, IDLE, SIGNED_OUT],
    [ESC, IDLE, SIGNED_OUT],
    MENU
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
const OUT = ['acct-menu-out']
const IN = ['acct-menu-in']

export const ROWS = [
  control('P024', 'Trigger "Sign in" (signed out)', ['acct-trigger-out'], '^Sign in$', 'button'),
  control('P024', 'Trigger names the account (signed in)', IN, '^Proof Person$', 'button'),
  text('P024', '↓ opens the menu', ['acct-menu-key'], '^Not signed in$'),
  control('P025', 'The trigger keeps its name beside the dot', ['acct-dot'], '^Sign in$', 'button'),
  text('P026', 'Header "Not signed in"', OUT, '^Not signed in$'),
  text('P026', 'Header names the account', IN, '^Proof Person$'),
  text('P027', 'Plan badge "Premium" (signed out)', OUT, '^Premium$'),
  text('P027', 'Plan badge "Premium" (signed in)', IN, '^Premium$'),
  control('P028', '"Account"', IN, '^Account$', 'menu-item'),
  control('P029', '"Sign in"', OUT, '^Sign in$', 'menu-item'),
  control('P030', '"View Premium" (signed out)', OUT, '^View Premium$', 'menu-item'),
  control('P030', '"View Premium" (signed in)', IN, '^View Premium$', 'menu-item'),
  control('P031', '"Health"', OUT, '^Health$', 'menu-item'),
  text('P031', "Health's status word", OUT, '^Ready$'),
  control('P032', '"Settings"', OUT, '^Settings$', 'menu-item'),
  control('P033', '"Sign out"', IN, '^Sign out$', 'menu-item'),
  text(
    'P033',
    '"Sign out" locked while recording',
    ['acct-menu-recording'],
    '^Sign out$',
    'menu-item',
    {
      disabled: true
    }
  ),
  text(
    'P034',
    'The reason under it',
    ['acct-menu-recording'],
    "^Sign out is locked while you're recording or live\\.$"
  )
]
