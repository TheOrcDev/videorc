// Windows parity proof for the Stream Manager's Sidekick toasts and its auto-reveal (docs/gpui/parity.md P944, P956): a
// new high-priority question while the Sidekick pane is hidden, a promise reminder, a dead-air nudge; and a new card
// bringing the Sidekick pane forward from Chat, with Chat back once the card is answered.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area sm-toasts \
//     --scenarios scripts/lib/parity-proof-sm-toasts.mjs \
//     --rows scripts/lib/parity-proof-sm-toasts.mjs
//
// Each toast comes from a `cohost.state` the backend proxy (`--mitm`) pushes, as Sidekick's engine would during a
// stream. The window is 720 px wide, so Chat shows and the Sidekick pane is hidden (the question toast shows only
// then). The card is a voice command waiting for a yes, and its answer is a pushed state with the command done. Each
// look starts from the debug seed's clear, which forgets the last question toast (one a minute). Nothing
// goes live, and Sidekick never speaks.

const OPEN_SM_NARROW = [
  { cmd: ['comments-window-open'], wait: 350 },
  { cmd: ['comments-window-set-bounds', { x: 100, y: 80, width: 720, height: 700 }], wait: 300 },
  { cmd: ['stream-manager-cards-composer-seed', { clear: true }], wait: 400 }
]
const CLEAR_SM = [
  { cmd: ['stream-manager-cards-composer-seed', { clear: true }], optional: true, wait: 250 }
]
const now = () => new Date().toISOString()
const push = (state) => ({
  event: 'cohost.state',
  payload: { sessionId: 'proof-session', status: 'listening', tickSeq: 1, ...state },
  wait: 300
})

const QUESTION = {
  questions: [
    {
      id: 'proof-q-1',
      text: 'Which GPU does the app use on Windows?',
      priority: 'high',
      askers: ['casey'],
      platforms: ['twitch'],
      messageIds: ['proof-msg-1'],
      suggestedReply: '',
      onTopic: true,
      fromNotes: false,
      firstSeenAt: now(),
      updatedAt: now()
    }
  ]
}
const PROMISE = {
  promiseReminder: {
    promiseId: 'proof-p-1',
    text: 'Show the new overlay after the break',
    at: now()
  }
}
const DEAD_AIR = {
  deadAirNudge: {
    key: 'proof-dead-air-1',
    text: 'Chat has been quiet a while. Ask what they are building?',
    at: now()
  }
}

const toastState = (id, state) => ({
  id,
  window: 'stream-manager',
  steps: [...OPEN_SM_NARROW, push(state)],
  close: [],
  finally: CLEAR_SM,
  // A toast leaves after a few seconds: the tree is read soon after the push.
  settleMs: 300
})

// P956: Sidekick live (the debug seed), then a card pushed while Chat shows. The card shows only in the Sidekick pane,
// and Search chat only in Chat's.
const CARD = 'Show this comment on stream?'
const command = (status, at) => ({
  id: 'proof-cmd-1',
  heard: 'show the comment from casey',
  kind: 'highlight',
  status,
  message: "Show casey's comment?",
  target: {
    messageId: 'proof-msg-1',
    platform: 'twitch',
    authorName: 'casey',
    excerpt: 'hello there'
  },
  at,
  ...(status === 'confirm' ? { expiresAt: new Date(Date.now() + 120_000).toISOString() } : {})
})
const LIVE = {
  cmd: ['stream-manager-cards-composer-seed', { sidekick: { live: true } }],
  wait: 500
}
const revealState = (id, after = []) => ({
  id,
  window: 'stream-manager',
  // A card reveals once per window: each look opens the window afresh.
  steps: [{ cmd: ['comments-window-close'], optional: true, wait: 500 }, ...OPEN_SM_NARROW, LIVE],
  windowSteps: [
    { check: { has: ['Search chat'], timeoutMs: 3000 }, wait: 0 },
    {
      event: 'cohost.state',
      payload: {
        sessionId: 'seed-session-1',
        status: 'listening',
        command: command('confirm', now())
      },
      wait: 300
    },
    { check: { has: [CARD], lacks: ['Search chat'], timeoutMs: 3000 }, wait: 0 },
    ...after
  ],
  close: [],
  finally: CLEAR_SM
})

export const SCENARIOS = [
  toastState('smt-question', QUESTION),
  toastState('smt-promise', PROMISE),
  toastState('smt-dead-air', DEAD_AIR),
  revealState('smr-revealed'),
  revealState('smr-restored', [
    {
      event: 'cohost.state',
      payload: {
        sessionId: 'seed-session-1',
        status: 'listening',
        command: command('done', '2099-01-01T00:00:00.000Z')
      },
      wait: 300
    },
    { check: { has: ['Search chat'], lacks: [CARD], timeoutMs: 10_000 }, wait: 0 }
  ])
]

const text = (title, state, label, row = 'P944') => ({
  row,
  title,
  kind: 'text',
  states: [state],
  label
})

export const ROWS = [
  text(
    'The question toast',
    'smt-question',
    '^Sidekick: casey is asking: Which GPU does the app use on Windows\\? · '
  ),
  text(
    'The promise reminder',
    'smt-promise',
    '^You promised: Show the new overlay after the break$'
  ),
  text(
    'The dead-air nudge',
    'smt-dead-air',
    '^Chat has been quiet a while\\. Ask what they are building\\?$'
  ),
  text(
    'A new card brings Sidekick forward',
    'smr-revealed',
    '^Show this comment on stream\\?$',
    'P956'
  ),
  text('Answered, Chat comes back', 'smr-restored', '^Search chat$', 'P956')
]
