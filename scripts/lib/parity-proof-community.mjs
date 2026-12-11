// Parity proof scenarios and rows for Sidekick → Community (P1184-P1211, the lines not proved yet on Windows): the
// Premium lock, the header and backfill, the remember offer, links that need you, the people list and its filters, the
// person card (Wave, Same person as…, the ⋯ menu, memories, linked accounts, the note), the preview and the settings.
//
//   pnpm proof:parity --mitm --build <dir> --area community \
//     --scenarios scripts/lib/parity-proof-community.mjs \
//     --rows scripts/lib/parity-proof-community.mjs --out <records dir>
//
// Fake people only: the debug `studio-cohost-parity-seed` answers Premium, the Sidekick settings, the list and each
// person's card inside the app; the header counts and the link suggestions are answered by the backend proxy
// (`--mitm`). Every Forget is opened and cancelled; nothing is waved, linked, marked, exported or imported. The preview
// buttons are never pressed. No sound plays.

const COMMUNITY = { tab: 'ai', subTab: 'community' }
const NOW = '2026-12-08T20:00:00Z'
const account = (platform, authorId, name, extra = {}) => ({
  accountKey: `${platform}:${authorId}`,
  platform,
  authorId,
  name,
  ...extra
})
const ADA = {
  id: 'p-ada',
  name: 'Ada',
  platforms: ['twitch'],
  streams: 14,
  messages: 812,
  inARow: 5,
  regular: true,
  firstSeenAt: '2026-03-02T18:00:00Z',
  lastSeenAt: NOW,
  support: { bits: 4500, giftedSubs: 3 },
  note: 'Mods the Discord.',
  status: 'normal',
  accounts: [account('twitch', '42', 'Ada', { handle: 'ada_l' })],
  memories: [{ id: 'm1', text: 'Learning Rust' }],
  suggestions: [],
  youtube: false
}
const KIM = {
  id: 'p-kim',
  name: 'Kim',
  platforms: ['twitch', 'youtube'],
  streams: 9,
  messages: 300,
  inARow: 2,
  regular: true,
  firstSeenAt: '2026-05-02T18:00:00Z',
  lastSeenAt: '2026-12-05T20:00:00Z',
  note: '',
  status: 'normal',
  accounts: [account('twitch', '55', 'Kim'), account('youtube', 'UCkim', 'Kim K')],
  memories: [],
  suggestions: [
    {
      accountA: account('twitch', '55', 'Kim'),
      accountB: account('kick', '9', 'kim_k'),
      reason: 'name',
      createdAt: NOW
    }
  ],
  youtube: true
}
const BOT = {
  id: 'p-bot',
  name: 'Nightbot',
  platforms: ['youtube'],
  streams: 41,
  messages: 90,
  regular: false,
  lastSeenAt: NOW,
  status: 'bot',
  accounts: [account('youtube', 'UCbot', 'Nightbot')],
  memories: [],
  youtube: true
}
const COMMUNITY_SETTINGS = (extra = {}) => ({
  community: {
    enabled: true,
    welcomeOnStream: true,
    milestoneCards: false,
    regularStreams: 3,
    remember: false,
    rememberOffered: false,
    ...extra
  }
})
const SUMMARY = {
  people: 3,
  regulars: 2,
  streams: 41,
  newRegularsThisWeek: 1,
  linksPending: 1,
  backfill: { state: 'running', done: 12, total: 41 }
}
const SUGGESTIONS = {
  suggestions: [
    {
      accountA: account('kick', '777', 'sam_k'),
      accountB: account('twitch', '888', 'Sam'),
      reason: 'name',
      createdAt: NOW
    }
  ]
}
const seed = ({
  premium = true,
  settings = COMMUNITY_SETTINGS(),
  people = [ADA, KIM, BOT]
} = {}) => [
  {
    mitm: {
      'cohost.community.summary': { ok: true, payload: SUMMARY },
      'cohost.community.suggestions': { ok: true, payload: SUGGESTIONS }
    },
    wait: 100
  },
  {
    cmd: ['studio-cohost-parity-seed', { premium, settings, communityPeople: people }],
    wait: 1500
  }
]
const CLEAR = [
  { mitmClear: true, wait: 100 },
  { cmd: ['studio-cohost-parity-seed', { clear: true }], optional: true, wait: 600 }
]
const CANCEL = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]
const scenario = (id, steps, extra = {}) => ({
  id,
  open: COMMUNITY,
  steps,
  close: extra.close ?? [],
  finally: [...(extra.close ?? []), ...CLEAR],
  ...(extra.menuWalk ? { menuWalk: extra.menuWalk } : {})
})
const OPEN_ADA = { click: { name: 'Ada' }, wait: 1200 }
const OPEN_KIM = { click: { name: 'Kim' }, wait: 1200 }

export const SCENARIOS = [
  scenario('cm-locked', seed({ premium: false })),
  scenario('cm-main', seed()),
  scenario('cm-remember-on', seed({ settings: COMMUNITY_SETTINGS({ remember: true }) })),
  scenario('cm-empty', seed({ people: [] })),
  scenario('cm-card-ada', [...seed(), OPEN_ADA], { close: CANCEL }),
  scenario('cm-card-kim', [...seed(), OPEN_KIM], { close: CANCEL }),
  // P1194: Same person as… opens the search for the other account (nothing is linked).
  scenario(
    'cm-link-picker',
    [...seed(), OPEN_ADA, { click: { name: 'Same person as…', role: 'button' }, wait: 900 }],
    { close: CANCEL }
  ),
  // P1195: Forget Ada… asks first (cancelled).
  scenario(
    'cm-forget-person',
    [...seed(), OPEN_ADA, { click: { name: 'Forget Ada…', role: 'button' }, wait: 800 }],
    { close: [...CANCEL, ...CANCEL] }
  ),
  // P1196: a memory's Forget asks first (cancelled).
  scenario(
    'cm-forget-memory',
    [...seed(), OPEN_ADA, { click: { name: 'Forget “Learning Rust”', role: 'button' }, wait: 800 }],
    { close: [...CANCEL, ...CANCEL] }
  ),
  // P1209: Copy puts the disclosure line on the clipboard (put back after the state).
  {
    ...scenario('cm-copied', [
      ...seed(),
      { scroll: { dy: 800 }, wait: 400 },
      // "Copied" shows for 1.5 s (Electron's COPIED_FEEDBACK_MS), so the state reads its tree at once.
      { click: { name: 'Copy', role: 'button' }, wait: 50 }
    ]),
    preserveClipboard: true,
    settleMs: 0
  },
  // P1211: Forget everyone… asks first (cancelled).
  scenario(
    'cm-forget-everyone',
    [
      ...seed(),
      { scroll: { dy: 800 }, wait: 400 },
      { click: { name: 'Forget everyone…', role: 'button' }, wait: 800 }
    ],
    { close: CANCEL }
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
const MAIN = ['cm-main']
const ADA_CARD = ['cm-card-ada']
const KIM_CARD = ['cm-card-kim']

export const ROWS = [
  text(
    'P1184',
    'Premium lock alert',
    ['cm-locked'],
    '^Sidekick remembers what your regulars tell it with Premium\\.$',
    'status'
  ),
  control('P1184', '"View Premium"', ['cm-locked'], '^View Premium$', 'button'),
  text('P1185', '"Your community"', MAIN, '^Your community$', 'heading'),
  text(
    'P1185',
    'Header line',
    MAIN,
    '^Videorc knows 3 people from your 41 streams on this computer\\. 2 are regulars\\.$'
  ),
  text(
    'P1185',
    '"Reading your past streams"',
    MAIN,
    '^Reading your past streams$',
    'progress-indicator'
  ),
  text(
    'P1186',
    'Remember offer',
    MAIN,
    '^Let Sidekick remember what your regulars tell it\\?$',
    'status'
  ),
  control('P1186', '"Turn on"', MAIN, '^Turn on$', 'button'),
  control('P1186', '"Not now"', MAIN, '^Not now$', 'button'),
  text('P1187', '"Links that need you"', MAIN, '^Links that need you$', 'heading'),
  text('P1187', 'Suggested accounts', MAIN, '^sam_k$'),
  control('P1187', '"Same person"', MAIN, '^Same person$', 'button'),
  control('P1187', '"Not the same"', MAIN, '^Not the same$', 'button'),
  control('P1188', '"Search people"', MAIN, '^Search people$', 'text-input'),
  control('P1189', '"Sort people"', MAIN, '^Sort people$', 'combo-box'),
  text('P1190', '"Show"', MAIN, '^Show$', 'radio-group'),
  control('P1190', '"Regulars"', MAIN, '^Regulars$', 'radio-button'),
  control('P1191', 'Person row "Ada"', MAIN, '^Ada$', 'button'),
  text('P1191', 'Empty state', ['cm-empty'], '^No regulars yet$'),
  text('P1192', 'Person card', ADA_CARD, '^Ada$', 'dialog'),
  text('P1192', 'Card stats', ADA_CARD, '^14 streams · since March 2026'),
  control('P1193', '"Wave"', ADA_CARD, '^Wave$', 'button'),
  control('P1194', '"Same person as…"', ADA_CARD, '^Same person as…$', 'button'),
  control('P1194', 'Same person search', ['cm-link-picker'], '^Same person as…$', 'text-input'),
  control('P1195', '"Mark as bot"', ADA_CARD, '^Mark as bot$', 'button'),
  control('P1195', '"Forget Ada…"', ADA_CARD, '^Forget Ada…$', 'button'),
  text('P1195', 'Confirm "Forget Ada?"', ['cm-forget-person'], '^Forget Ada\\?$'),
  text('P1196', 'Memory', ADA_CARD, '^Learning Rust$'),
  control('P1196', 'Memory "Forget …"', ADA_CARD, '^Forget “Learning Rust”$', 'button'),
  text('P1196', 'Confirm "Forget this memory?"', ['cm-forget-memory'], '^Forget this memory\\?$'),
  text('P1197', 'Linked account', KIM_CARD, '^YouTube'),
  control('P1197', 'Linked account "Not the same"', KIM_CARD, '^Not the same$', 'button'),
  text('P1198', 'Suggestion on the card', KIM_CARD, '^kim_k — name$'),
  control('P1198', 'Suggestion "Same person"', KIM_CARD, '^Same person$', 'button'),
  control('P1199', '"Your note"', ADA_CARD, '^Your note$', 'multiline-text-input'),
  text(
    'P1200',
    'YouTube retention note',
    KIM_CARD,
    "^YouTube viewers are remembered for 30 days after they chat \\(YouTube's rules\\)\\.$",
    'status'
  ),
  control('P1201', '"Play a welcome"', MAIN, '^Play a welcome$', 'button'),
  control('P1201', '"Play a milestone"', MAIN, '^Play a milestone$', 'button'),
  control('P1202', '"Remember my community"', MAIN, '^Remember my community$', 'switch'),
  control('P1203', '"Welcome regulars on stream"', MAIN, '^Welcome regulars on stream$', 'switch'),
  control(
    'P1204',
    '"Show milestone cards automatically"',
    MAIN,
    '^Show milestone cards automatically$',
    'switch'
  ),
  control('P1205', '"Regular after"', MAIN, '^Regular after$', 'combo-box'),
  text(
    'P1206',
    'Retention alert',
    MAIN,
    '^Twitch, Kick and X viewers are forgotten 12 months',
    'status'
  ),
  control('P1207', '"Sidekick remembers"', MAIN, '^Sidekick remembers$', 'switch'),
  control('P1207', '"Sidekick remembers" on', ['cm-remember-on'], '^Sidekick remembers$', 'switch'),
  text('P1208', '"Community sync" (always disabled)', MAIN, '^Community sync$', 'switch', {
    disabled: true
  }),
  text(
    'P1209',
    'Disclosure line',
    MAIN,
    '^Videorc remembers regulars so Sidekick can greet you\\.'
  ),
  control('P1209', '"Copy"', MAIN, '^Copy$', 'button'),
  text('P1209', '"Copied"', ['cm-copied'], '^Copied$'),
  control('P1210', '"Export…"', MAIN, '^Export…$', 'button'),
  control('P1210', '"Import…"', MAIN, '^Import…$', 'button'),
  control('P1211', '"Forget everyone…"', MAIN, '^Forget everyone…$', 'button'),
  text('P1211', 'Confirm "Forget everyone?"', ['cm-forget-everyone'], '^Forget everyone\\?$')
]
