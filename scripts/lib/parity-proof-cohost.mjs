// Visual + AccessKit parity proof scenarios and rows for Stream Manager
// Co-host pane (`P1256`-`P1280`). Uses debug-only local `studio-cohost-parity-seed`
// with zero cloud AI spend.

const STUDIO_TAB = { tab: 'studio' }
const NOW = () => '__NOW__'
const FUTURE = () => '__FUTURE__'

const OPEN_SM = [
  { cmd: ['comments-window-open'], wait: 400 },
  { cmd: ['comments-window-set-bounds', { width: 1120, height: 820 }], wait: 250 },
  { cmd: ['raise-window', { role: 'stream-manager', level: 'floating', focus: false }], wait: 250 }
]

const SELECT_SIDEKICK_TAB = [{ click: { role: 'tab', name: 'Sidekick' }, wait: 350 }]
// The tab's name carries its unseen badge ("Sidekick · 2") while cards it has not shown wait behind it, so a state that
// seeds questions tries each likely name; a click on the already selected tab changes nothing.
const SELECT_SIDEKICK_TAB_WITH_BADGE = ['', ' · 1', ' · 2', ' · 3', ' · New'].map((badge) => ({
  click: { role: 'tab', name: `Sidekick${badge}` },
  opt: true,
  wait: 200
}))

const CLEAR_COHOST = [
  { cmd: ['studio-cohost-parity-seed', { clear: true }], optional: true },
  { cmd: ['comments-window-close'], optional: true }
]

const BASE_CHAT = (sessionId = 'cohost-session-1') => {
  const ts = new Date().toISOString()
  return {
    sessionId,
    updatedAt: ts,
    providers: [
      {
        id: 'dest-twitch',
        platform: 'twitch',
        targetId: 'dest-twitch',
        read: 'ready',
        write: 'ready',
        state: 'connected',
        moderate: 'ready'
      }
    ],
    messages: [
      {
        id: 'msg-q1',
        platform: 'twitch',
        targetId: 'dest-twitch',
        sessionId,
        authorId: 'u-alex',
        authorName: 'Alex',
        messageText: 'Which mic arm are you using today?',
        eventType: 'message',
        publishedAt: ts,
        receivedAt: ts
      },
      {
        id: 'msg-f1',
        platform: 'twitch',
        targetId: 'dest-twitch',
        sessionId,
        authorId: 'u-spam',
        authorName: 'SpamBot99',
        messageText: 'FREE FOLLOWERS AT shady-link.example',
        eventType: 'message',
        publishedAt: ts,
        receivedAt: ts
      }
    ]
  }
}

const ALIVE_PERSONA = {
  id: 'persona-grum',
  name: 'Grum',
  personality: 'Dry and helpful',
  bubbleStyle: 'speech',
  images: {},
  source: 'default',
  avatar: { kind: 'alive', packId: 'pack-1' },
  motion: {},
  reactions: {}
}

const STILL_PERSONA = {
  id: 'persona-flint',
  name: 'Flint',
  personality: 'Calm stone golem',
  bubbleStyle: 'speech',
  images: {},
  source: 'default',
  avatar: { kind: 'still' },
  motion: {},
  reactions: {}
}

const LIVE_SETTINGS = (overrides = {}) => ({
  enabled: true,
  sensitivity: 'balanced',
  listen: true,
  persona: ALIVE_PERSONA,
  autoChat: {
    talk: 'bubble',
    mode: 'off',
    answers: { enabled: true, cooldownSeconds: 20 },
    banter: { enabled: false, cooldownSeconds: 240 },
    greetings: { enabled: true, ai: true, templates: [], welcomes: {} }
  },
  ...overrides
})

const BASE_STATE = (overrides = {}) => ({
  enabled: true,
  status: 'active',
  tickSeq: 1,
  questions: [],
  flags: [],
  alerts: [],
  promises: [],
  sayHi: [],
  welcomeBack: [],
  recentlyResolved: [],
  utterances: [],
  ...overrides
})

export const SCENARIOS = [
  // P1256: Upsell alert + "View Premium"
  {
    id: 'cohost-upsell',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: false,
            onAir: false,
            aiConsent: false,
            chat: BASE_CHAT('sm-upsell'),
            settings: LIVE_SETTINGS({ enabled: false, persona: null }),
            state: BASE_STATE({ enabled: false, status: 'off' }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1257: "Sidekick needs cloud AI" + "Allow cloud AI..."
  {
    id: 'cohost-consent',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: false,
            aiConsent: false,
            chat: BASE_CHAT('sm-consent'),
            settings: LIVE_SETTINGS({ enabled: false, persona: null }),
            state: BASE_STATE({ enabled: false, status: 'off' }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1258: Nudge "Sidekick is off..." + "Turn on" / "Dismiss"
  {
    id: 'cohost-nudge',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            nudgeDismissed: false,
            chat: BASE_CHAT('sm-nudge'),
            settings: LIVE_SETTINGS({ enabled: false, persona: null }),
            state: BASE_STATE({ enabled: false, status: 'off' }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1259, P1260, P1261, P1262, P1263, P1264, P1265, P1266:
  // Status pill, trend alert, questions list, badges, and question action bar
  {
    id: 'cohost-triage-question',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB_WITH_BADGE,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            listenPromptDismissed: true,
            chat: BASE_CHAT('sm-triage-q'),
            settings: LIVE_SETTINGS({ persona: null }),
            state: BASE_STATE({
              tickSeq: 2,
              alerts: [
                {
                  kind: 'audio',
                  viewers: 3,
                  lastSeenAt: NOW(),
                  active: true
                }
              ],
              spotlight: {
                messageId: 'msg-q1',
                questionId: 'q1',
                expiresAt: FUTURE()
              },
              questions: [
                {
                  id: 'q1',
                  text: 'Which mic arm are you using today?',
                  messageIds: ['msg-q1'],
                  askers: ['Alex'],
                  platforms: ['twitch'],
                  priority: 'high',
                  suggestedReply: 'Using the Elgato Wave Mic Arm LP!',
                  fromNotes: true,
                  onTopic: true,
                  firstSeenAt: NOW(),
                  updatedAt: NOW()
                },
                {
                  id: 'q2',
                  text: 'Will the recording be posted later?',
                  messageIds: ['msg-q2'],
                  askers: ['Sam'],
                  platforms: ['twitch'],
                  priority: 'low',
                  suggestedReply: 'Yes, the VOD goes up right after!',
                  fromNotes: false,
                  onTopic: false,
                  firstSeenAt: NOW(),
                  updatedAt: NOW()
                }
              ]
            }),
            highlight: { phase: 'live', messageId: 'msg-q1' },
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1267, P1268: Flag row + "Jump to message" (Enter) + "Remove from chat" (Shift+Backspace)
  {
    id: 'cohost-triage-flag',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            listenPromptDismissed: true,
            chat: BASE_CHAT('sm-triage-f'),
            settings: LIVE_SETTINGS({ persona: null }),
            state: BASE_STATE({
              tickSeq: 2,
              flags: [
                {
                  messageId: 'msg-f1',
                  kind: 'spam',
                  severity: 'high',
                  reason: 'Repeated scam link in chat',
                  at: NOW()
                }
              ]
            }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1269: "Draft a recap" trigger
  {
    id: 'cohost-recap-draft',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            listenPromptDismissed: true,
            chat: BASE_CHAT('sm-recap-draft'),
            settings: LIVE_SETTINGS({ persona: null }),
            state: BASE_STATE({ tickSeq: 1, recap: null }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1270: Recap card "Edit in chat box" / "Dismiss"
  {
    id: 'cohost-recap-card',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            listenPromptDismissed: true,
            chat: BASE_CHAT('sm-recap-card'),
            settings: LIVE_SETTINGS({ persona: null }),
            state: BASE_STATE({
              tickSeq: 1,
              recap: {
                text: 'Recap: testing Stream Manager Sidekick triage and recap tools.',
                at: NOW(),
                expiresAt: FUTURE()
              }
            }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1271, P1272, P1273, P1274: Answered on air, Promises, Say hi, Welcome back
  {
    id: 'cohost-cards',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      { cmd: ['comments-window-set-bounds', { width: 1120, height: 900 }], wait: 200 },
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            listenPromptDismissed: true,
            chat: BASE_CHAT('sm-cards'),
            settings: LIVE_SETTINGS({ persona: null }),
            state: BASE_STATE({
              tickSeq: 1,
              recentlyResolved: [
                {
                  question: {
                    id: 'r1',
                    text: 'What theme are you using?',
                    messageIds: ['msg-r1'],
                    askers: ['Kai'],
                    platforms: ['twitch'],
                    priority: 'normal',
                    suggestedReply: '',
                    fromNotes: false,
                    onTopic: false,
                    firstSeenAt: NOW(),
                    updatedAt: NOW()
                  },
                  resolvedAt: NOW()
                },
                {
                  question: {
                    id: 'r2',
                    text: 'What keyboard is that?',
                    messageIds: ['msg-r2'],
                    askers: ['Jo'],
                    platforms: ['twitch'],
                    priority: 'normal',
                    suggestedReply: '',
                    fromNotes: false,
                    onTopic: false,
                    firstSeenAt: NOW(),
                    updatedAt: NOW()
                  },
                  resolvedAt: NOW()
                }
              ],
              promises: [
                {
                  id: 'p1',
                  text: 'Share the GitHub repo link',
                  trigger: { kind: 'minutes', value: 10 },
                  firstSeenAt: NOW()
                }
              ],
              sayHi: [
                {
                  authorKey: 'twitch:alice',
                  name: 'Alice',
                  platform: 'twitch',
                  firstSeenAt: NOW()
                }
              ],
              welcomeBack: [
                {
                  personId: 'person-mika',
                  authorKey: 'twitch:mika',
                  name: 'Mika',
                  platform: 'twitch',
                  arrival: { streams: 8, regular: true, inARow: 3 },
                  firstSeenAt: NOW()
                }
              ]
            }),
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1275, P1276, P1277, P1278 (Alive), P1279, P1280:
  // Avatar identity + bubble, off-outputs alert + actions, Say input, React chips, switch, Listen prompt
  {
    id: 'cohost-avatar-alive',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      { cmd: ['comments-window-set-bounds', { width: 1120, height: 860 }], wait: 200 },
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: true,
            aiConsent: true,
            listenPromptDismissed: false,
            chat: BASE_CHAT('sm-avatar-alive'),
            settings: LIVE_SETTINGS({ listen: false, persona: ALIVE_PERSONA }),
            state: BASE_STATE({ tickSeq: 1 }),
            packs: [{ packId: 'pack-1', reactions: ['laugh', 'wave'] }],
            buddy: {
              personaId: 'persona-grum',
              state: 'talk',
              bubble: { text: 'Welcome to the stream!', until: FUTURE() }
            },
            overlayLayout: { buddy: { showOnStream: false, showInRecording: false } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  },

  // P1278 (Still): Reaction chips disabled reason on a Still avatar
  {
    id: 'cohost-avatar-still',
    open: STUDIO_TAB,
    window: 'stream-manager',
    windowSteps: SELECT_SIDEKICK_TAB,
    steps: [
      ...OPEN_SM,
      {
        cmd: [
          'studio-cohost-parity-seed',
          {
            premium: true,
            onAir: false,
            aiConsent: true,
            listenPromptDismissed: true,
            chat: BASE_CHAT('sm-avatar-still'),
            settings: LIVE_SETTINGS({ persona: STILL_PERSONA }),
            state: BASE_STATE({ tickSeq: 1 }),
            packs: [],
            buddy: { personaId: 'persona-flint', state: 'idle', bubble: null },
            overlayLayout: { buddy: { showOnStream: true, showInRecording: true } }
          }
        ],
        wait: 500
      }
    ],
    close: [],
    finally: CLEAR_COHOST
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // P1256
  {
    row: 'P1256',
    title: 'Upsell alert "Sidekick requires Videorc Premium."',
    kind: 'text',
    states: ['cohost-upsell'],
    role: 'status',
    label: 'Sidekick requires Videorc Premium'
  },
  {
    row: 'P1256',
    title: 'Upsell "View Premium" button',
    kind: 'control',
    states: ['cohost-upsell'],
    id: 'cohost-view-premium',
    role: 'button',
    label: '^View Premium$'
  },
  // P1257
  {
    row: 'P1257',
    title: '"Sidekick needs cloud AI" alert',
    kind: 'text',
    states: ['cohost-consent'],
    role: 'status',
    label: '^Sidekick needs cloud AI$'
  },
  {
    row: 'P1257',
    title: '"Allow cloud AI…" button',
    kind: 'control',
    states: ['cohost-consent'],
    id: 'cohost-allow-cloud-ai',
    role: 'button',
    label: '^Allow cloud AI…$'
  },
  // P1258
  {
    row: 'P1258',
    title: 'Nudge "Turn on" button',
    kind: 'control',
    states: ['cohost-nudge'],
    id: 'StreamManager::cohost-nudge-turn-on',
    role: 'button',
    label: '^Turn on$'
  },
  {
    row: 'P1258',
    title: 'Nudge "Dismiss" button',
    kind: 'control',
    states: ['cohost-nudge'],
    id: 'StreamManager::cohost-nudge-dismiss',
    role: 'button',
    label: '^Dismiss$'
  },
  // P1260 (P1259 status pill, P1261 list focus/a11y, P1262 From-notes icon a11y,
  // and P1268 keycap chip are honestly left unticked as #2647-owned gaps in
  // cohost.rs / cohost_list.rs and documented in parity-audit-2026-11-28.md)
  {
    row: 'P1260',
    title: 'Trend alert warning ("Chat says: no audio · 3 viewers")',
    kind: 'text',
    states: ['cohost-triage-question'],
    role: 'status',
    label: 'no audio'
  },
  // P1263-P1266
  {
    row: 'P1263',
    title: 'Question action "Reply" (R)',
    kind: 'control',
    states: ['cohost-triage-question'],
    id: 'cohost-reply',
    role: 'button',
    label: '^Reply$'
  },
  {
    row: 'P1264',
    title: 'Question action "Show on stream" (H)',
    kind: 'control',
    states: ['cohost-triage-question'],
    id: 'cohost-show-on-stream',
    role: 'button',
    label: '^Show on stream$'
  },
  {
    row: 'P1265',
    title: 'Question action "Answered" (A)',
    kind: 'control',
    states: ['cohost-triage-question'],
    id: 'cohost-answered',
    role: 'button',
    label: '^Answered$'
  },
  {
    row: 'P1266',
    title: 'Question action "Dismiss" (Backspace)',
    kind: 'control',
    states: ['cohost-triage-question'],
    id: 'cohost-dismiss',
    role: 'button',
    label: '^Dismiss$'
  },
  // P1267 (P1268 Remove from chat keycap bug in cohost_list.rs:759 stays unticked)
  {
    row: 'P1267',
    title: 'Flag action "Jump to message" (Enter)',
    kind: 'control',
    states: ['cohost-triage-flag'],
    id: 'cohost-jump',
    role: 'button',
    label: '^Jump to message$'
  },
  // P1269-P1270
  {
    row: 'P1269',
    title: '"Draft a recap" button',
    kind: 'control',
    states: ['cohost-recap-draft'],
    id: 'cohost-draft-recap',
    role: 'button',
    label: '^Draft a recap$'
  },
  {
    row: 'P1270',
    title: 'Recap alert "Recap"',
    kind: 'text',
    states: ['cohost-recap-card'],
    role: 'status',
    label: '^Recap$'
  },
  {
    row: 'P1270',
    title: 'Recap card "Edit in chat box" button',
    kind: 'control',
    states: ['cohost-recap-card'],
    id: 'cohost-recap-post',
    role: 'button',
    label: '^Edit in chat box$'
  },
  {
    row: 'P1270',
    title: 'Recap card "Dismiss" button',
    kind: 'control',
    states: ['cohost-recap-card'],
    id: 'cohost-recap-dismiss',
    role: 'button',
    label: '^Dismiss$'
  },
  // P1271
  {
    row: 'P1271',
    title: 'Answered-on-air "Restore" button',
    kind: 'control',
    states: ['cohost-cards'],
    role: 'button',
    label: '^Restore$'
  },
  {
    row: 'P1271',
    title: 'Answered-on-air "1 more answered on air" toggle',
    kind: 'control',
    states: ['cohost-cards'],
    id: 'answered-more',
    role: 'button',
    label: '^1 more answered on air$'
  },
  // P1272
  {
    row: 'P1272',
    title: 'Promises "Done" button',
    kind: 'control',
    states: ['cohost-cards'],
    id: 'promise-p1-done',
    role: 'button',
    label: '^Done$'
  },
  {
    row: 'P1272',
    title: 'Promises "Dismiss" button',
    kind: 'control',
    states: ['cohost-cards'],
    id: 'promise-p1-dismiss',
    role: 'button',
    label: '^Dismiss$'
  },
  // P1273
  {
    row: 'P1273',
    title: '"Say hi" list "Greeted" button',
    kind: 'control',
    states: ['cohost-cards'],
    id: 'say-hi-twitch:alice-greeted',
    role: 'button',
    label: '^Greeted$'
  },
  // P1274
  {
    row: 'P1274',
    title: '"Welcome back" arrival badge "Regular · 8"',
    kind: 'text',
    states: ['cohost-cards'],
    role: 'label',
    label: '^Regular'
  },
  {
    row: 'P1274',
    title: '"Welcome back" "Wave" button',
    kind: 'control',
    states: ['cohost-cards'],
    id: 'welcome-back-person-mika-wave',
    role: 'button',
    label: '^Wave$'
  },
  // P1275
  {
    row: 'P1275',
    title: 'Avatar identity name ("Grum")',
    kind: 'text',
    states: ['cohost-avatar-alive'],
    id: 'buddy-identity-name',
    label: '^Grum$'
  },
  {
    row: 'P1275',
    title: 'Avatar live bubble text',
    kind: 'text',
    states: ['cohost-avatar-alive'],
    id: 'buddy-bubble-text',
    label: 'Welcome to the stream!'
  },
  // P1276
  {
    row: 'P1276',
    title: 'Off-outputs alert ("Grum isn\'t on stream.")',
    kind: 'text',
    states: ['cohost-avatar-alive'],
    role: 'status',
    label: "Grum isn't on stream\\."
  },
  {
    row: 'P1276',
    title: 'Off-outputs "Show on stream" button',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    id: 'buddy-off-outputs-show',
    role: 'button',
    label: '^Show on stream$'
  },
  {
    row: 'P1276',
    title: 'Off-outputs "Use Suggest" button',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    id: 'buddy-off-outputs-suggest',
    role: 'button',
    label: '^Use Suggest$'
  },
  // P1277
  {
    row: 'P1277',
    title: '"Say something as Grum" input',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    role: 'text-input',
    label: '^Say something as Grum$'
  },
  // P1278
  {
    row: 'P1278',
    title: '"React on stream" enabled chip ("Wave")',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    role: 'button',
    label: '^Wave$'
  },
  {
    row: 'P1278',
    title: '"React on stream" disabled chip (missing from Alive pack)',
    kind: 'text',
    states: ['cohost-avatar-alive'],
    role: 'button',
    label: '^Surprised$',
    disabled: true,
    description: 'no [Ss]urprised'
  },
  {
    row: 'P1278',
    title: '"React on stream" disabled chip (Still avatar)',
    kind: 'text',
    states: ['cohost-avatar-still'],
    role: 'button',
    label: '^Wave$',
    disabled: true,
    description: 'Alive'
  },
  // P1279
  {
    row: 'P1279',
    title: '"Grum on stream" switch',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    id: 'buddy-show-on-stream',
    role: 'switch',
    label: '^Grum on stream$'
  },
  // P1280
  {
    row: 'P1280',
    title: 'Listen prompt alert ("Sidekick can hear you while you\'re live")',
    kind: 'text',
    states: ['cohost-avatar-alive'],
    role: 'status',
    label: "Sidekick can hear you while you're live"
  },
  {
    row: 'P1280',
    title: 'Listen prompt "Turn on" button',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    id: 'cohost-listen-turn-on',
    role: 'button',
    label: '^Turn on$'
  },
  {
    row: 'P1280',
    title: 'Listen prompt "Not now" button',
    kind: 'control',
    states: ['cohost-avatar-alive'],
    id: 'cohost-listen-not-now',
    role: 'button',
    label: '^Not now$'
  }
]
