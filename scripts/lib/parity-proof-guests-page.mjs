// Windows parity proof for the Guests page (docs/gpui/parity.md P896-P901, P905-P916, P918-P931, P939):
// the Room section (its row, counts, Open and Close the room with its question, what the room sends, the room's
// message, the locks), the Invite link (field, Copy, New link with its question, the door switch, the consent line, the
// limits) and Who's here (full, empty, the groups, a join request, each person's connection, badges, mic and screen
// toggles and ⋯ menu with Rename, Remove and Ban).
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area guests-page \
//     --scenarios scripts/lib/parity-proof-guests-page.mjs \
//     --rows scripts/lib/parity-proof-guests-page.mjs
//
// Fake data only: the debug `gallery-seed-show-stage` opens a synthetic room (no LiveKit, no network), and states it
// doesn't have (a join request, the room's message, a full room, nobody in it, an account with no plan) are
// `cloud.state` events the backend proxy pushes (`--mitm`), each the gallery's room with one thing changed. A running
// session is a pushed `recording.status`. Every question and menu is opened and cancelled: nobody is let in, declined,
// muted, renamed, removed or banned, no link is made or copied, the door is not touched and View Premium is never
// pressed. Ban Ada and Let Grace unmute are pressed once each for their toasts, against a proxy answer to
// `cloud.guest.act` (the synthetic room again), so the backend never acts. Nothing plays.

import { push, room } from './parity-proof-show-stage.mjs'

const GUESTS = { tab: 'guests' }
const seed = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 2000 })
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
const CANCEL = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]
const ESC = { key: 'Escape', wait: 400 }
const HAS = (...has) => ({ check: { has, timeoutMs: 6000 } })

const MESSAGE = 'Proof: the room lost its link to YouTube for a moment.'
const request = (n, name) => ({
  requestId: `r_${n}`,
  name,
  askedAt: `2026-11-25T12:0${n}:00Z`,
  device: 'laptop'
})
const WITH_REQUEST = room({ requests: [request(1, 'Lin')], message: MESSAGE })
// Three people in a room for three.
const FULL = (() => {
  const r = room()
  r.room.limits = { ...r.room.limits, roomSize: 3 }
  return r
})()
// Only the host.
const EMPTY = (() => {
  const r = room()
  r.room.guests = []
  r.room.participants = r.room.participants.filter((p) => p.role === 'host')
  r.room.stage = { ...r.room.stage, onStage: r.room.participants.map((p) => p.identity) }
  return r
})()

// No plan, an allowance with talk shows (so the page shows) and the room closed: the Premium lock.
const LOCKED = (() => {
  const r = room()
  r.entitled = false
  r.plan = null
  r.allowance = { enabled: true, talkShows: true }
  r.room.phase = 'closed'
  return r
})()

// A paid plan whose cloud isn't on yet: the rollout's lock, with no View Premium.
const CLOUD_NOT_YET = (() => {
  const r = room()
  r.entitled = false
  r.plan = 'premium'
  r.allowance = { enabled: true, talkShows: true }
  r.room.phase = 'closed'
  return r
})()
// Entitled, but the allowance has no talk shows yet and the room is closed: the Guests page leaves the sidebar, and the
// page itself (opened directly) shows the rollout's lock.
const NO_TALK_SHOWS = (() => {
  const r = room()
  r.entitled = true
  r.plan = 'premium'
  r.allowance = { enabled: true, talkShows: false }
  r.room.phase = 'closed'
  return r
})()
const NO_VIEW_PREMIUM = { check: { lacks: [{ role: 'button', label: 'View Premium' }] } }
const SIDEBAR_GUESTS = { role: 'button', label: 'Guests' }

const NOW = '2026-12-11T10:00:00.000Z'
const RECORDING = {
  event: 'recording.status',
  payload: { state: 'recording', sessionId: 'proof-guests', startedAt: NOW, durationMs: 0 },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const MORE_ADA = { click: { name: 'More for Ada', role: 'button' }, wait: 700 }
// Ban and Unmute pressed for real, answered by the proxy with the same synthetic room (`cloud.guest.act`), so nobody is
// banned or unmuted: the page shows its toast.
const GUEST_ACT_FAKE = { mitm: { 'cloud.guest.act': { ok: true, payload: room() } } }
const MITM_CLEAR = { mitmClear: true }

const OFFLINE = (offline) => ({ cmd: ['guests-page-offline', { offline }], wait: 600 })
const OFFLINE_LINE = 'Videorc is reconnecting. These controls come back in a moment.'
const state = (id, steps, close = [], fin = []) => ({
  id,
  open: GUESTS,
  steps: [SCROLL_TOP, ...steps],
  close,
  finally: [...fin, ESC, UNSEED, SCROLL_TOP]
})

export const SCENARIOS = [
  // The open room with a join request and the room's message.
  state('gp-open', [seed('open'), ...push(WITH_REQUEST)]),
  // P911: New link asks first while people are in.
  state(
    'gp-new-link',
    [seed('open'), { click: { name: 'New link', role: 'button' }, wait: 800 }],
    CANCEL,
    CANCEL
  ),
  // P922-P925: Ada's ⋯ menu.
  { ...state('gp-menu', [seed('open'), MORE_ADA], [ESC], [ESC]), menuWalk: 4 },
  // P926: Rename guest.
  state(
    'gp-rename',
    [seed('open'), MORE_ADA, { click: { name: 'Rename…', role: 'menu-item' }, wait: 800 }],
    CANCEL,
    CANCEL
  ),
  // P927: Remove Ada?
  state(
    'gp-remove',
    [seed('open'), MORE_ADA, { click: { name: 'Remove…', role: 'menu-item' }, wait: 800 }],
    CANCEL,
    CANCEL
  ),
  // P925: Ban Ada?
  state(
    'gp-ban',
    [seed('open'), MORE_ADA, { click: { name: 'Ban…', role: 'menu-item' }, wait: 800 }],
    CANCEL,
    CANCEL
  ),
  // P928: Ban Ada confirmed, then the new-link toast.
  state(
    'gp-ban-done',
    [
      seed('open'),
      GUEST_ACT_FAKE,
      MORE_ADA,
      { click: { name: 'Ban…', role: 'menu-item' }, wait: 800 },
      { click: { name: 'Ban Ada', role: 'button' }, wait: 1000 },
      HAS('New link. Share it again with your guests.')
    ],
    [],
    [MITM_CLEAR]
  ),
  // P929: Let Grace unmute, then its toast.
  state(
    'gp-unmute-done',
    [
      seed('open'),
      GUEST_ACT_FAKE,
      { click: { name: 'Let Grace unmute', role: 'button' }, wait: 1000 },
      HAS('Grace can talk again once they unmute.')
    ],
    [],
    [MITM_CLEAR]
  ),
  // P931: Close the room asks first.
  state(
    'gp-close-question',
    [seed('open'), { click: { name: 'Close the room', role: 'button' }, wait: 800 }],
    CANCEL,
    CANCEL
  ),
  // P913: the room is full.
  state('gp-full', [seed('open'), ...push(FULL)]),
  // P914: nobody has joined.
  state('gp-empty', [seed('open'), ...push(EMPTY)]),
  // P899: the room closed.
  state('gp-closed', [seed('closed')]),
  // P896: no plan (Talk shows with guests come with Videorc Premium.), with View Premium; the room closed.
  state('gp-locked', [seed('closed'), ...push(LOCKED)]),
  // P938: a paid plan whose cloud isn't on yet; no upsell.
  state('gp-locked-cloud', [seed('closed'), ...push(CLOUD_NOT_YET), NO_VIEW_PREMIUM]),
  // P938: no talk shows in the allowance yet; no upsell.
  state('gp-locked-rollout', [seed('closed'), ...push(NO_TALK_SHOWS), NO_VIEW_PREMIUM]),
  // P937: the Guests row shows with talk shows in the allowance, and leaves the sidebar without them (room closed).
  state('gp-visible', [seed('closed'), ...push(LOCKED), { check: { has: [SIDEBAR_GUESTS] } }]),
  {
    id: 'gp-hidden',
    open: { tab: 'studio' },
    steps: [seed('closed'), ...push(NO_TALK_SHOWS), { check: { lacks: [SIDEBAR_GUESTS] } }],
    finally: [UNSEED]
  },
  // P939: recording holds a closed room.
  state('gp-session', [seed('closed'), RECORDING], [], [IDLE]),
  // P896: the engine reconnecting (the debug `guests-page-offline`, over a connected one) locks the room's controls.
  state(
    'gp-offline',
    [
      seed('closed'),
      OFFLINE(true),
      { check: { disabled: [{ role: 'button', label: 'Open the room' }] } }
    ],
    [OFFLINE(false), { check: { lacks: [OFFLINE_LINE] } }],
    [OFFLINE(false)]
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
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
const OPEN = ['gp-open']

export const ROWS = [
  text('P897', 'Room row', OPEN, '^Room open'),
  text(
    'P897',
    '"Backstage time counts after 30 min"',
    OPEN,
    '^Backstage time counts after 30 min$'
  ),
  text('P898', '"1 wants to join"', OPEN, '^1 wants? to join$'),
  text('P898', '"N on stage"', OPEN, '^\\d+ on stage$'),
  text('P898', '"N backstage"', OPEN, '^\\d+ backstage$'),
  text(
    'P896',
    'The Premium lock',
    ['gp-locked'],
    '^Talk shows with guests come with Videorc Premium\\.$'
  ),
  control('P896', 'Its "View Premium"', ['gp-locked'], '^View Premium$', 'button'),
  text(
    'P938',
    'The cloud-not-yet lock',
    ['gp-locked-cloud'],
    "^Videorc Cloud isn't on for your account yet\\.$"
  ),
  text(
    'P938',
    'The talk-shows-not-yet lock',
    ['gp-locked-rollout'],
    "^Talk shows aren't on for your account yet\\.$"
  ),
  control('P937', '"Guests" in the sidebar (talk shows on)', ['gp-visible'], '^Guests$', 'button'),
  control(
    'P937',
    'The sidebar without "Guests" (no talk shows)',
    ['gp-hidden'],
    '^Studio$',
    'button'
  ),
  text(
    'P896',
    'The offline lock',
    ['gp-offline'],
    '^Videorc is reconnecting\\. These controls come back in a moment\\.$'
  ),
  text(
    'P896',
    'The session lock',
    ['gp-session'],
    '^The room opens once your recording or livestream ends\\.$'
  ),
  control('P899', '"Open the room"', ['gp-closed'], '^Open the room$', 'button'),
  text('P900', 'What the room will send', ['gp-closed'], '^Horizontal \\d+×\\d+, \\d+ fps picture'),
  text('P901', "The room's message", OPEN, `^${esc(MESSAGE)}$`),
  control('P906', '"Invite link" field', OPEN, '^Invite link$', 'text-input'),
  control('P907', '"Copy"', OPEN, '^Copy$', 'button'),
  control('P908', '"New link"', OPEN, '^New link$', 'button'),
  control('P909', 'Door switch', OPEN, '^Let anyone with the link in backstage$', 'switch'),
  text('P910', 'Consent line', OPEN, '^Guests read this before they ask to join: “'),
  text('P911', 'Dialog "Make a new link?"', ['gp-new-link'], '^Make a new link\\?$'),
  text(
    'P912',
    'Limits',
    OPEN,
    '^Up to \\d+ guests? on stage, \\d+ (people|person) in the room\\.$'
  ),
  text('P913', '"The room is full…"', ['gp-full'], '^The room is full\\.'),
  text(
    'P914',
    '"Nobody has joined yet. Share the link."',
    ['gp-empty'],
    '^Nobody has joined yet\\. Share the link\\.$'
  ),
  text('P915', '"Wants to join · 1"', OPEN, '^Wants to join · 1$'),
  text('P915', '"On stage · N"', OPEN, '^On stage · \\d+$'),
  text('P915', '"Backstage · N"', OPEN, '^Backstage · \\d+$'),
  text('P916', 'The request row', OPEN, '^Lin'),
  control('P916', '"Let in"', OPEN, '^Let in$', 'button'),
  control('P916', '"Decline"', OPEN, '^Decline$', 'button'),
  text('P918', 'Connection', OPEN, '(Excellent|Good|Weak|Poor) connection'),
  text('P919', 'Mic badge', OPEN, '(Muted|Mic off|Mic held)'),
  control('P920', 'Mic toggle', OPEN, '^(Mute Ada|Let Grace unmute)$', 'button'),
  control('P921', 'Screen-share toggle', OPEN, '(screen|Screen)', 'button'),
  control('P922', '"More for Ada"', OPEN, '^More for Ada$', 'button'),
  control('P923', '"Rename…"', ['gp-menu'], '^Rename…$', 'menu-item'),
  control('P924', '"Remove…"', ['gp-menu'], '^Remove…$', 'menu-item'),
  control('P925', '"Ban…"', ['gp-menu'], '^Ban…$', 'menu-item'),
  text('P926', 'Dialog "Rename guest"', ['gp-rename'], '^Rename guest$'),
  control('P926', 'Its "Name"', ['gp-rename'], '^Name$', 'text-input'),
  text('P927', 'Dialog "Remove Ada?"', ['gp-remove'], '^Remove Ada\\?$'),
  text('P928', 'Dialog "Ban Ada?"', ['gp-ban'], '^Ban Ada\\?$'),
  text(
    'P928',
    'Toast "New link. Share it again…"',
    ['gp-ban-done'],
    '^New link\\. Share it again with your guests\\.$'
  ),
  text('P929', 'Unmute toast', ['gp-unmute-done'], '^Grace can talk again once they unmute\\.$'),
  // P905: before the room opens, Copy and New link are off and say why to a screen reader.
  {
    ...text('P905', 'Copy: "Open the room first."', ['gp-closed'], '^Copy$', 'button'),
    description: '^Open the room first\\.$',
    disabled: true
  },
  {
    ...text('P905', 'New link: "Open the room first."', ['gp-closed'], '^New link$', 'button'),
    description: '^Open the room first\\.$',
    disabled: true
  },
  control('P930', '"Close the room"', OPEN, '^Close the room$', 'button'),
  text('P931', 'Dialog "Close the room?"', ['gp-close-question'], '^Close the room\\?$'),
  text(
    'P939',
    '"The room opens once your recording or livestream ends."',
    ['gp-session'],
    '^The room opens once your recording or livestream ends\\.$'
  )
]
