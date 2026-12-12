// Windows parity proof for the Avatar page's reaction Try (docs/gpui/parity.md P1129): "Try the follow reaction"
// plays the reaction in the page's living preview.
//
//   node scripts/parity-proof.mjs --build target/debug --area avatar-try \
//     --scenarios scripts/lib/parity-proof-avatar-try.mjs --rows scripts/lib/parity-proof-avatar-try.mjs \
//     --out <records dir>
//
// Silent: Try only animates the preview (`AvatarPreview::react`); nothing plays, nothing goes on stream and nothing is
// saved. Profile only (Greetings plays sounds and is never opened), and the preview's own Test is never pressed. The
// preview names no pose in the tree, so the shots are the proof: `before` (resting) and `after` (the follow reaction,
// Wave by default, a quarter second in), taken in each look.

const AVATAR = { tab: 'avatar' }

export const SCENARIOS = [
  {
    id: 'av-try',
    open: AVATAR,
    steps: [
      // The bottom of Profile: Reactions, with the preview's lower half above it.
      { scroll: { dy: 6000 }, wait: 2500 },
      { shot: 'before', wait: 100 },
      { click: { name: 'Try the follow reaction', role: 'button' }, wait: 250 },
      { shot: 'after', wait: 100 }
    ],
    close: [],
    finally: [{ scroll: { dy: -6000 }, wait: 300 }]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P1129',
    title: '"Try the follow reaction"',
    kind: 'control',
    states: ['av-try'],
    label: '^Try the follow reaction$',
    role: 'button'
  }
]
