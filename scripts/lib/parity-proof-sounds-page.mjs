// Windows parity proof for the Sounds page (docs/gpui/parity.md P1307-P1309, P1312-P1317): the page key and header,
// "Import sounds…", the offline alert, a row's volume, key select and actions menu, the Rename dialog, the empty board
// and "Restore starter sounds". The loading and failed reads (P1318) need the page's first read, at launch:
// parity-proof-sounds-load.mjs.
//
//   VIDEORC_CAPTION_CONTRACT_TEST=1 node scripts/parity-proof.mjs --mitm --build target/debug --area sounds-page \
//     --scenarios scripts/lib/parity-proof-sounds-page.mjs --rows scripts/lib/parity-proof-sounds-page.mjs \
//     --out <records dir>
//
// Silent: no row's Play is ever pressed, and nothing here plays (the Studio's digit keys are never typed). The board is
// the proof profile's starter sounds. "Ding" is removed and restored for real (Restore starter sounds), its key set to
// None and back to 9, its volume dragged and its rename opened and cancelled. The empty board is
// the backend proxy's answer to `sounds.list` (`--mitm`); the page reads again when the debug-only offline seed
// (`studio-soundboard-parity-seed` `pageOffline`, the backend stays connected) turns back off, as a reconnect does.
// No file picker opens.

const SOUNDS = { tab: 'sounds' }
const ESC = { key: 'Escape', wait: 400 }
const offline = (on) => ({ cmd: ['studio-soundboard-parity-seed', { pageOffline: on }], wait: 500 })
// The page reads `sounds.list` again (offline, then back).
const RELOAD = [offline(true), offline(false)]
const READY = { check: { has: ['Actions for Ding'], timeoutMs: 20000 } }
const LIST_EMPTY = { mitm: { 'sounds.list': { patch: { sounds: [] } } }, wait: 100 }
// Back to the real board: the override cleared and the page read again.
const BACK = [{ mitmClear: true, wait: 100 }, ...RELOAD, READY]
const actions = (name) => ({ click: { name: `Actions for ${name}` }, wait: 600 })

export const SCENARIOS = [
  // P1307: Ctrl+Shift+S from the Studio opens Sounds.
  {
    id: 'sounds-key',
    open: { tab: 'studio' },
    steps: [{ key: 's', mods: ['cmd', 'shift'], wait: 1200 }, READY],
    close: []
  },
  // P1307, P1308, P1312-P1314: the board.
  { id: 'sounds-board', open: SOUNDS, steps: [READY], close: [] },
  // P1309: offline: the alert, and the import and the rows' controls off.
  {
    id: 'sounds-offline',
    open: SOUNDS,
    steps: [
      READY,
      offline(true),
      { check: { has: ['Videorc is reconnecting. These controls come back in a moment.'] } }
    ],
    close: [offline(false), READY],
    finally: [offline(false)]
  },
  // P1312: Ding's volume dragged to its quiet end and let go (the slider names no value: the shots show its
  // readout, 0.0 dB on the board).
  {
    id: 'sounds-volume',
    open: SOUNDS,
    steps: [
      READY,
      {
        run: async ({ command }) => {
          const { element } = await command('ui-find', { label: 'Ding volume', role: 'slider' })
          const { x, y, width, height } = element.bounds
          const midY = Math.round(y + height / 2)
          await command('ui-drag', {
            fromX: Math.round(x + width / 2),
            fromY: midY,
            toX: Math.round(x + 2),
            toY: midY,
            steps: 12
          })
        },
        wait: 1200
      }
    ],
    close: []
  },
  // P1313: Ding's key set to None, then back to 9.
  {
    id: 'sounds-key-select',
    open: SOUNDS,
    steps: [
      READY,
      { click: { name: 'Ding key', role: 'combo-box' }, wait: 500 },
      { click: { name: 'None', role: 'list-box-option' }, wait: 1200 },
      {
        check: {
          cmd: ['ui-find', { label: 'Ding key', role: 'combo-box' }],
          fields: { element: { value: 'None' } },
          timeoutMs: 6000
        }
      }
    ],
    close: [
      { click: { name: 'Ding key', role: 'combo-box' }, wait: 500 },
      { click: { name: '9', role: 'list-box-option' }, wait: 1200 }
    ],
    finally: []
  },
  // P1314: Ding's actions menu.
  {
    id: 'sounds-actions',
    open: SOUNDS,
    steps: [
      READY,
      actions('Ding'),
      { check: { has: ['Rename…', 'Move up', 'Move down', 'Remove'] } }
    ],
    close: [ESC],
    finally: [ESC]
  },
  // P1315: Rename opened from the menu, then cancelled.
  {
    id: 'sounds-rename',
    open: SOUNDS,
    steps: [
      READY,
      actions('Ding'),
      { click: { name: 'Rename…' }, wait: 800 },
      { check: { has: ['Rename sound'] } }
    ],
    close: [ESC],
    finally: [ESC]
  },
  // P1317: Ding removed: "Restore starter sounds" offers it back; pressing it does.
  {
    id: 'sounds-removed',
    open: SOUNDS,
    steps: [
      READY,
      actions('Ding'),
      { click: { name: 'Remove' }, wait: 1500 },
      { check: { has: ['Restore starter sounds'], lacks: ['Actions for Ding'], timeoutMs: 10000 } }
    ],
    close: [{ click: { name: 'Restore starter sounds', role: 'button' }, wait: 1500 }, READY],
    finally: [{ click: { name: 'Restore starter sounds', role: 'button' }, opt: true, wait: 1500 }]
  },
  // P1316, P1317: an empty board: "No sounds yet", its import and Restore (never pressed here).
  {
    id: 'sounds-empty',
    open: SOUNDS,
    steps: [READY, LIST_EMPTY, ...RELOAD, { check: { has: ['No sounds yet'], timeoutMs: 10000 } }],
    close: BACK,
    finally: [{ mitmClear: true, wait: 100 }, ...RELOAD]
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
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

export const ROWS = [
  text('P1307', 'Ctrl+Shift+S opens Sounds', ['sounds-key'], '^Sounds$', 'heading'),
  text('P1307', 'Header "Sounds"', ['sounds-board'], '^Sounds$', 'heading'),
  control('P1308', '"Import sounds…"', ['sounds-board'], '^Import sounds…$', 'button'),
  text(
    'P1309',
    'The offline alert',
    ['sounds-offline'],
    '^Videorc is reconnecting\\. These controls come back in a moment\\.$'
  ),
  control('P1312', 'Ding volume', ['sounds-board', 'sounds-volume'], '^Ding volume$', 'slider'),
  control('P1313', 'Ding key', ['sounds-board', 'sounds-key-select'], '^Ding key$', 'combo-box'),
  control('P1314', 'Actions for Ding', ['sounds-board'], '^Actions for Ding$', 'button'),
  control('P1314', 'Rename…', ['sounds-actions'], '^Rename…$', 'menu-item'),
  control('P1314', 'Move up', ['sounds-actions'], '^Move up$', 'menu-item'),
  control('P1314', 'Move down', ['sounds-actions'], '^Move down$', 'menu-item'),
  control('P1314', 'Remove', ['sounds-actions'], '^Remove$', 'menu-item'),
  text('P1315', 'Dialog "Rename sound"', ['sounds-rename'], '^Rename sound$'),
  control('P1315', 'Its Cancel', ['sounds-rename'], '^Cancel$', 'button'),
  control('P1315', 'Its Save', ['sounds-rename'], '^Save$', 'button'),
  text('P1316', '"No sounds yet"', ['sounds-empty'], '^No sounds yet$'),
  control('P1316', 'Its import', ['sounds-empty'], '^Import sounds…$', 'button'),
  control(
    'P1317',
    '"Restore starter sounds"',
    ['sounds-removed', 'sounds-empty'],
    '^Restore starter sounds$',
    'button'
  )
]
