// Windows parity proof for the Sidekick pane's avatar identity (docs/gpui/parity.md P1275): the avatar's name and its
// current line in the Stream Manager's Sidekick pane.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area cohost-bubble \
//     --scenarios scripts/lib/parity-proof-cohost-bubble.mjs \
//     --rows scripts/lib/parity-proof-cohost-bubble.mjs --out <records dir>
//
// The state is `parity-proof-cohost.mjs`'s `cohost-avatar-alive` (the debug `studio-cohost-parity-seed`). There the
// seeded bubble is gone by the time the tree is read: the backend's own `cohost.buddy.state` (no bubble) lands after the
// seed. Here the backend proxy (`--mitm`) pushes the same bubble last, so the line is the one on screen when the tree
// is read. Nothing is said, nothing plays and nothing goes live.

import { ROWS as COHOST_ROWS, SCENARIOS as COHOST_SCENARIOS } from './parity-proof-cohost.mjs'

const BASE = COHOST_SCENARIOS.find((scenario) => scenario.id === 'cohost-avatar-alive')
if (!BASE) throw new Error('parity-proof-cohost.mjs has no cohost-avatar-alive state')

const inTenMinutes = () => new Date(Date.now() + 10 * 60_000).toISOString()

export const SCENARIOS = [
  {
    ...BASE,
    id: 'cohost-bubble',
    steps: [
      ...BASE.steps,
      {
        event: 'cohost.buddy.state',
        payload: {
          personaId: 'persona-grum',
          state: 'talk',
          bubble: { text: 'Welcome to the stream!', until: inTenMinutes() }
        },
        wait: 600
      }
    ]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = COHOST_ROWS.filter((row) => row.row === 'P1275').map((row) => ({
  ...row,
  states: ['cohost-bubble']
}))
