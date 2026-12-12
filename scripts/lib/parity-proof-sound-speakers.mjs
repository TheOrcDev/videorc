// Windows parity proof for the lines that play a sound out loud: the Studio's pad keys 1–9 (P343), the Sounds page's
// row preview (P1310), the row's "How {name} plays" select (P1311) the hold case needs, and the join chime (P396).
//
//   VIDEORC_CAPTION_CONTRACT_TEST=1 pnpm proof:parity --build target/debug --area sound-speakers \
//     --scenarios scripts/lib/parity-proof-sound-speakers.mjs --rows scripts/lib/parity-proof-sound-speakers.mjs
//
// THESE STATES PLAY SOUND. Run them only with the owner's go, after saying what plays. Each press is `firstLook`, so
// it plays once a run rather than once a look, and every sound it starts is stopped by the next step. The pad key and
// the row preview use the starter "Ding" (pad 9, the softest, 0.7 s): a pad key and its second press, a row Play and
// its Stop. The hold case needs a sound longer than the check: "Applause" (pad 2, 5.0 s) set to While held, then key 2
// pressed and held ("Stop all", enabled exactly while a sound plays, turns on) and let go (`release`). The key up
// stops it, so "Stop all" is disabled again within a second; a missed stop leaves it on for the 5 s it runs.

const STUDIO = { tab: 'studio' }
const SOUNDS = { tab: 'sounds' }
const LOWER = { scroll: { dy: 900 }, wait: 300 }
const RESET_SEED = { cmd: ['studio-soundboard-parity-seed', { reset: true }], wait: 400 }
const once = (step) => ({ ...step, firstLook: true })
const RING = ['backend-debug-rpc', { method: 'test.joinChime.ring', params: {}, timeoutMs: 10000 }]
const setMode = (sound, option) => [
  { click: { name: `How ${sound} plays` }, wait: 400 },
  { click: { name: option }, wait: 600 }
]

export const SCENARIOS = [
  // P343, Play once: key 9 plays Ding (the pad reads "Stop Ding"), a second 9 stops it.
  {
    id: 'speaker-key-play',
    open: STUDIO,
    steps: [
      RESET_SEED,
      LOWER,
      once({ key: '9', wait: 150 }),
      once({ check: { has: ['Stop Ding'], timeoutMs: 3000 }, wait: 0 }),
      once({ key: '9', wait: 150 }),
      once({ check: { has: ['Play Ding'], lacks: ['Stop Ding'], timeoutMs: 3000 } })
    ],
    close: [],
    finally: [RESET_SEED]
  },
  // P1310: the row's "Play Ding" previews it ("Stop Ding"), its Stop ends it.
  {
    id: 'speaker-row-preview',
    open: SOUNDS,
    steps: [
      once({ click: { name: 'Play Ding', role: 'button' }, wait: 150 }),
      once({ check: { has: ['Stop Ding'], timeoutMs: 3000 }, wait: 0 }),
      once({ click: { name: 'Stop Ding', role: 'button' }, wait: 150 }),
      once({ check: { has: ['Play Ding'], lacks: ['Stop Ding'], timeoutMs: 3000 } })
    ],
    close: []
  },
  // P1311 + P343, While held: Applause set to While held on its row, then key 2 held and let go on the Studio. The key
  // up stops it: "Stop all" is disabled again within a second of a 5 s sound. The row goes back to Play once.
  {
    id: 'speaker-key-hold',
    open: SOUNDS,
    steps: [
      ...setMode('Applause', 'While held').map(once),
      once({ cmd: ['open-tab', STUDIO], wait: 1500 }),
      once(LOWER),
      // Nothing plays before the key (by id, so a failure here reads apart from the one after it).
      once({ check: { disabled: [{ id: 'soundboard-stop-all' }], timeoutMs: 3000 } }),
      // Key 2 down and held: Applause plays ("Stop all" enabled), then the key up stops it within a second.
      once({ key: '2', wait: 0 }),
      once({ check: { enabled: ['Stop all'], timeoutMs: 3000 } }),
      once({ key: '2', release: true, wait: 0 }),
      once({ check: { disabled: ['Stop all'], timeoutMs: 1000 } }),
      once({ cmd: ['open-tab', SOUNDS], wait: 1500 }),
      ...setMode('Applause', 'Play once').map(once)
    ],
    close: []
  },
  // P396: "Ada wants to join" rings the host's computer once per burst. The backend rings it from its own poll of the
  // room's guests, which a proof can't reach, so the debug-only `test.joinChime.ring` rings it the same way
  // (`join_chime::ring`) and answers whether it played: a ring, a second inside the 2 s burst that stays quiet, and
  // a third after it. Two chimes play. No row: the chime has no node, and the scenario's checks are the proof.
  {
    id: 'speaker-join-chime',
    open: STUDIO,
    steps: [
      once({ check: { cmd: RING, fields: { played: true }, timeoutMs: 0 } }),
      once({ check: { cmd: RING, fields: { played: false }, timeoutMs: 0 }, wait: 2300 }),
      once({ check: { cmd: RING, fields: { played: true }, timeoutMs: 0 }, wait: 1000 })
    ],
    close: []
  }
]

export const PRIVATE_STATES = Object.freeze([])

const control = (row, title, states, label, role) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})

export const ROWS = [
  control(
    'P343',
    'Pad 9 after its key and a second press',
    ['speaker-key-play'],
    '^Play Ding$',
    'button'
  ),
  control(
    'P1310',
    'The row preview after Play and Stop',
    ['speaker-row-preview'],
    '^Play Ding$',
    'button'
  ),
  control(
    'P1311',
    'How Applause plays',
    ['speaker-row-preview', 'speaker-key-hold'],
    '^How Applause plays$',
    'combo-box'
  )
]
