// Windows parity proof of the Scene canvas's tree: the canvas, its 8 resize handles and the footer key hints (P516,
// P518, P534, #2786).
//
// `parity-proof-scene-stage.mjs` selects a stand-in display Windows can't list, so this file selects the fixture
// camera's box instead. The gestures themselves (P516-P528, P536) are `scripts/smoke-scene-stage-parity.mjs`. Nothing
// records, goes live or plays a sound.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area canvas-keys \
//     --scenarios scripts/lib/parity-proof-canvas-keys.mjs --rows scripts/lib/parity-proof-canvas-keys.mjs

const CAMERA_OFF = { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true }
const PRESET = {
  cmd: [
    'studio-scene-layout',
    { patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' } }
  ],
  optional: true
}

export const SCENARIOS = [
  {
    id: 'canvas-camera-selected',
    open: { tab: 'layout' },
    steps: [
      { cmd: ['select-camera-device', { settleMs: 250 }], wait: 400 },
      {
        cmd: [
          'studio-scene-layout',
          { patch: { layoutPreset: 'screen-camera', arrangementMode: 'freeform' } }
        ],
        wait: 500
      },
      { cmd: ['scene-stage-select', { id: 'source:camera' }], wait: 400 },
      {
        check: {
          cmd: ['scene-stage-state'],
          fields: { selected: 'source:camera', freeform: true }
        }
      },
      // Snap on, so the footer says what Alt does (no snap / crop edge).
      { click: { name: 'Snap', role: 'button' }, wait: 300 },
      { check: { cmd: ['scene-stage-state'], fields: { snap: true } } },
      { scroll: { label: 'Scene canvas', dy: 300 }, wait: 300 }
    ],
    close: [{ click: { name: 'Snap', role: 'button' }, opt: true, wait: 250 }, PRESET, CAMERA_OFF],
    finally: [PRESET, CAMERA_OFF]
  }
]

const STATES = ['canvas-camera-selected']
const text = (row, title, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states: STATES,
  label,
  role
})

export const ROWS = [
  text('P516', 'Scene canvas (focusable)', '^Scene canvas$'),
  ...['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'].map((handle) =>
    text('P518', `Resize handle "${handle}"`, `^Resize ${handle}$`)
  ),
  text('P534', 'Footer key hint: nudge', '^nudge$'),
  text(
    'P534',
    'Footer key hint: constrain / aspect / bigger nudge',
    '^constrain / aspect / bigger nudge$'
  ),
  text('P534', 'Footer key hint: Alt "no snap" (a camera box has no crop edge)', '^no snap$'),
  text('P534', 'Footer key hint: cancel', '^cancel$')
]
