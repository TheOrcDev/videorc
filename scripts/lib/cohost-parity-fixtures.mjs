// Shared synthetic fixtures for Co-host parity smoke (`scripts/smoke-cohost-parity.mjs`).
// Zero cloud AI spend.

const nowIso = () => new Date().toISOString()

export const BASE_CHAT_FIXTURE = (sessionId = 'cohost-session-1') => ({
  sessionId,
  updatedAt: nowIso(),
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
      publishedAt: nowIso(),
      receivedAt: nowIso()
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
      publishedAt: nowIso(),
      receivedAt: nowIso()
    }
  ]
})

export const ALIVE_PERSONA_FIXTURE = {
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

export const STILL_PERSONA_FIXTURE = {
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

export const LIVE_SETTINGS_FIXTURE = (overrides = {}) => ({
  enabled: true,
  sensitivity: 'balanced',
  listen: true,
  persona: ALIVE_PERSONA_FIXTURE,
  autoChat: {
    talk: 'bubble',
    mode: 'off',
    answers: { enabled: true, cooldownSeconds: 20 },
    banter: { enabled: false, cooldownSeconds: 240 },
    greetings: { enabled: true, ai: true, templates: [], welcomes: {} }
  },
  ...overrides
})

export const BASE_STATE_FIXTURE = (overrides = {}) => ({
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
