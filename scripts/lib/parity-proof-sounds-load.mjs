// Windows parity proof for the Sounds page's load states (docs/gpui/parity.md P1318): "Loading sounds…" while the
// page's first read is held, and "Couldn't load sounds" with "Retry" once three reads fail. Only the first read shows
// them (a read again keeps the board on screen), so the backend proxy answers `sounds.list` from launch
// (`LAUNCH.initOverrides`), one way per run:
//
//   VIDEORC_PROOF_SOUNDS_LOAD=held VIDEORC_CAPTION_CONTRACT_TEST=1 node scripts/parity-proof.mjs --mitm \
//     --build target/debug --area sounds-loading --scenarios scripts/lib/parity-proof-sounds-load.mjs \
//     --rows scripts/lib/parity-proof-sounds-load.mjs --out <records dir>
//   VIDEORC_PROOF_SOUNDS_LOAD=fail … --area sounds-failed …
//
// Silent: nothing is played. Retry is pressed once the failure override is cleared, and reads the real board.

const MODE = process.env.VIDEORC_PROOF_SOUNDS_LOAD === 'fail' ? 'fail' : 'held'
const SOUNDS = { tab: 'sounds' }

export const LAUNCH = {
  initOverrides: {
    'sounds.list':
      MODE === 'fail'
        ? { ok: false, error: { code: 'io', message: 'Proof failure.' } }
        : // The longest the proxy holds a request (MAX_DELAY_MS): the proof's looks fit inside it.
          { delayMs: 120000 }
  }
}

const HELD = [
  {
    id: 'sounds-loading',
    open: SOUNDS,
    steps: [{ check: { has: ['Loading sounds…'], timeoutMs: 6000 } }],
    close: []
  }
]

const FAILED = [
  {
    id: 'sounds-failed',
    open: SOUNDS,
    // Three reads, 3 s and 6 s apart.
    steps: [{ check: { has: ["Couldn't load sounds", 'Retry'], timeoutMs: 30000 } }],
    close: []
  },
  // Retry reads again: with the override gone, the board.
  {
    id: 'sounds-retried',
    open: SOUNDS,
    steps: [
      { mitmClear: true, wait: 100 },
      { click: { name: 'Retry', role: 'button' }, opt: true, wait: 1500 },
      { check: { has: ['Actions for Ding'], timeoutMs: 20000 } }
    ],
    close: []
  }
]

export const SCENARIOS = MODE === 'fail' ? FAILED : HELD

export const PRIVATE_STATES = Object.freeze([])

export const ROWS =
  MODE === 'fail'
    ? [
        {
          row: 'P1318',
          title: '"Couldn\'t load sounds"',
          kind: 'text',
          states: ['sounds-failed'],
          label: "^Couldn't load sounds$"
        },
        {
          row: 'P1318',
          title: 'Its Retry',
          kind: 'control',
          states: ['sounds-failed'],
          label: '^Retry$',
          role: 'button'
        },
        {
          row: 'P1318',
          title: 'Retry reads the board',
          kind: 'control',
          states: ['sounds-retried'],
          label: '^Actions for Ding$',
          role: 'button'
        }
      ]
    : [
        {
          row: 'P1318',
          title: '"Loading sounds…"',
          kind: 'text',
          states: ['sounds-loading'],
          label: '^Loading sounds…$'
        }
      ]
