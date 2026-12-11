// Windows parity proof for Destinations → Stream details (docs/gpui/parity.md P734-P737, P741-P743, P745, P747-P751):
// the section's status badge and Save, its loading line, the thumbnail, and the fields inside each destination's row
// (a custom title with Twitch's and X's notes, YouTube's description and privacy, the Twitch and Kick categories and
// X's announcement switch), and the shared title with its counter, description, and privacy with its note.
// `parity-proof-stream-details.mjs` covers the accordion itself (P738-P740, P744, P746).
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area stream-details-fields \
//     --scenarios scripts/lib/parity-proof-stream-details-fields.mjs \
//     --rows scripts/lib/parity-proof-stream-details-fields.mjs
//
// Fake data only. The launch's `streamTargets.metadata.get` is refused by the backend proxy (`--mitm`), so the section
// opens on its loading line; the draft is then a pushed `streamTargets.metadata.changed` (the backend still validates
// it). The destinations are stream-key ones on loopback, and the Twitch and Kick accounts the debug
// `studio-destinations-parity-seed`. Nothing is saved: the one typed title is the last state, and no category is
// picked, no switch flipped and no thumbnail chosen. Nothing goes live.

export const LAUNCH = {
  initOverrides: {
    'streamTargets.metadata.get': {
      ok: false,
      error: { code: 'io', message: 'Proof: the draft is held back.' }
    }
  }
}

const DESTINATIONS = { tab: 'streaming' }

const manual = (id, platform, label) => ({
  id,
  platform,
  label,
  enabled: true,
  authMode: 'manual-rtmp',
  serverUrl: 'rtmp://127.0.0.1/live',
  streamKeyPresent: true
})
const configure = (targets) => ({
  cmd: ['studio-capture-configure', { config: { streaming: { targets } } }],
  wait: 700
})
const NATIVES = configure([
  manual('youtube-proof', 'youtube', 'YouTube'),
  manual('twitch-proof', 'twitch', 'Twitch'),
  manual('kick-proof', 'kick', 'Kick'),
  manual('x-proof', 'x', 'X')
])
const RESTORE = configure([manual('custom-proof', 'custom', 'Custom RTMP')])

const account = (platform, label) => ({
  id: `proof-${platform}-acc`,
  platform,
  accountId: `proof-${platform}-1`,
  accountLabel: label,
  status: 'connected'
})
const ACCOUNTS = {
  cmd: [
    'studio-destinations-parity-seed',
    { clear: true, accounts: [account('twitch', 'ProofTwitch'), account('kick', 'ProofKick')] }
  ],
  wait: 500
}
const UNSEED = { cmd: ['studio-destinations-parity-seed', { clear: true }], wait: 400 }

const UPDATED = '2026-12-10T20:00:00Z'
const target = (platform, extra = {}) => ({
  platform,
  customize: false,
  title: '',
  description: '',
  privacy: 'unlisted',
  updatedAt: UPDATED,
  ...extra
})
const DRAFT = {
  title: 'Rust night',
  description: 'Building a parser live.',
  defaultPrivacy: 'unlisted',
  targetOverrides: [
    target('youtube', {
      customize: true,
      title: 'Rust night on YouTube',
      description: 'Building a parser live, with chapters.',
      privacy: 'public',
      youtubeMadeForKids: false
    }),
    target('twitch', {
      customize: true,
      title: 'Rust night on Twitch',
      twitchCategoryId: '1469308723',
      twitchCategoryName: 'Software and Game Development',
      twitchLanguage: 'en'
    }),
    target('kick', { kickCategoryId: 15, kickCategoryName: 'Just Chatting' }),
    target('x', { customize: true, title: 'Live now: Rust night', xAnnounce: true })
  ],
  updatedAt: UPDATED
}
const PUSH_DRAFT = { event: 'streamTargets.metadata.changed', payload: DRAFT, wait: 1500 }

const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 250 }
const TO_DETAILS = { scroll: { dy: 450 }, wait: 450 }
const SETUP = [SCROLL_TOP, NATIVES, ACCOUNTS, PUSH_DRAFT, TO_DETAILS]
// A destination's row opens and closes from its header.
const ROW = (platform) => ({
  click: { id: `stream-details-${platform}`, role: 'button' },
  wait: 600
})
const UNROW = (platform) => ({ ...ROW(platform), opt: true })

const state = (id, steps, close = [], fin = [RESTORE, UNSEED]) => ({
  id,
  open: DESTINATIONS,
  steps,
  close,
  finally: fin
})
const row = (id, platform) =>
  state(id, [...SETUP, ROW(platform)], [UNROW(platform)], [UNROW(platform), RESTORE, UNSEED])

export const SCENARIOS = [
  // P736: the draft hasn't come (the launch's read was refused). First, while no draft has been pushed.
  state('sd-loading', [SCROLL_TOP, NATIVES], [], [RESTORE]),
  // P734, P735, P737: the draft, checked by the backend.
  state('sd-draft', SETUP),
  // P741-P743: YouTube's own title, description and privacy.
  row('sd-youtube', 'youtube'),
  // P741, P745: Twitch's own title (and its note) and its category.
  row('sd-twitch', 'twitch'),
  // P747: Kick's category.
  row('sd-kick', 'kick'),
  // P741, P748: X's own title (and its note) and the announcement switch.
  row('sd-x', 'x'),
  // P734: a typed title is "Unsaved changes". Last: the draft stays edited until the app quits; nothing is saved.
  state('sd-unsaved', [
    ...SETUP,
    SCROLL_TOP,
    { type: { selector: { label: 'Title', role: 'text-input' }, text: ' (proof)' }, wait: 800 }
  ]),
  // P749: a title emptied by the streamer is an error (an empty title is none until it is edited). After sd-unsaved,
  // for the same reason; nothing is saved.
  state('sd-no-title', [
    ...SETUP,
    SCROLL_TOP,
    { type: { selector: { label: 'Title', role: 'text-input' }, text: 'x' }, wait: 300 },
    { key: 'a', mods: ['cmd'], wait: 200 },
    { key: 'Backspace', wait: 800 },
    { check: { has: ['Add a title before you go live.'], timeoutMs: 4000 } }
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
const DRAFTS = ['sd-draft']

export const ROWS = [
  control('P749', '"Title"', DRAFTS, '^Title$', 'text-input'),
  text('P749', 'Its counter', DRAFTS, '^\\d+/\\d+$'),
  text('P749', 'The required error', ['sd-no-title'], '^Add a title before you go live\\.$'),
  control('P750', '"Description"', DRAFTS, '^Description$', 'multiline-text-input'),
  text('P751', '"Privacy"', DRAFTS, '^Privacy$'),
  control('P751', '"Public"', DRAFTS, '^Public$', 'radio-button'),
  text('P751', 'Its note', DRAFTS, 'Twitch, Kick and X are always public\\.$'),
  text('P734', 'Badge "Checked"', DRAFTS, '^Checked$'),
  text('P734', 'Badge "Unsaved changes"', ['sd-unsaved'], '^Unsaved changes$'),
  control('P735', '"Save"', DRAFTS, '^Save$', 'button'),
  text('P736', '"Loading stream details…"', ['sd-loading'], '^Loading stream details…$', 'status'),
  text('P737', '"Thumbnail"', DRAFTS, '^Thumbnail$'),
  text(
    'P737',
    'Why it is off (stream key)',
    DRAFTS,
    "^Stream key destinations can't receive a thumbnail\\. Connect the YouTube account, or set it in YouTube Studio\\.$"
  ),
  text(
    'P737',
    '"Choose thumbnail…" off without the YouTube account',
    DRAFTS,
    '^Choose thumbnail…$',
    'button',
    {
      disabled: true
    }
  ),
  control('P741', '"YouTube Title"', ['sd-youtube'], '^YouTube Title$', 'text-input'),
  control('P741', '"Twitch Title"', ['sd-twitch'], '^Twitch Title$', 'text-input'),
  text('P741', 'Twitch note', ['sd-twitch'], '^Twitch supports title, category, and language\\.$'),
  control('P741', '"X Title"', ['sd-x'], '^X Title$', 'text-input'),
  text('P741', 'X note', ['sd-x'], "^On X the title is also the announcement post's text\\.$"),
  control(
    'P742',
    '"YouTube Description"',
    ['sd-youtube'],
    '^YouTube Description$',
    'multiline-text-input'
  ),
  text('P743', '"YouTube Privacy"', ['sd-youtube'], '^YouTube Privacy$'),
  control('P743', '"Private"', ['sd-youtube'], '^Private$', 'radio-button'),
  control('P743', '"Unlisted"', ['sd-youtube'], '^Unlisted$', 'radio-button'),
  control('P743', '"Public"', ['sd-youtube'], '^Public$', 'radio-button'),
  text('P745', '"Twitch category"', ['sd-twitch'], '^Twitch category$'),
  control('P745', 'Its picker', ['sd-twitch'], '^Software and Game Development$', 'button'),
  text('P747', '"Kick category"', ['sd-kick'], '^Kick category$'),
  control('P747', 'Its picker', ['sd-kick'], '^Just Chatting$', 'button'),
  control('P748', '"Announce on X timeline"', ['sd-x'], '^Announce on X timeline$', 'switch')
]
