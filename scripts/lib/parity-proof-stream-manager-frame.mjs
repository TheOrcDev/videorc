// Windows parity proof of the Stream Manager window's size (docs/gpui/parity.md P941): it opens at 1120 × 720 and is
// never narrower than 320.
//
//   node scripts/parity-proof.mjs --build target/debug --area stream-manager-frame \
//     --scenarios scripts/lib/parity-proof-stream-manager-frame.mjs \
//     --rows scripts/lib/parity-proof-stream-manager-frame.mjs --out <records dir>
//
// Proof runs neither restore nor save the window's frame (`persistence_enabled`), so each open is a first open; the
// once-only move of an old 420 × 640 frame is `stream_manager::frame::migrate`'s unit tests. The window is opened,
// sized and closed by the driver; nothing is pressed. Silent.

const STUDIO = { tab: 'studio' }
const OPEN = { cmd: ['comments-window-open'], wait: 1200 }
const CLOSE = { cmd: ['comments-window-close'], optional: true, wait: 500 }
// Within a pixel: the frame is read back in logical pixels from the display's scaled ones.
const ABOUT = (px) => ({ min: px - 1, max: px + 1 })
const STATE = (fields) => ({ check: { cmd: ['comments-window-state', {}], fields } })

export const SCENARIOS = [
  {
    // P941: a first open is 1120 × 720.
    id: 'smf-default',
    open: STUDIO,
    window: 'stream-manager',
    steps: [CLOSE, OPEN, STATE({ open: true, bounds: { width: ABOUT(1120), height: ABOUT(720) } })],
    close: [CLOSE],
    finally: [CLOSE]
  },
  {
    // P941: asked for 200 wide, it stays 320 (and 360 high).
    id: 'smf-min-width',
    open: STUDIO,
    window: 'stream-manager',
    steps: [
      CLOSE,
      OPEN,
      {
        cmd: ['comments-window-set-bounds', { x: 120, y: 120, width: 200, height: 200 }],
        wait: 900
      },
      STATE({ bounds: { width: ABOUT(320), height: ABOUT(360) } })
    ],
    close: [CLOSE],
    finally: [CLOSE]
  }
]

export const ROWS = [
  {
    row: 'P941',
    title: 'The window at its first open (1120 × 720, checked by the state)',
    kind: 'text',
    states: ['smf-default'],
    label: '^Stream Manager$'
  },
  {
    row: 'P941',
    title: 'The window at its narrowest (320 wide, checked by the state)',
    kind: 'text',
    states: ['smf-min-width'],
    label: '^Stream Manager$'
  }
]
