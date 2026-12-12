// Windows parity proof for Output's lower sections (docs/gpui/parity.md P660-P665, P676, P677, P680): the Beta
// "Fallback video encoder", Clips ("Keep the last seconds" and its line, "Disk use" with its estimate, the two clip
// keys, "Where clips go") and Where recordings go (the folder with its path, Choose…, "Keep original recording").
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area output-clips \
//     --scenarios scripts/lib/parity-proof-output-clips.mjs \
//     --rows scripts/lib/parity-proof-output-clips.mjs
//
// Read-only: the page as the proof profile has it (Clips off, no clip keys, the default folder). No switch, key or
// folder is changed, and Choose… is never pressed. P678 and P679 (Show in Explorer and Use default) need a chosen
// folder: `parity-proof-output-folder.mjs`.

const OUTPUT = { tab: 'recording' }
const BOTTOM = { scroll: { dy: 3000 }, wait: 500 }

export const SCENARIOS = [
  {
    id: 'oc-default',
    open: OUTPUT,
    steps: [BOTTOM],
    close: [],
    finally: [{ scroll: { dy: -5000 }, wait: 300 }]
  }
]

const control = (row, title, label, role) => ({
  row,
  title,
  kind: 'control',
  states: ['oc-default'],
  label,
  role
})
const text = (row, title, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states: ['oc-default'],
  label,
  ...(role ? { role } : {})
})

export const ROWS = [
  control('P660', '"Fallback video encoder"', '^Fallback video encoder$', 'combo-box'),
  text('P660', 'Its "Beta" mark', '^Beta$'),
  text('P660', 'Its description', "^Used only when this PC's hardware encoder can't start\\."),
  text('P661', 'Section "Clips"', '^Clips$', 'heading'),
  control('P661', '"Keep the last seconds"', '^Keep the last seconds$', 'switch'),
  text('P661', 'Its state line', '^Off\\. A clip can only be marked while you record\\.$'),
  text('P662', '"Disk use"', '^Disk use$', 'group'),
  text('P662', 'The estimate', '^about \\d+ MB$'),
  text('P662', 'Its detail', '^At 1080p · 30 fps, however long it runs\\.$'),
  control('P663', '"Save a 30-second clip"', '^Save a 30-second clip: ', 'button'),
  control('P664', '"Save a 1-minute clip"', '^Save a 1-minute clip: ', 'button'),
  text('P665', '"Where clips go"', '^Where clips go$', 'group'),
  text('P665', 'Its line', '^A Clips folder inside your recordings folder\\.'),
  text('P676', 'Section "Where recordings go"', '^Where recordings go$', 'heading'),
  text('P676', '"Recordings folder"', '^Recordings folder$', 'group'),
  text('P676', 'The default folder', '^Videos\\\\Videorc\\\\Recordings in your user folder$'),
  control('P677', '"Choose…"', '^Choose…$', 'button'),
  control('P680', '"Keep original recording"', '^Keep original recording$', 'switch'),
  text(
    'P680',
    'Its description',
    '^Also keeps the capture MKV, with lossless audio, beside the MP4\\.'
  )
]
