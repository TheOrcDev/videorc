// Parity proof scenarios and rows for the Destination card (P692-P729): the row (title, context, badges, switch), the
// open card's stream-key fields and their questions, signing in (Connect, the browser wait, the account, Reconnect,
// Disconnect, permissions, the YouTube channel and the vertical twin) and X Live's block.
//
//   pnpm proof:parity --mitm --build <dir> --area destination-card \
//     --scenarios scripts/lib/parity-proof-destination-card.mjs \
//     --rows scripts/lib/parity-proof-destination-card.mjs --out <records dir>
//
// Fake data only. Each scenario holds its own destinations (`studio-capture-configure`), with ids no other area uses,
// and the debug `studio-destinations-parity-seed` brings the accounts, provider credentials, X Live's capability and a
// fake sign-in page (`oauthStartUrl`: no provider is asked). `os-integration-parity-seed interceptUrls` captures every
// page the app would open, so no browser opens. A destination's running state (P694, P695, P699) and YouTube's API
// pause (P705) are events the backend proxy pushes (`--mitm`); nothing streams. Every question is cancelled, never
// answered, so no key is saved, cleared or signed out. No sound plays.
//
// A card opens with a press on its title; the press is skipped while a line only the open card shows is in the tree,
// so a card that opened by itself (the first one needing setup, D-14) or in an earlier look stays open.

const LIVE_TAB = { tab: 'live' }
const NOW = '2026-12-09T10:00:00Z'
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
const CAPTURE_URLS = { cmd: ['os-integration-parity-seed', { interceptUrls: true }], wait: 200 }

function target(id, platform, label, extra = {}) {
  return {
    id,
    platform,
    label,
    enabled: true,
    serverUrl: '',
    urlMode: 'server-and-key',
    streamKeyPresent: false,
    authMode: 'manual-rtmp',
    outputOrientation: 'horizontal',
    createdAt: NOW,
    updatedAt: NOW,
    ...extra
  }
}
const configure = (targets) => ({
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streaming: {
          targets,
          enabledTargetIds: targets.filter((t) => t.enabled).map((t) => t.id)
        }
      }
    }
  ],
  wait: 500
})
const seed = (params) => ({
  cmd: ['studio-destinations-parity-seed', { clear: true, ...params }],
  wait: 600
})
const open = (id, unless) => ({ click: { id: `dest-${id}` }, unless, wait: 500 })

const READY = ['youtube', 'twitch', 'kick', 'x'].map((platform) => ({
  platform,
  ready: true,
  clientIdSource: 'smoke'
}))
const account = (platform, accountId, accountLabel, extra = {}) => ({
  id: `${platform}-proof`,
  platform,
  accountId,
  accountLabel,
  status: 'connected',
  ...extra
})

const NO_RUNTIME = { event: 'stream.targets', payload: { targets: [] }, wait: 300 }
const NOT_PAUSED = { event: 'youtube.quota', payload: { pausedUntil: null }, wait: 300 }
const CLEAR = [
  { cmd: ['studio-destinations-parity-seed', { clear: true }], optional: true, wait: 300 },
  { cmd: ['os-integration-parity-seed', { clear: true }], optional: true, wait: 200 },
  configure([])
]
const cancelQuestion = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]

// Custom RTMP with a saved key (ends 1234), a previous one (ends 0042), its own quality and a prepared state.
const CUSTOM = target('dc-custom', 'custom', 'Custom RTMP', {
  serverUrl: 'rtmp://127.0.0.1:1/live',
  streamKeyPresent: true,
  streamKeyHint: '••••1234',
  previousStreamKeyPresent: true,
  previousStreamKeyHint: '••••0042',
  outputPreset: 'stream-safe-1080p60',
  status: { state: 'ready' }
})
const CUSTOM_SETUP = [SCROLL_TOP, configure([CUSTOM]), seed({}), open('dc-custom', 'URL mode')]
const TYPE_KEY = {
  cmd: [
    'ui-set-value',
    { role: 'text-input', label: 'Paste a new key to replace it', value: 'proof-key-5678' }
  ],
  wait: 400
}

// The same server, as one full URL with the key in it.
const CUSTOM_FULL = target('dc-custom-full', 'custom', 'Custom RTMP', {
  urlMode: 'full-url',
  streamKeyPresent: true,
  streamKeyHint: '••••9876'
})

// Kick by stream key, reconnecting and behind on its uplink (pushed).
const KICK_KEY = target('dc-kick', 'kick', 'Kick', {
  serverUrl: 'rtmps://fa723fc1b171.global-contribute.live-video.net/app',
  streamKeyPresent: true,
  streamKeyHint: '••••4321'
})
const KICK_RUNTIME = {
  event: 'stream.targets',
  payload: {
    targets: [
      {
        targetId: 'dc-kick',
        label: 'Kick',
        state: 'reconnecting',
        message: 'Proof: the ingest dropped the connection; reconnecting.',
        uplinkOverflows: 3
      }
    ]
  },
  wait: 900
}

// YouTube signed in, its vertical twin on the same account (9:16).
const YOUTUBE_OAUTH = target('dc-youtube', 'youtube', 'YouTube', { authMode: 'oauth' })
const YOUTUBE_TWIN = target('dc-youtube-vertical', 'youtube', 'YouTube Vertical', {
  authMode: 'oauth',
  outputOrientation: 'vertical'
})
const YOUTUBE_ACCOUNT = account('youtube', 'UC-proof', 'Proof channel', {
  accountHandle: '@proofchannel'
})

const TWITCH_OAUTH = target('dc-twitch', 'twitch', 'Twitch', { authMode: 'oauth' })
// No scopes: Sidekick can't remove messages, and Twitch activity is off (the permissions row).
const TWITCH_ACCOUNT = account('twitch', 'twitch-proof', 'ProofTwitch', {
  accountHandle: 'prooftwitch',
  scopes: []
})

const KICK_OAUTH = target('dc-kick-oauth', 'kick', 'Kick', { authMode: 'oauth' })

const X_OAUTH = target('dc-x', 'x', 'X', { authMode: 'oauth' })
const X_NEEDS_APPROVAL = {
  state: 'needs-authorization',
  nativeAvailable: false,
  message: 'Proof: approve live broadcasting for this account on x.com.',
  docsUrl: 'https://example.invalid/x-producer-docs',
  apiOverviewUrl: 'https://example.invalid/x-api-overview'
}

const QUOTA_UNTIL = new Date(Date.now() + 6 * 3600_000).toISOString()

export const SCENARIOS = [
  {
    // P692-P694, P696-P697, P700-P701, P704, P706, P708-P709, P711.
    id: 'card-custom-saved-key',
    open: LIVE_TAB,
    steps: CUSTOM_SETUP,
    close: [],
    finally: CLEAR
  },
  {
    // P710: a typed key brings Save key.
    id: 'card-custom-key-typed',
    open: LIVE_TAB,
    steps: [...CUSTOM_SETUP, TYPE_KEY],
    close: [],
    finally: CLEAR
  },
  {
    // P712: Save key over a saved key asks first.
    id: 'card-custom-replace-question',
    open: LIVE_TAB,
    steps: [...CUSTOM_SETUP, TYPE_KEY, { click: { id: 'dest-save-key-dc-custom' }, wait: 700 }],
    close: cancelQuestion,
    finally: [...cancelQuestion, ...CLEAR]
  },
  {
    // P713: Clear asks first.
    id: 'card-custom-remove-question',
    open: LIVE_TAB,
    steps: [...CUSTOM_SETUP, { click: { id: 'dest-clear-key-dc-custom' }, wait: 700 }],
    close: cancelQuestion,
    finally: [...cancelQuestion, ...CLEAR]
  },
  {
    // P706-P708: the full URL field, a typed URL's Save URL, and Clear.
    id: 'card-custom-full-url',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([CUSTOM_FULL]),
      seed({}),
      open('dc-custom-full', 'URL mode'),
      {
        cmd: [
          'ui-set-value',
          {
            role: 'text-input',
            label: 'Full RTMP URL',
            value: 'rtmp://127.0.0.1:1/live/proof-5678'
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR
  },
  {
    // P694 (running state), P695, P699, P702, P704 (Kick dashboard).
    id: 'card-kick-reconnecting',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([KICK_KEY]),
      seed({ credentials: READY }),
      KICK_RUNTIME,
      open('dc-kick', 'Connect with')
    ],
    close: [],
    finally: [NO_RUNTIME, ...CLEAR]
  },
  {
    // P703: the key-only notes (Facebook, TikTok) and Live Producer / TikTok LIVE Center.
    id: 'card-key-only',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([
        target('dc-facebook', 'facebook', 'Facebook'),
        target('dc-tiktok', 'tiktok', 'TikTok')
      ]),
      seed({}),
      open('dc-facebook', "Signing in with Facebook isn't available yet. Use a stream key."),
      open('dc-tiktok', 'TikTok uses a stream key.')
    ],
    close: [],
    finally: CLEAR
  },
  {
    // P705: YouTube's API paused (pushed), on a signed-in card.
    id: 'card-youtube-api-paused',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([YOUTUBE_OAUTH]),
      seed({ credentials: READY, accounts: [YOUTUBE_ACCOUNT] }),
      { event: 'youtube.quota', payload: { pausedUntil: QUOTA_UNTIL }, wait: 800 },
      open('dc-youtube', 'Channel')
    ],
    close: [],
    finally: [NOT_PAUSED, ...CLEAR]
  },
  {
    // P702 (Sign in), P714.
    id: 'card-twitch-connect',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([TWITCH_OAUTH]),
      seed({ credentials: READY }),
      open('dc-twitch', 'Connect with')
    ],
    close: [],
    finally: CLEAR
  },
  {
    // P716: Connect waits for the browser (the page is fake and captured).
    id: 'card-twitch-sign-in-wait',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      CAPTURE_URLS,
      configure([TWITCH_OAUTH]),
      seed({ credentials: READY, oauthStartUrl: 'https://example.invalid/oauth/sign-in' }),
      open('dc-twitch', 'Connect with'),
      {
        click: { id: 'dest-connect-dc-twitch' },
        unless: 'Waiting for your browser…',
        wait: 1200
      }
    ],
    close: [],
    finally: [{ click: { id: 'dest-cancel-sign-in-dc-twitch' }, opt: true, wait: 400 }, ...CLEAR]
  },
  {
    // P717, P719, P721: the signed-in account, Disconnect, and the permissions row.
    id: 'card-twitch-account',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([TWITCH_OAUTH]),
      seed({ credentials: READY, accounts: [TWITCH_ACCOUNT] }),
      open('dc-twitch', 'Connect with')
    ],
    close: [],
    finally: CLEAR
  },
  {
    // P720: Disconnect asks first.
    id: 'card-twitch-disconnect-question',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([TWITCH_OAUTH]),
      seed({ credentials: READY, accounts: [TWITCH_ACCOUNT] }),
      open('dc-twitch', 'Connect with'),
      { click: { id: 'dest-disconnect-dc-twitch' }, wait: 700 }
    ],
    close: cancelQuestion,
    finally: [...cancelQuestion, ...CLEAR]
  },
  {
    // P718: an account that lost access.
    id: 'card-kick-needs-reconnect',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([KICK_OAUTH]),
      seed({
        credentials: READY,
        accounts: [account('kick', 'kick-proof', 'ProofKick', { status: 'needs-reconnect' })]
      }),
      open('dc-kick-oauth', 'Connect with')
    ],
    close: [],
    finally: CLEAR
  },
  {
    // P693 (9:16 · account), P722-P724: the channel, its refresh, and the vertical twin's shared line.
    id: 'card-youtube-channel-and-twin',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      configure([YOUTUBE_OAUTH, YOUTUBE_TWIN]),
      seed({ credentials: READY, accounts: [YOUTUBE_ACCOUNT] }),
      open('dc-youtube', 'Channel'),
      open('dc-youtube-vertical', 'Same account and channel as YouTube.')
    ],
    close: [],
    finally: CLEAR
  },
  {
    // P702 (X's two modes), P725-P729: X Live waiting for approval.
    id: 'card-x-live-needs-approval',
    open: LIVE_TAB,
    steps: [
      SCROLL_TOP,
      CAPTURE_URLS,
      configure([X_OAUTH]),
      seed({
        credentials: READY,
        accounts: [account('x', 'x-proof', '@proofx')],
        xCapability: X_NEEDS_APPROVAL
      }),
      open('dc-x', 'Connect with')
    ],
    close: [],
    finally: CLEAR
  }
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

export const ROWS = [
  control(
    'P692',
    'Row title button (destination label)',
    ['card-custom-saved-key'],
    '^Custom RTMP$',
    'button',
    {
      id: 'dest-dc-custom'
    }
  ),
  text(
    'P693',
    'Row context "9:16 · account"',
    ['card-youtube-channel-and-twin'],
    '^9:16 · Proof channel$'
  ),
  text('P694', 'State badge "Prepared"', ['card-custom-saved-key'], '^Prepared$', 'label'),
  text(
    'P694',
    'State badge for a running destination ("Reconnecting…")',
    ['card-kick-reconnecting'],
    '^Reconnecting…$',
    'label'
  ),
  text('P694', 'State badge "API paused"', ['card-youtube-api-paused'], '^API paused$', 'label'),
  text('P694', 'State badge "Needs setup"', ['card-twitch-connect'], '^Needs setup$', 'label'),
  text('P695', '"Falling behind" badge', ['card-kick-reconnecting'], '^Falling behind$', 'label'),
  text(
    'P695',
    'Uplink line',
    ['card-kick-reconnecting'],
    '^Your connection fell behind on this destination 3 times; its viewers skipped a few seconds each time\\.$'
  ),
  text('P696', 'Quality tag badge', ['card-custom-saved-key'], '^1080p · 60 fps$', 'label'),
  control(
    'P697',
    '"Enable {label}" switch',
    ['card-custom-saved-key'],
    '^Enable Custom RTMP$',
    'switch'
  ),
  text(
    'P699',
    "Status message (a running destination's own words)",
    ['card-kick-reconnecting'],
    '^Proof: the ingest dropped the connection; reconnecting\\.$'
  ),
  text('P700', '"Stream quality" field', ['card-custom-saved-key'], '^Stream quality$', 'label'),
  control(
    'P700',
    '"Use default" quality',
    ['card-custom-saved-key'],
    '^Use default$',
    'radio-button'
  ),
  text('P701', '"URL mode" group name', ['card-custom-saved-key'], '^URL mode$', 'radio-group'),
  control(
    'P701',
    '"Server + key" mode',
    ['card-custom-saved-key'],
    '^Server \\+ key$',
    'radio-button'
  ),
  control('P701', '"Full URL" mode', ['card-custom-saved-key'], '^Full URL$', 'radio-button'),
  text(
    'P702',
    '"Connect with" group name',
    ['card-twitch-connect'],
    '^Connect with$',
    'radio-group'
  ),
  control('P702', '"Sign in" mode', ['card-twitch-connect'], '^Sign in$', 'radio-button'),
  control(
    'P702',
    'X: "Sign in · Chat works"',
    ['card-x-live-needs-approval'],
    '^Sign in · Chat works$',
    'radio-button'
  ),
  control(
    'P702',
    'X: "Stream key · No chat"',
    ['card-x-live-needs-approval'],
    '^Stream key · No chat$',
    'radio-button'
  ),
  text(
    'P703',
    'Facebook key-only note',
    ['card-key-only'],
    "^Signing in with Facebook isn't available yet\\. Use a stream key\\.$"
  ),
  text(
    'P703',
    '"{platform} uses a stream key." (TikTok)',
    ['card-key-only'],
    '^TikTok uses a stream key\\.$'
  ),
  text(
    'P704',
    'Key guidance (Custom RTMP)',
    ['card-custom-saved-key'],
    '^Your streaming server gives you its server URL and stream key\\.$'
  ),
  control(
    'P704',
    'Guidance link "Kick dashboard"',
    ['card-kick-reconnecting'],
    '^Kick dashboard',
    'button'
  ),
  control('P704', 'Guidance link "Live Producer"', ['card-key-only'], '^Live Producer', 'button'),
  control(
    'P704',
    'Guidance link "TikTok LIVE Center"',
    ['card-key-only'],
    '^TikTok LIVE Center',
    'button'
  ),
  text(
    'P705',
    'YouTube quota paused alert',
    ['card-youtube-api-paused'],
    "^YouTube's API is paused until "
  ),
  control(
    'P705',
    '"Use stream key" in the quota alert',
    ['card-youtube-api-paused'],
    '^Use stream key$',
    'button'
  ),
  control('P706', '"Server URL" field', ['card-custom-saved-key'], '^Server URL$', 'text-input'),
  control(
    'P706',
    '"Full RTMP URL" field',
    ['card-custom-full-url'],
    '^Full RTMP URL$',
    'text-input'
  ),
  control('P707', '"Save URL"', ['card-custom-full-url'], '^Save URL$', 'button'),
  control('P708', '"Clear" (key)', ['card-custom-saved-key'], '^Clear$', 'button', {
    id: 'dest-clear-key-dc-custom'
  }),
  control('P708', '"Clear" (URL)', ['card-custom-full-url'], '^Clear$', 'button', {
    id: 'dest-clear-url-dc-custom-full'
  }),
  control(
    'P709',
    '"Stream key" field',
    ['card-custom-saved-key'],
    '^Paste a new key to replace it$',
    'text-input'
  ),
  text(
    'P709',
    '"Saved securely · ends ••••" hint',
    ['card-custom-saved-key'],
    '^Saved securely · ends ••••1234$'
  ),
  control('P710', '"Save key"', ['card-custom-key-typed'], '^Save key$', 'button'),
  control(
    'P711',
    '"Restore previous stream key"',
    ['card-custom-saved-key'],
    '^Restore previous stream key \\(ends ••••0042\\)$',
    'button'
  ),
  text(
    'P712',
    'Replace question',
    ['card-custom-replace-question'],
    '^Replace the Custom RTMP stream key\\?$'
  ),
  control(
    'P712',
    '"Replace stream key"',
    ['card-custom-replace-question'],
    '^Replace stream key$',
    'button'
  ),
  text(
    'P713',
    'Remove question',
    ['card-custom-remove-question'],
    '^Remove the Custom RTMP stream key\\?$'
  ),
  control(
    'P713',
    '"Remove stream key"',
    ['card-custom-remove-question'],
    '^Remove stream key$',
    'button'
  ),
  control('P714', '"Connect Twitch"', ['card-twitch-connect'], '^Connect Twitch$', 'button'),
  text(
    'P716',
    '"Waiting for your browser…"',
    ['card-twitch-sign-in-wait'],
    '^Waiting for your browser…$'
  ),
  control('P716', '"Copy link"', ['card-twitch-sign-in-wait'], '^Copy link$', 'button'),
  control('P716', '"Cancel"', ['card-twitch-sign-in-wait'], '^Cancel$', 'button', {
    id: 'dest-cancel-sign-in-dc-twitch'
  }),
  text('P717', 'Account name', ['card-twitch-account'], '^ProofTwitch$'),
  text('P717', 'Account handle', ['card-twitch-account'], '^prooftwitch$'),
  text('P717', '"Connected"', ['card-twitch-account'], '^Connected$', 'label'),
  text(
    'P718',
    '"Needs reconnect" badge',
    ['card-kick-needs-reconnect'],
    '^Needs reconnect$',
    'label'
  ),
  control('P718', '"Reconnect"', ['card-kick-needs-reconnect'], '^Reconnect$', 'button', {
    id: 'dest-reconnect-dc-kick-oauth'
  }),
  control('P719', '"Disconnect"', ['card-twitch-account'], '^Disconnect$', 'button'),
  text(
    'P720',
    'Disconnect question',
    ['card-twitch-disconnect-question'],
    '^Disconnect Twitch\\?$'
  ),
  control(
    'P720',
    '"Disconnect Twitch"',
    ['card-twitch-disconnect-question'],
    '^Disconnect Twitch$',
    'button'
  ),
  text(
    'P721',
    'Permissions line',
    ['card-twitch-account'],
    '^Reconnect Twitch to let Sidekick remove messages'
  ),
  control('P721', 'Permissions "Reconnect"', ['card-twitch-account'], '^Reconnect', 'button', {
    id: 'dest-permissions-dc-twitch'
  }),
  text(
    'P722',
    '"Same account and channel as {label}."',
    ['card-youtube-channel-and-twin'],
    '^Same account and channel as YouTube\\.$'
  ),
  control('P723', '"Channel" select', ['card-youtube-channel-and-twin'], '^Channel$', null, {
    id: 'dest-channel-dc-youtube'
  }),
  control(
    'P724',
    '"Refresh channels"',
    ['card-youtube-channel-and-twin'],
    '^Refresh channels$',
    'button'
  ),
  text(
    'P725',
    'X Live badge "Authorization needed"',
    ['card-x-live-needs-approval'],
    '^Authorization needed$',
    'label'
  ),
  control('P726', '"Check again"', ['card-x-live-needs-approval'], '^Check again$', 'button'),
  control(
    'P727',
    '"Authorize X Live"',
    ['card-x-live-needs-approval'],
    '^Authorize X Live$',
    'button'
  ),
  control(
    'P728',
    '"Use a stream key instead"',
    ['card-x-live-needs-approval'],
    '^Use a stream key instead$',
    'button'
  ),
  control(
    'P729',
    '"X Producer docs"',
    ['card-x-live-needs-approval'],
    '^X Producer docs$',
    'button'
  ),
  control('P729', '"X API overview"', ['card-x-live-needs-approval'], '^X API overview$', 'button')
]
