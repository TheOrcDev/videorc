// Windows parity proof for the Studio's Takeover section (docs/gpui/parity.md P270, P271): each takeover is a button by
// its name that covers the output, a second click returns to the scene, and the line under them says what a click does.
//
//   node scripts/parity-proof.mjs --build target/debug --area studio-takeover \
//     --scenarios scripts/lib/parity-proof-studio-takeover.mjs \
//     --rows scripts/lib/parity-proof-studio-takeover.mjs --out <records dir>
//
// The takeovers are the proof profile's two seeded images. Nothing records or goes live, so covering the output only
// changes the Preview; every look ends with the takeover off. Only the mouse is used on the Studio page (no Space, no
// digit keys). Silent: an image takeover has no sound.

const STUDIO = { tab: 'studio' }
const BRB = 'Takeover Be Right Back'
const IDLE_HINT = 'Click a takeover to cover the output. Works while you’re recording or live.'
const ON_HINT = `${BRB} is covering the output. Click it to return.`
const CLICK = { click: { name: BRB, role: 'button' }, wait: 1500 }
// Off again if a look left it on (the hint says which).
const OFF = {
  run: async ({ command, sleep }) => {
    const tree = JSON.stringify(await command('ui-tree', { depth: 64 }))
    if (tree.includes(ON_HINT)) {
      await command('ui-click', { label: BRB, role: 'button', timeoutMs: 4000 })
      await sleep(1500)
    }
  },
  wait: 300
}

export const SCENARIOS = [
  {
    // P270, P271: the takeovers by name, and the idle line.
    id: 'takeover-idle',
    open: STUDIO,
    steps: [OFF, { check: { has: [BRB, 'Takeover Starting Soon', IDLE_HINT] } }],
    close: [],
    finally: [OFF]
  },
  {
    // P270, P271: a click covers the output and the line names it.
    id: 'takeover-on',
    open: STUDIO,
    steps: [OFF, CLICK, { check: { has: [ON_HINT], lacks: [IDLE_HINT] } }],
    close: [OFF],
    finally: [OFF]
  },
  {
    // P270: a second click returns to the scene.
    id: 'takeover-returned',
    open: STUDIO,
    steps: [
      OFF,
      CLICK,
      { check: { has: [ON_HINT] } },
      CLICK,
      { check: { has: [IDLE_HINT], lacks: [ON_HINT] } }
    ],
    close: [],
    finally: [OFF]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P270',
    title: 'Takeover "Be Right Back"',
    kind: 'control',
    states: ['takeover-idle', 'takeover-on'],
    label: '^Takeover Be Right Back$',
    role: 'button'
  },
  {
    row: 'P270',
    title: 'Takeover "Starting Soon"',
    kind: 'control',
    states: ['takeover-idle'],
    label: '^Takeover Starting Soon$',
    role: 'button'
  },
  {
    row: 'P271',
    title: 'Hint line, idle',
    kind: 'text',
    states: ['takeover-idle', 'takeover-returned'],
    label: '^Click a takeover to cover the output\\. Works while you’re recording or live\\.$'
  },
  {
    row: 'P271',
    title: 'Hint line, on air',
    kind: 'text',
    states: ['takeover-on'],
    label: '^Takeover Be Right Back is covering the output\\. Click it to return\\.$'
  }
]
