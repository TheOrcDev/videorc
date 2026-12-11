// Windows parity proof for the Studio's Quick settings rows (docs/gpui/parity.md P252, P255, P256): the camera's
// "Background" row (its picture and value; it opens the background popover), the "Captions" row and the "Chat" door
// row with Stream Manager's key.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area quick-settings \
//     --scenarios scripts/lib/parity-proof-quick-settings.mjs \
//     --rows scripts/lib/parity-proof-quick-settings.mjs
//
// Fake data only: the debug `studio-room-fixture-devices` camera, chosen with `studio-capture-configure` and put back
// to no camera after. The Background row is pressed only to open its popover, closed with Escape; no background is
// picked. The "n new" Chat row is a pushed live session (`recording.status` streaming) with a pushed `liveChat.snapshot`
// of two fake messages, both cleared after; nothing streams. Captions and Chat are never pressed, and the Studio's keys (digits press sounds, Space records) are never
// typed: the walk is Tab only.

const STUDIO = { tab: 'studio' }
const ESC = { key: 'Escape', wait: 300 }
const camera = (on) => ({
  cmd: [
    'studio-capture-configure',
    {
      config: {
        sources: {
          cameraId: on ? 'parity-camera' : null,
          cameraName: on ? 'Parity camera' : null,
          cameraOff: !on,
          wantedCameraId: null,
          wantedCameraName: null
        }
      }
    }
  ],
  wait: 800
})
const SEED = [{ cmd: ['studio-room-fixture-devices', {}], wait: 400 }, camera(true)]
const CLEAR = [ESC, ESC, camera(false)]

const SESSION = 'qs-proof-live'
const LIVE = {
  event: 'recording.status',
  payload: {
    state: 'streaming',
    sessionId: SESSION,
    streamUrl: 'rtmp://127.0.0.1/live/proof',
    startedAt: '2026-12-11T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
const message = (n) => ({
  id: `${SESSION}:youtube:yt-1:m${n}`,
  providerMessageId: `m${n}`,
  platform: 'youtube',
  targetId: 'yt-1',
  sessionId: SESSION,
  authorName: `Viewer ${n}`,
  publishedAt: `2026-12-11T10:00:0${n}.000Z`,
  receivedAt: `2026-12-11T10:00:0${n}.000Z`,
  messageText: `Proof message ${n}`,
  eventType: 'message'
})
const CHAT = {
  event: 'liveChat.snapshot',
  payload: {
    sessionId: SESSION,
    providers: [
      {
        id: 'youtube:main',
        platform: 'youtube',
        targetId: 'yt-1',
        state: 'connected',
        read: 'ok',
        write: 'ok'
      }
    ],
    messages: [message(1), message(2)],
    updatedAt: '2026-12-11T10:00:03Z'
  },
  wait: 1200
}
const CHAT_CLEARED = { event: 'liveChat.cleared', payload: {}, wait: 600 }

export const SCENARIOS = [
  // P252, P255, P256: the rows with a camera chosen.
  { id: 'qs-rows', open: STUDIO, steps: SEED, close: [], finally: CLEAR },
  // P252: the Background row opens the background popover.
  {
    id: 'qs-background',
    open: STUDIO,
    steps: [
      ...SEED,
      { click: { id: 'quick-settings-background-trigger', role: 'button' }, wait: 700 },
      { check: { has: ['What viewers see'], timeoutMs: 4000 } }
    ],
    close: [ESC],
    finally: CLEAR
  },
  // P256: live, with chat the streamer hasn't seen: the Chat row counts it.
  {
    id: 'qs-chat-new',
    open: STUDIO,
    steps: [...SEED, LIVE, CHAT],
    close: [],
    finally: [CHAT_CLEARED, IDLE, ...CLEAR]
  }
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

const ROWS_S = ['qs-rows']

export const ROWS = [
  control('P252', 'The "Background" row', ROWS_S, '^Background, ', 'button'),
  text('P252', 'The popover it opens', ['qs-background'], '^What viewers see$'),
  control('P255', 'The "Captions" row', ROWS_S, '^Captions', 'button'),
  control(
    'P256',
    'The "Chat" door row',
    ROWS_S,
    '^Chat, Stream Manager · Ctrl\\+Shift\\+J$',
    'button'
  ),
  control('P256', 'The "Chat" row with new chat', ['qs-chat-new'], '^Chat, \\d+ new', 'button')
]
