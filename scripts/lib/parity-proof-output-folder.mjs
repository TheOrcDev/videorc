// Windows parity proof for Output → Where recordings go with a chosen folder (docs/gpui/parity.md P676, P678, P679):
// the folder's name and free space, "Show in Explorer" and "Use default", and Use default putting the default back.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area output-folder \
//     --scenarios scripts/lib/parity-proof-output-folder.mjs \
//     --rows scripts/lib/parity-proof-output-folder.mjs
//
// The chosen folder is an empty folder in the temp directory, planted as the stored `videorc.recordingsFolder` by a
// pushed `ui.settings.changed`; its free space is the temp drive's, so only its shape is checked ("… GB free"). Show in
// Explorer is never pressed (it would open an Explorer window the proof can't close). Use default is pressed once, in
// the last state; nothing records.

import { mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const FOLDER = join(tmpdir(), 'videorc-proof-recordings')
mkdirSync(FOLDER, { recursive: true })

// The folder as another window's write would bring it (`ui.settings.changed`), pushed at the start of every look: Use
// default takes it away again. The revision is past any the store has reached in a proof profile.
const PLANT = {
  event: 'ui.settings.changed',
  payload: {
    revision: 1_000_000,
    put: {
      'videorc.recordingsFolder': JSON.stringify({
        path: FOLDER,
        displayName: 'videorc-proof-recordings'
      })
    },
    delete: []
  },
  wait: 800
}

const OUTPUT = { tab: 'recording' }
const BOTTOM = { scroll: { dy: 3000 }, wait: 700 }

export const SCENARIOS = [
  {
    id: 'of-chosen',
    open: OUTPUT,
    steps: [PLANT, BOTTOM],
    close: [],
    finally: [{ scroll: { dy: -5000 }, wait: 300 }]
  },
  {
    id: 'of-use-default',
    open: OUTPUT,
    steps: [
      PLANT,
      BOTTOM,
      { click: { name: 'Use default', role: 'button' }, wait: 1200 },
      { check: { lacks: [{ role: 'button', label: 'Use default' }], timeoutMs: 3000 }, wait: 0 }
    ],
    close: [],
    finally: [{ scroll: { dy: -5000 }, wait: 300 }]
  }
]

const CHOSEN = ['of-chosen']
const DEFAULT = ['of-use-default']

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
  text('P676', "The chosen folder's free space", CHOSEN, '^[0-9.]+ (B|KB|MB|GB|TB) free$'),
  text('P678', 'The chosen folder', CHOSEN, '^videorc-proof-recordings$'),
  control('P678', '"Show in Explorer"', CHOSEN, '^Show in Explorer$', 'button'),
  control('P679', '"Use default"', CHOSEN, '^Use default$', 'button'),
  text(
    'P679',
    'The default folder, back',
    DEFAULT,
    '^Videos\\\\Videorc\\\\Recordings in your user folder$'
  )
]
