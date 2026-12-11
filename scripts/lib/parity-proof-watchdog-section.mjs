// Windows parity proof for Destinations → Watchdog settings (docs/gpui/parity.md P783-P790): the check switches,
// "Alert me after", "System notifications", the phone's Premium lock, the "Phone" switch, "Show QR code" / "Hide code",
// "Copy link" and "AI reads chat for problems". (`parity-proof-watchdog.mjs` covers the Studio's alert cards.)
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area watchdog-section \
//     --scenarios scripts/lib/parity-proof-watchdog-section.mjs \
//     --rows scripts/lib/parity-proof-watchdog-section.mjs
//
// Fake data only. The settings are the backend's own (every check on). Premium is a pushed `cloud.state` that reads
// entitled (`--mitm`; pushed twice, as the backend's own may land after it), put back to not entitled after each state.
// Show QR code is pressed (it only draws the code) and pressed again to hide it. No switch is flipped, Copy link and
// View Premium are never pressed, and nothing reaches a phone.

const DESTINATIONS = { tab: 'streaming' }
const cloud = (entitled) => ({
  phase: 'idle',
  entitled,
  plan: entitled ? 'premium' : null,
  connected: false
})
const push = (entitled) => [
  { event: 'cloud.state', payload: cloud(entitled), wait: 900 },
  { event: 'cloud.state', payload: cloud(entitled), wait: 900 }
]
const PREMIUM = push(true)
const BASIC = push(false)
const SHOW_CODE = { click: { name: 'Show QR code', role: 'button' }, wait: 900 }
const HIDE_CODE = { click: { name: 'Hide code', role: 'button' }, opt: true, wait: 700 }

const state = (id, steps, close = [], fin = []) => ({
  id,
  open: DESTINATIONS,
  steps,
  close,
  finally: fin
})

export const SCENARIOS = [
  // P783-P786, P790: Basic, so the phone's and AI's switches are locked.
  state('wd-basic', BASIC),
  // P787-P790: Premium: the Phone and AI switches, Show QR code and Copy link.
  state('wd-premium', PREMIUM, BASIC, BASIC),
  // P788: the code shown.
  state('wd-code', [...PREMIUM, SHOW_CODE], [HIDE_CODE, ...BASIC], [HIDE_CODE, ...BASIC])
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
const BASICS = ['wd-basic']
const PREMIUMS = ['wd-premium']
const check = (name) => control('P783', `"${name}" switch`, BASICS, `^${name}$`, 'switch')

export const ROWS = [
  text('P783', 'Section "Watchdog"', BASICS, '^Watchdog$', 'heading'),
  check('Microphone muted'),
  check('Microphone silent'),
  check('No voice'),
  check('Viewers hear nothing'),
  check('Black picture'),
  check('Picture stopped'),
  check('Destination down'),
  text('P784', '"Alert me after"', BASICS, '^Alert me after$', 'radio-group'),
  control('P784', '"15 s"', BASICS, '^15 s$', 'radio-button'),
  control('P784', '"2 min"', BASICS, '^2 min$', 'radio-button'),
  control('P785', '"System notifications"', BASICS, '^System notifications$', 'switch'),
  text('P786', 'Phone lock says why', BASICS, '^Alerts on your phone come with Premium\\.$'),
  control('P786', '"View Premium"', BASICS, '^View Premium$', 'button'),
  text('P787', '"Phone" off without Premium', BASICS, '^Phone$', 'switch', { disabled: true }),
  control('P787', '"Phone" with Premium', PREMIUMS, '^Phone$', 'switch'),
  control('P788', '"Show QR code"', PREMIUMS, '^Show QR code$', 'button'),
  control('P788', '"Hide code"', ['wd-code'], '^Hide code$', 'button'),
  text('P788', 'The code', ['wd-code'], '^Phone alerts QR code$'),
  control('P789', '"Copy link"', PREMIUMS, '^Copy link$', 'button'),
  text(
    'P790',
    '"AI reads chat for problems" off without Premium',
    BASICS,
    '^AI reads chat for problems$',
    'switch',
    {
      disabled: true
    }
  ),
  control(
    'P790',
    '"AI reads chat for problems" with Premium',
    PREMIUMS,
    '^AI reads chat for problems$',
    'switch'
  )
]
