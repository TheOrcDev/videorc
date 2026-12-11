// Windows parity proof for the Captions reader window (docs/gpui/parity.md P646-P650): its header with the status dot
// and Keep on top, the line it shows while there is nothing to read, the feed (the newest line larger), and the feed
// at the top with large text when the caption settings say so.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area captions-reader \
//     --scenarios scripts/lib/parity-proof-captions-reader.mjs \
//     --rows scripts/lib/parity-proof-captions-reader.mjs
//
// Fake data only. The window is opened and closed by the debug `captions-window-open` and `captions-window-close`. The
// captions are pushed `captions.status` and `captions.update` events (`--mitm`), cleared after; nothing listens to the
// microphone and no caption service is called. The position and size are written with `studio-capture-configure` and
// put back to bottom and medium. Keep on top is never pressed.

const STUDIO = { tab: 'studio' }
const OPEN = [
  { cmd: ['captions-window-open'], wait: 800 },
  {
    cmd: ['captions-window-set-bounds', { x: 160, y: 140, width: 640, height: 420 }],
    optional: true,
    wait: 400
  }
]
const CLOSE = { cmd: ['captions-window-close'], optional: true, wait: 400 }
const status = (fields) => ({ event: 'captions.status', payload: fields, wait: 600 })
const line = (seq, text, kind = 'final') => ({
  event: 'captions.update',
  payload: { sessionClientId: 'proof-reader', seq, kind, text },
  wait: 400
})
const LINES = [
  status({ state: 'listening', desiredEnabled: true }),
  line(1, 'Welcome back to the stream.'),
  line(2, 'Today we are looking at the new captions reader.'),
  line(3, 'The newest line is the large one.')
]
const IDLE = [status({ state: 'idle' }), { event: 'captions.cleared', payload: {}, wait: 400 }]
const look = (position, textSize) => ({
  cmd: ['studio-capture-configure', { config: { captions: { position, textSize } } }],
  wait: 700
})

export const SCENARIOS = [
  // P646-P648: the window with captions off (its line says so).
  { id: 'cr-off', open: STUDIO, window: 'captions', steps: OPEN, close: [], finally: [CLOSE] },
  // P649: three lines, the newest larger.
  {
    id: 'cr-lines',
    open: STUDIO,
    window: 'captions',
    steps: [...OPEN, ...LINES],
    close: [],
    finally: [...IDLE, CLOSE]
  },
  // P650: the feed at the top, in large text.
  {
    id: 'cr-top-large',
    open: STUDIO,
    window: 'captions',
    steps: [look('top', 'l'), ...OPEN, ...LINES],
    close: [],
    finally: [...IDLE, CLOSE, look('bottom', 'm')]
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

const OFF = ['cr-off']

export const ROWS = [
  text('P646', 'Header "Captions reader"', OFF, '^Captions reader$', 'heading'),
  text('P646', 'Its status dot', OFF, '^Off$', 'label'),
  control('P647', '"Keep on top"', OFF, '^Keep on top', 'button'),
  text('P648', 'The line while captions are off', OFF, '[Cc]aptions', 'status'),
  text('P649', 'An earlier line', ['cr-lines'], '^Welcome back to the stream\\.$'),
  text('P649', 'The newest line', ['cr-lines'], '^The newest line is the large one\\.$'),
  text(
    'P650',
    'At the top, in large text',
    ['cr-top-large'],
    '^The newest line is the large one\\.$'
  )
]
