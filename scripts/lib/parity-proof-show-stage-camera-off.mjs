// Windows parity proof for the camera-off avatar (docs/gpui/parity.md P400): a tile whose camera is off shows a circle
// with the name's first letter, and says "Camera off" to a screen reader.
//
//   node scripts/parity-proof.mjs --build target/debug --area show-stage-camera-off \
//     --scenarios scripts/lib/parity-proof-show-stage-camera-off.mjs \
//     --rows scripts/lib/parity-proof-show-stage-camera-off.mjs --out <records dir>
//
// Fake data only: the debug `gallery-seed-show-stage kind=host-camera-off` opens a room in the app (no LiveKit, no
// cloud), with the host's camera off. Nothing is pressed. The seed is cleared after. Silent.

const STUDIO = { tab: 'studio' }
const SEED = { cmd: ['gallery-seed-show-stage', { kind: 'host-camera-off' }], wait: 2500 }
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }

export const SCENARIOS = [
  {
    // P400: the host's tile on the Show stage, camera off.
    id: 'stage-camera-off',
    open: STUDIO,
    steps: [SEED, { check: { has: ['Camera off'] } }],
    close: [UNSEED],
    finally: [UNSEED]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P400',
    title: 'Camera-off avatar ("Camera off" for screen readers)',
    kind: 'text',
    states: ['stage-camera-off'],
    label: '^Camera off$'
  }
]
