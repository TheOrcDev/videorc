// Parity proof scenarios and rows for On-air Chat in Studio (P188-P199).
// Uses the debug-only allowlisted `studio-chat-seed` smoke command with fake data.

const SESSION_ID = 'smoke-live-chat-1'

const CONNECTED_PROVIDER = {
  id: 'yt-1',
  platform: 'youtube',
  targetId: 'yt-1',
  state: 'connected',
  read: 'ready',
  write: 'ready',
  message: ''
}

const FAILED_PROVIDER = {
  id: 'yt-1',
  platform: 'youtube',
  targetId: 'yt-1',
  state: 'failed',
  read: 'failed',
  write: 'unavailable',
  message: 'YouTube chat disconnected. Reconnect in Destinations.'
}

function makeMessage(index, overrides = {}) {
  const sec = String(index).padStart(2, '0')
  return {
    id: `smoke-msg-${index}`,
    providerMessageId: `p-${index}`,
    platform: index % 2 === 0 ? 'twitch' : 'youtube',
    sessionId: SESSION_ID,
    authorName: `Viewer ${index}`,
    messageText: `Test message ${index} in studio chat.`,
    eventType: 'message',
    publishedAt: `2026-11-29T12:00:${sec}Z`,
    receivedAt: `2026-11-29T12:00:${sec}Z`,
    ...overrides
  }
}

const LIVE_MESSAGES = [
  makeMessage(1, {
    id: 'smoke-msg-1',
    platform: 'youtube',
    authorName: 'Linus',
    messageText: 'First row at the top of the list.'
  }),
  makeMessage(2, {
    id: 'smoke-msg-2',
    platform: 'twitch',
    authorName: 'Grace',
    messageText: 'Second row for arrow navigation.'
  }),
  makeMessage(3),
  makeMessage(4),
  makeMessage(5),
  makeMessage(6),
  makeMessage(7),
  makeMessage(8),
  makeMessage(9),
  makeMessage(10, {
    id: 'smoke-msg-paid',
    platform: 'youtube',
    authorName: 'Mia',
    messageText: 'Love the new layout!',
    eventType: 'paid',
    amountText: '$5.00',
    arrival: {
      streams: 10,
      regular: true,
      inARow: 3,
      milestone: { kind: 'streams', value: 10 },
      platforms: ['youtube', 'twitch'],
      since: '2026-03'
    }
  }),
  makeMessage(11, {
    id: 'smoke-msg-live',
    platform: 'youtube',
    authorName: 'Ada',
    messageText: 'Ship it!'
  }),
  makeMessage(12, {
    id: 'smoke-msg-failed',
    platform: 'twitch',
    authorName: 'Alan',
    messageText: 'Can you show this on stream?'
  })
]

const DELTA_MESSAGE = makeMessage(13, {
  id: 'smoke-msg-13',
  platform: 'youtube',
  authorName: 'Katherine',
  messageText: 'New message while reading back!'
})

const clearChat = [
  { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
  { cmd: ['studio-chat-seed', { clear: true }] }
]

export const SCENARIOS = [
  {
    id: 'studio-chat-no-chat',
    steps: [
      { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
      {
        cmd: [
          'studio-chat-seed',
          {
            onAir: true,
            snapshot: { sessionId: SESSION_ID, providers: [], messages: [] }
          }
        ]
      }
    ],
    finally: clearChat
  },
  {
    id: 'studio-chat-connected-empty',
    steps: [
      { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
      {
        cmd: [
          'studio-chat-seed',
          {
            onAir: true,
            snapshot: { sessionId: SESSION_ID, providers: [CONNECTED_PROVIDER], messages: [] }
          }
        ]
      }
    ],
    finally: clearChat
  },
  {
    id: 'studio-chat-notice-empty',
    steps: [
      { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
      {
        cmd: [
          'studio-chat-seed',
          {
            onAir: true,
            snapshot: { sessionId: SESSION_ID, providers: [FAILED_PROVIDER], messages: [] }
          }
        ]
      }
    ],
    finally: clearChat
  },
  {
    id: 'studio-chat-live-rows',
    steps: [
      { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
      {
        cmd: [
          'studio-chat-seed',
          {
            onAir: true,
            snapshot: {
              sessionId: SESSION_ID,
              providers: [CONNECTED_PROVIDER],
              messages: LIVE_MESSAGES
            },
            highlight: {
              state: {
                sessionId: SESSION_ID,
                messageId: 'smoke-msg-live',
                generation: 1,
                phase: 'live'
              },
              failure: {
                messageId: 'smoke-msg-failed',
                reason: "The comment didn't reach the stream."
              }
            }
          }
        ]
      }
    ],
    finally: clearChat
  },
  {
    id: 'studio-chat-jump-and-keys',
    preserveClipboard: true,
    steps: [
      { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
      {
        cmd: [
          'studio-chat-seed',
          {
            onAir: true,
            snapshot: {
              sessionId: SESSION_ID,
              providers: [CONNECTED_PROVIDER],
              messages: LIVE_MESSAGES
            }
          }
        ]
      },
      { cmd: ['ui-focus', { label: 'Chat messages' }] },
      { key: 'Home', wait: 350 },
      { key: 'ArrowDown', wait: 350 },
      { key: 'c', wait: 350 },
      { cmd: ['studio-chat-seed', { message: DELTA_MESSAGE }] }
    ],
    finally: clearChat
  },
  {
    id: 'studio-chat-hidden-toast',
    steps: [
      { cmd: ['studio-put-setting', { key: 'studioChat', value: true }] },
      {
        cmd: [
          'studio-chat-seed',
          {
            onAir: true,
            snapshot: { sessionId: SESSION_ID, providers: [CONNECTED_PROVIDER], messages: [] }
          }
        ]
      },
      { click: { name: 'Hide chat in Studio' } }
    ],
    finally: clearChat
  }
]

export const ROWS = [
  {
    row: 'P188',
    title: 'Section visibility (on air with setting on)',
    kind: 'control',
    states: ['studio-chat-live-rows'],
    label: '^Chat messages$',
    role: 'list'
  },
  {
    row: 'P189',
    title: '"Open Stream Manager" (Shift+Cmd+J tooltip)',
    kind: 'control',
    states: ['studio-chat-live-rows'],
    label: '^Open Stream Manager$',
    role: 'button'
  },
  {
    row: 'P190',
    title: '"Hide chat in Studio" button',
    kind: 'control',
    states: ['studio-chat-live-rows'],
    label: '^Hide chat in Studio$',
    role: 'button'
  },
  {
    row: 'P190',
    title: '"Chat hidden in Studio" toast uses polite status live region',
    kind: 'text',
    states: ['studio-chat-hidden-toast'],
    id: 'studio-chat-hidden',
    label: '^$',
    role: 'status'
  },
  {
    row: 'P190',
    title: '"Chat hidden in Studio" toast',
    kind: 'text',
    states: ['studio-chat-hidden-toast'],
    label: '^Chat hidden in Studio$',
    role: null
  },
  {
    row: 'P190',
    title: '"Chat hidden in Studio" toast "Undo" action',
    kind: 'text',
    states: ['studio-chat-hidden-toast'],
    label: '^Undo$',
    role: 'button'
  },
  {
    row: 'P191',
    title: 'Destination notice line',
    kind: 'text',
    states: ['studio-chat-notice-empty'],
    label: '^YouTube chat disconnected\\. Reconnect in Destinations\\.$',
    role: null
  },
  {
    row: 'P192',
    title: 'No-chat text',
    kind: 'text',
    states: ['studio-chat-no-chat'],
    label: '^No destination on this livestream has chat\\.$',
    role: null
  },
  {
    row: 'P192',
    title: 'Connected empty text',
    kind: 'text',
    states: ['studio-chat-connected-empty'],
    label: '^Chat is connected\\. New messages appear here\\.$',
    role: null
  },
  {
    row: 'P192',
    title: 'Empty with notice text',
    kind: 'text',
    states: ['studio-chat-notice-empty'],
    label: '^No messages yet\\.$',
    role: null
  },
  {
    row: 'P193',
    title: '"Chat messages" list',
    kind: 'control',
    states: ['studio-chat-live-rows'],
    label: '^Chat messages$',
    role: 'list'
  },
  {
    row: 'P194',
    title: 'Jump chip (resume following, unread count)',
    kind: 'control',
    states: ['studio-chat-jump-and-keys'],
    label: '^Chat paused: 1 new\\. Jump to the newest$',
    role: 'button'
  },
  {
    row: 'P195',
    title: 'Row click (message on stream button)',
    kind: 'text',
    states: ['studio-chat-live-rows'],
    label: '^Ada on YouTube: Ship it!$',
    role: 'button'
  },
  {
    row: 'P196',
    title: 'Keys Up/Down/Home/End (scrolls to top row)',
    kind: 'text',
    states: ['studio-chat-jump-and-keys'],
    label: '^Linus on YouTube: First row at the top of the list\\.$',
    role: 'button'
  },
  {
    row: 'P197',
    title: 'Key C (copies active row)',
    kind: 'text',
    states: ['studio-chat-jump-and-keys'],
    label: '^Grace on Twitch: Second row for arrow navigation\\.$',
    role: 'button'
  },
  {
    row: 'P198',
    title: 'Row parts: amount badge',
    kind: 'text',
    states: ['studio-chat-live-rows'],
    label: '^\\$5\\.00$',
    role: null
  },
  {
    row: 'P198',
    title: 'Row parts: arrival chip',
    kind: 'text',
    states: ['studio-chat-live-rows'],
    label: '^10th stream$',
    role: null
  },
  {
    row: 'P198',
    title: 'Row parts: highlight status chip',
    kind: 'text',
    states: ['studio-chat-live-rows'],
    label: '^On stream$',
    role: null
  },
  {
    row: 'P199',
    title: 'Highlight failure reason under row',
    kind: 'text',
    states: ['studio-chat-live-rows'],
    label: "^The comment didn't reach the stream\\.$",
    role: null
  }
]
