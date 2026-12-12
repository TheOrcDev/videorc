// Windows parity proof for Output → Local recording (docs/gpui/parity.md P651, P652, P654-P659, P1432): the session
// lock, "Save a local recording", the preset select and its line, the performance check line and its button, the
// plan's lock and the 4K warning, the Resolution buttons, the Width, Height, FPS and Bitrate inputs with a refused
// value, and the Fallback video encoder select (opened, nothing chosen).
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area output-local \
//     --scenarios scripts/lib/parity-proof-output-local.mjs --rows scripts/lib/parity-proof-output-local.mjs
//
// Fake data only. The recording is a pushed `recording.status` (`--mitm`), so nothing records. The 4K profile and the
// refused width are capture-config edits put back to the proof profile's 1080p30 after each state. No switch is
// flipped, no preset is picked and the performance check never runs (its button is never pressed).

const OUTPUT = { tab: 'recording' }
const VIDEO_1080 = {
  preset: 'tutorial-1080p30',
  width: 1920,
  height: 1080,
  fps: 30,
  bitrateKbps: 6000
}
const configure = (config) => ({ cmd: ['studio-capture-configure', { config }], wait: 900 })
const RESTORE = configure({ video: VIDEO_1080, recordEnabled: true })
const FOUR_K = configure({
  video: { preset: 'custom', width: 3840, height: 2160, fps: 30, bitrateKbps: 35000 },
  recordEnabled: true,
  streamEnabled: true
})
// Past every plan's recording limit (3840 × 2160 · 60 fps), written straight into the config: the inputs clamp to it.
const EIGHT_K = configure({
  video: { preset: 'custom', width: 7680, height: 4320, fps: 30, bitrateKbps: 35000 },
  recordEnabled: true,
  streamEnabled: false
})
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-output',
    startedAt: '2026-12-11T06:00:00.000Z',
    durationMs: 0
  },
  wait: 1500
}
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }
// A landscape width under its height: the input refuses it and says the rule.
// Typed as a person types it: the field selected, 720 typed, Enter.
const WIDTH = { name: 'Width', role: 'text-input' }
const REFUSED_WIDTH = [
  { type: { selector: WIDTH, text: '0' }, wait: 200 },
  { key: 'a', mods: ['cmd'], wait: 200 },
  { type: { selector: WIDTH, text: '720' }, wait: 300 },
  { key: 'Enter', wait: 900 }
]

const state = (id, steps, close = [], fin = []) => ({
  id,
  open: OUTPUT,
  steps,
  close,
  finally: fin
})

export const SCENARIOS = [
  // P652, P654, P655, P658, P659: the section as the proof profile opens it.
  state('out-default', [RESTORE]),
  // P657: a 4K recording beside the stream: the split-output warning.
  state('out-4k', [FOUR_K], [RESTORE], [RESTORE]),
  // P656: a profile past the plan's limit.
  state('out-over-limit', [EIGHT_K], [RESTORE], [RESTORE]),
  // P651: recording, so the settings are locked.
  state('out-locked', [RECORDING], [IDLE], [IDLE]),
  // P659: a refused width says the rule.
  state(
    'out-refused',
    [RESTORE, ...REFUSED_WIDTH],
    [RESTORE],
    [{ key: 'Escape', wait: 300 }, RESTORE]
  ),
  // P1432: the fallback encoder's select, opened and closed (nothing chosen).
  state(
    'out-encoder-open',
    [
      RESTORE,
      { click: { name: 'Fallback video encoder', role: 'combo-box' }, wait: 700 },
      { check: { has: ['Intel Quick Sync'], timeoutMs: 4000 } }
    ],
    [{ key: 'Escape', wait: 300 }],
    [{ key: 'Escape', wait: 300 }]
  ),
  // P659: the refusal stays once the field is left (Electron keeps it until the next edit); the field shows the setting.
  state(
    'out-refused-left',
    [RESTORE, ...REFUSED_WIDTH, { key: 'Tab', wait: 900 }],
    [RESTORE],
    [{ key: 'Escape', wait: 300 }, RESTORE]
  )
]

const control = (row, title, states, label, role, extra = {}) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role,
  ...extra
})
const text = (row, title, states, label, role = null, extra = {}) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role,
  ...extra
})
const DEFAULT = ['out-default']
const input = (name) => control('P659', `"${name}"`, DEFAULT, `^${name}$`, 'text-input')
const size = (name) => control('P658', `"${name}"`, DEFAULT, `^${name}$`, 'radio-button')

export const ROWS = [
  text(
    'P651',
    'Session lock',
    ['out-locked'],
    "^Locked while you're recording or live\\. Changes apply the next time you record or go live\\.$"
  ),
  text('P651', 'Its switch locked', ['out-locked'], '^Save a local recording$', 'switch', {
    disabled: true
  }),
  control('P652', '"Save a local recording"', DEFAULT, '^Save a local recording$', 'switch'),
  control('P654', '"Recording preset"', DEFAULT, '^Recording preset$', 'combo-box'),
  text('P654', 'Its line', DEFAULT, '^Editing a value below switches the preset to Custom\\.$'),
  control('P655', "The check's button", DEFAULT, '^Check (this computer|again)$', 'button'),
  text('P655', 'The check line', DEFAULT, '^Not checked on this PC yet\\.$'),
  text(
    'P656',
    "The plan's lock",
    ['out-over-limit'],
    'Your recording limit is 3840 × 2160 · 60 fps\\.'
  ),
  text(
    'P657',
    'The 4K warning beside a stream',
    ['out-4k'],
    '^4K local recording while livestreaming is known to drop recorded video to ~8fps'
  ),
  text('P658', '"Resolution"', DEFAULT, '^Resolution$', 'radio-group'),
  size('4K'),
  size('1440p'),
  size('1080p'),
  size('720p'),
  input('Width'),
  input('Height'),
  input('FPS'),
  input('Bitrate kbps'),
  text(
    'P659',
    'A refused width says the rule',
    ['out-refused', 'out-refused-left'],
    '^A landscape scene needs a width at least as large as the height\\.$'
  ),
  text('P1432', 'Label "Fallback video encoder"', DEFAULT, '^Fallback video encoder$', 'label'),
  text('P1432', 'The "Beta" badge', DEFAULT, '^Beta$', 'label'),
  text(
    'P1432',
    'Its description',
    DEFAULT,
    "^Used only when this PC's hardware encoder can't start\\."
  ),
  control('P1432', 'The select', DEFAULT, '^Fallback video encoder$', 'combo-box'),
  text('P1432', '"Automatic"', ['out-encoder-open'], '^Automatic$'),
  text('P1432', '"Intel Quick Sync"', ['out-encoder-open'], '^Intel Quick Sync$'),
  text('P1432', '"Software only"', ['out-encoder-open'], '^Software only$')
]
