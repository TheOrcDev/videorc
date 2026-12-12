// Windows parity proof for the Destinations page's Go Live panel (docs/gpui/parity.md P766-P776): the 4K
// recording warning, "Output quality", the "Ready to go live" checklist with its Destinations row and a not-ready
// destination's line, the "Stream settings" row in each of its words with Retry, and the Quality, Captions,
// Recording, Upload needed, Disk and FFmpeg rows; on air (a pushed status, so nothing streams), the Stream row.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area go-live-panel \
//     --scenarios scripts/lib/parity-proof-go-live-panel.mjs \
//     --rows scripts/lib/parity-proof-go-live-panel.mjs
//
// Fake data only. FFmpeg reads missing for the whole run (a launch override of `health.ping` at the backend proxy,
// `--mitm`). The destinations are a YouTube sign-in with no account (not ready) and a stream key on loopback (ready).
// The output check's result is the debug `studio-destinations-parity-seed` (`outputCheck`); its Retry asks a probe the
// proxy holds, then refuses. The 4K profile and live captions are capture-config edits put back after each state:
// nothing records, no caption runs and nothing goes live. Go Live, Open and the FFmpeg row are never pressed.

export const LAUNCH = {
  initOverrides: {
    'health.ping': { patch: { ffmpeg: { available: false } } }
  }
}

const DESTINATIONS = { tab: 'streaming' }
const TARGETS = [
  { id: 'youtube-proof', platform: 'youtube', label: 'YouTube', enabled: true, authMode: 'oauth' },
  {
    id: 'twitch-proof',
    platform: 'twitch',
    label: 'Twitch',
    enabled: true,
    authMode: 'manual-rtmp',
    serverUrl: 'rtmp://127.0.0.1/live',
    streamKeyPresent: true
  }
]
const CUSTOM = [
  {
    id: 'custom-proof',
    platform: 'custom',
    label: 'Custom RTMP',
    enabled: true,
    authMode: 'manual-rtmp',
    serverUrl: 'rtmp://127.0.0.1/live',
    streamKeyPresent: true
  }
]
const configure = (config) => ({ cmd: ['studio-capture-configure', { config }], wait: 800 })
const VIDEO_1080 = {
  preset: 'tutorial-1080p30',
  width: 1920,
  height: 1080,
  fps: 30,
  bitrateKbps: 6000
}
const VIDEO_4K = { preset: 'custom', width: 3840, height: 2160, fps: 30, bitrateKbps: 30000 }
// A YouTube stream at its 4K preset (a loopback stream key): the Recording row shows beside a 4K stream.
const YOUTUBE_4K = [
  {
    id: 'youtube-4k-proof',
    platform: 'youtube',
    label: 'YouTube',
    enabled: true,
    authMode: 'manual-rtmp',
    serverUrl: 'rtmp://127.0.0.1/live',
    streamKeyPresent: true,
    outputPreset: 'stream-youtube-4k30',
    outputBitrateKbps: 30000
  }
]
const SETUP = configure({ streaming: { targets: TARGETS } })
const RESTORE = configure({
  streaming: { targets: CUSTOM },
  video: VIDEO_1080,
  captions: { enabled: false }
})
const seed = (params) => ({ cmd: ['studio-destinations-parity-seed', params], wait: 600 })
const UNSEED = seed({ clear: true, outputCheck: null })
const OUTPUT_FAILED = 'Proof: the output check could not reach the encoder.'
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 300 }

const state = (id, steps, close = [], fin = [RESTORE, UNSEED]) => ({
  id,
  open: DESTINATIONS,
  steps: [SCROLL_TOP, SETUP, ...steps],
  close,
  finally: fin
})

// P772: on air (a pushed `recording.status`, so nothing streams), the Stream settings row becomes the Stream row: quiet
// while healthy (stats with no bottleneck and full rates), the problem in a few words with its sentence when not (a
// pushed `diagnostics.stats`; with no rates yet it reads "Checking…").
const ON_AIR = {
  event: 'recording.status',
  payload: {
    state: 'streaming',
    sessionId: 'proof-live',
    startedAt: '2026-12-11T06:00:00.000Z',
    durationMs: 0
  },
  wait: 1200
}
const stats = (extra = {}) => ({
  event: 'diagnostics.stats',
  payload: { sessionId: 'proof-live', ...extra },
  wait: 1200
})
const OFF_AIR = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }

export const SCENARIOS = [
  // P767-P770, P773, P775, P776: one destination ready of two, the output not checked yet.
  state('gl-ready', [UNSEED]),
  // P772: on air, healthy.
  state(
    'gl-live-healthy',
    [
      UNSEED,
      ON_AIR,
      stats({ bottleneck: 'none', targetFps: 30, captureFps: 30, renderFps: 30, encoderSpeed: 1 })
    ],
    [OFF_AIR],
    [OFF_AIR, RESTORE, UNSEED]
  ),
  // P772: on air, the capture device lost.
  state(
    'gl-live-problem',
    [UNSEED, ON_AIR, stats({ deviceDisconnected: true })],
    [OFF_AIR],
    [OFF_AIR, RESTORE, UNSEED]
  ),
  // P770: the output checked.
  state('gl-checked', [seed({ outputCheck: 'ready' })]),
  // P770, P771: the check failed, with its reason and Retry.
  state('gl-failed', [seed({ outputCheck: { failed: OUTPUT_FAILED } })]),
  // P770: Retry asks again; the proxy holds the probe, so the row reads "Checking…".
  state(
    'gl-checking',
    [
      seed({ outputCheck: { failed: OUTPUT_FAILED } }),
      {
        mitm: {
          'stream.output.topology.probe': {
            ok: false,
            error: { code: 'proof', message: OUTPUT_FAILED },
            delayMs: 8000
          }
        },
        wait: 100
      },
      { click: { name: 'Retry', role: 'button' }, wait: 900 }
    ],
    [{ mitmClear: true, wait: 8500 }],
    [{ mitmClear: true, wait: 8500 }, RESTORE, UNSEED]
  ),
  // P766, P774, P775: a 4K recording beside a YouTube 4K stream, with live captions on.
  state('gl-4k-captions', [
    configure({
      streaming: { targets: YOUTUBE_4K },
      video: VIDEO_4K,
      captions: { enabled: true }
    })
  ])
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
const READY = ['gl-ready']

export const ROWS = [
  text(
    'P766',
    '4K recording warning',
    ['gl-4k-captions'],
    '^4K local recording while livestreaming is known to drop recorded video to ~8fps'
  ),
  text('P767', 'Section "Output quality"', READY, '^Output quality$', 'heading'),
  text('P768', 'Section "Ready to go live"', READY, '^Ready to go live$', 'heading'),
  text('P769', '"Destinations" row', READY, '^Destinations, 1 of 2 ready$', 'group'),
  text('P769', "The not-ready destination's line", READY, '^YouTube · '),
  control('P769', 'Its "Open"', READY, '^Open$', 'button'),
  text(
    'P770',
    '"Stream settings" not checked yet',
    READY,
    '^Stream settings, Not checked yet',
    'group'
  ),
  text('P770', '"Stream settings" checked', ['gl-checked'], '^Stream settings, Checked$', 'group'),
  text(
    'P770',
    '"Stream settings" checking',
    ['gl-checking'],
    '^Stream settings, Checking…$',
    'group'
  ),
  text(
    'P770',
    '"Stream settings" couldn\'t check',
    ['gl-failed'],
    "^Stream settings, Couldn't check$",
    'group'
  ),
  text(
    'P770',
    'Its reason',
    ['gl-failed'],
    '^Proof: the output check could not reach the encoder\\.$'
  ),
  control('P771', '"Retry"', ['gl-failed'], '^Retry$', 'button'),
  text('P773', '"Quality" row', READY, '^Quality, ', 'group'),
  text('P774', '"Captions" row', ['gl-4k-captions'], '^Captions, ', 'group'),
  text('P775', '"Recording" row', ['gl-4k-captions'], '^Recording, ', 'group'),
  text('P775', '"Upload needed" row', READY, '^Upload needed, About ', 'group'),
  text('P775', '"Disk" row', READY, '^Disk, About ', 'group'),
  control('P776', '"FFmpeg · Missing" goes to Health', READY, '^FFmpeg', 'button'),
  text('P772', '"Stream" on air, healthy', ['gl-live-healthy'], '^Stream, Healthy$', 'group'),
  text(
    'P772',
    '"Stream" on air, a problem',
    ['gl-live-problem'],
    '^Stream, Capture device lost$',
    'group'
  ),
  text(
    'P772',
    'Its sentence',
    ['gl-live-problem'],
    '^A disconnected capture device is interrupting the stream\\.$'
  )
]
