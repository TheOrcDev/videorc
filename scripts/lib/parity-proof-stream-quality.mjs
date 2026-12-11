// Windows parity proof for Destinations → Output quality (docs/gpui/parity.md P764, P765): the "Stream quality" choice
// (1080p30, 1080p60, "YouTube · 4K30" only with YouTube on, and "Use default" in a destination's own card) and the line
// under it (the recording note, the 4K note, and "Using a saved custom profile.").
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area stream-quality \
//     --scenarios scripts/lib/parity-proof-stream-quality.mjs \
//     --rows scripts/lib/parity-proof-stream-quality.mjs
//
// Fake data only: loopback targets and the default quality written with `studio-capture-configure`, then the proof's
// one Custom RTMP and the untouched default (`tutorial-1080p30`, shown as 1080p30) put back. No choice is pressed and
// nothing goes live; a destination's card is opened and closed from its row.

const DESTINATIONS = { tab: 'streaming' }
const UP = { scroll: { dy: -5000 }, wait: 300 }
const loopback = (id, platform, label) => ({
  id,
  platform,
  label,
  enabled: true,
  authMode: 'manual-rtmp',
  serverUrl: 'rtmp://127.0.0.1/live',
  streamKeyPresent: true
})
const CUSTOM = [loopback('custom-proof', 'custom', 'Custom RTMP')]
const YOUTUBE = [loopback('quality-youtube', 'youtube', 'YouTube')]
const configure = (targets, preset) => ({
  cmd: [
    'studio-capture-configure',
    { config: { streaming: { targets, defaultOutputPreset: preset } } }
  ],
  wait: 900
})
const RESTORE = configure(CUSTOM, 'tutorial-1080p30')
const QUALITY = {
  check: { has: [{ role: 'heading', label: 'Output quality' }], timeoutMs: 5000 }
}
const CARD = { click: { id: 'dest-custom-proof', role: 'button' }, wait: 700 }

const state = (id, steps, close = []) => ({
  id,
  open: DESTINATIONS,
  steps: [UP, ...steps, QUALITY],
  close,
  finally: [...close, RESTORE, UP]
})

export const SCENARIOS = [
  // P764, P765: the untouched default (1080p30) with the recording note.
  state('q-page', [RESTORE]),
  // P764, P765: YouTube on and 4K30 chosen: "YouTube · 4K30" and the 4K note.
  state('q-youtube-4k', [configure(YOUTUBE, 'stream-youtube-4k30')]),
  // P765: a saved custom profile.
  state('q-custom', [configure(CUSTOM, 'tutorial-720p30')]),
  // P764: a destination's own card adds "Use default".
  state('q-card', [RESTORE, CARD], [{ ...CARD, opt: true }])
]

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

const PAGE = ['q-page']
const NOTE =
  '^Your recording keeps its own quality when this computer can run two encodes\\. Otherwise it matches the stream\\.$'

export const ROWS = [
  text('P764', 'Section "Output quality"', PAGE, '^Output quality$', 'heading'),
  text('P764', 'Its label "Stream quality"', PAGE, '^Stream quality$'),
  control('P764', '1080p30', PAGE, '^1080p · 30 fps$', 'radio-button'),
  control('P764', '1080p60', PAGE, '^1080p · 60 fps$', 'radio-button'),
  control(
    'P764',
    '"YouTube · 4K30" with YouTube on',
    ['q-youtube-4k'],
    '^YouTube · ',
    'radio-button'
  ),
  control('P764', '"Use default" in a card', ['q-card'], '^Use default$', 'radio-button'),
  text('P765', 'The recording note', PAGE, NOTE),
  text(
    'P765',
    'The 4K note',
    ['q-youtube-4k'],
    '^4K needs normal latency on YouTube\\. Other destinations keep their supported quality\\.$'
  ),
  text('P765', 'A saved custom profile', ['q-custom'], '^Using a saved custom profile\\. ')
]
