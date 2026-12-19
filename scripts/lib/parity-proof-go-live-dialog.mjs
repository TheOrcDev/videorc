// Parity proof scenarios and rows for the Go Live dialog (P814-P840, the lines not proved yet on Windows): the
// dialog and its stream details, the destinations summary and rows (ready, needs reconnect, scheduled, chat, Sign in
// to Videorc, Reconnect then Check again, Use stream key, Go live without, Left out and Add back, none on), captions,
// the plan lock, the general and chat alerts, the simulcast, Live Producer, output and overlay advice, Cancel, the
// primary and its blocked reason, Ctrl+Enter, the privacy step, and a partial setup with its stream key fallback.
//
//   pnpm proof:parity --mitm --build <dir> --area go-live-dialog \
//     --scenarios scripts/lib/parity-proof-go-live-dialog.mjs \
//     --rows scripts/lib/parity-proof-go-live-dialog.mjs --out <records dir>
//
// Fake destinations only (a loopback URL, a stream key that is never real) go in through `studio-capture-configure`;
// the dialog's preflight, output check, measurement and overlay switches through the debug-only
// `studio-go-live {action: "seed"}` (no platform call), as `scripts/fixtures/linux-input/go-live.mjs` does on Linux.
// The provider page Reconnect opens is captured (`interceptUrls`), never opened. Recording is off (on only where the
// overlay advice needs it, a state that presses nothing), and nothing goes live: the privacy step is answered with
// Change privacy, then the dialog is cancelled.

const STUDIO = { tab: 'studio' }
const NOW = '2026-12-10T10:00:00Z'

/** A fake destination: a stream key that is never real, a loopback URL. */
function target(id, platform, label, extra = {}) {
  return {
    id,
    platform,
    label,
    enabled: true,
    serverUrl: 'rtmp://127.0.0.1:1/live',
    urlMode: 'server-and-key',
    streamKeyPresent: true,
    authMode: 'manual-rtmp',
    outputOrientation: 'horizontal',
    createdAt: NOW,
    updatedAt: NOW,
    ...extra
  }
}
function destination(t, extra = {}) {
  return {
    targetId: t.id,
    platform: t.platform,
    label: t.label,
    authMode: t.authMode,
    ready: true,
    message: '',
    chatRead: 'unavailable',
    chatWrite: 'unavailable',
    chatMessage: '',
    ...extra
  }
}
const video = (preset, width, height, fps, bitrateKbps) => ({
  preset,
  width,
  height,
  fps,
  bitrateKbps
})

/** The capture config's streaming, these destinations on; recording off (but where the advice needs it) so a press
 * never writes a take. */
const configure = (
  targets,
  { captions = false, record = false, enabled = targets.map((t) => t.id) } = {}
) => ({
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streamEnabled: true,
        recordEnabled: record,
        captions: { enabled: captions },
        streaming: {
          enabled: true,
          mode: 'multi',
          defaultBitrateKbps: 6000,
          defaultOutputPreset: 'stream-safe-1080p30',
          targets,
          enabledTargetIds: enabled
        }
      }
    }
  ],
  wait: 800
})
const TITLE = {
  cmd: ['studio-destinations-parity-seed', { clear: true, draftTitle: 'Harness show' }],
  wait: 350
}
const seed = (params) => ({ cmd: ['studio-go-live', { action: 'seed', ...params }], wait: 1200 })
/** The YouTube row's ⋯ menu (audit U22: a not-ready row's other answers). */
const MORE_YOUTUBE = { click: { name: 'More for YouTube', role: 'button' }, wait: 700 }
const CANCEL = [
  { key: 'Escape', wait: 300 },
  { cmd: ['studio-go-live', { action: 'cancel' }], optional: true, wait: 400 }
]
const RESET = [
  ...CANCEL,
  { cmd: ['studio-destinations-parity-seed', { clear: true }], optional: true, wait: 250 },
  {
    cmd: [
      'studio-capture-configure',
      {
        config: {
          streamEnabled: false,
          captions: { enabled: false },
          streaming: { enabled: false, mode: 'single', enabledTargetIds: [], targets: [] }
        }
      }
    ],
    optional: true,
    wait: 400
  }
]
const state = (id, steps, extra = {}) => ({
  id,
  open: STUDIO,
  steps,
  close: CANCEL,
  finally: RESET,
  ...extra
})

const custom = target('custom', 'custom', 'Custom RTMP')
const youtube = target('yt', 'youtube', 'YouTube')
const twitch = target('tw', 'twitch', 'Twitch')
const youtubeOauth = target('yt', 'youtube', 'YouTube', { authMode: 'oauth' })
const scheduled = target('yt', 'youtube', 'YouTube', { scheduledEventId: 'evt-1' })
const signInAgain = (also = []) => ({
  valid: false,
  destinations: [
    ...also.map((t) => destination(t)),
    destination(youtubeOauth, {
      ready: false,
      accountLabel: 'Orc channel',
      message: 'Sign in to YouTube again.'
    })
  ],
  issues: []
})

export const SCENARIOS = [
  // P814-P816, P818-P820, P836, P837: three ready destinations, chat on two, one asking for Videorc's sign-in.
  state('gl-ready', [
    configure([youtube, twitch, custom]),
    TITLE,
    seed({
      preflight: {
        valid: true,
        destinations: [
          destination(youtube, { chatRead: 'ready', chatWrite: 'ready' }),
          destination(twitch, {
            chatRead: 'needs-videorc-sign-in',
            chatWrite: 'needs-videorc-sign-in',
            chatMessage: 'Sign in to Videorc to read and send Twitch chat.'
          }),
          destination(custom)
        ],
        issues: []
      }
    })
  ]),
  // P817: a scheduled YouTube event starts now.
  state('gl-scheduled', [
    configure([scheduled, custom]),
    TITLE,
    seed({
      preflight: {
        valid: true,
        destinations: [
          destination(scheduled, {
            scheduled: { id: 'evt-1', title: 'Friday build', privacy: 'public' }
          }),
          destination(custom)
        ],
        issues: []
      }
    })
  ]),
  // P816 (warn), P818 (Needs reconnect), P821, P822-P823 (the ⋯ trigger), P838: YouTube signed out of its account.
  state('gl-reconnect', [
    configure([custom, youtubeOauth]),
    TITLE,
    seed({ preflight: signInAgain([custom]) })
  ]),
  // P822, P823: the row's one fix is Reconnect, so Use stream key and Go live without sit in its ⋯ menu (audit U22).
  state(
    'gl-reconnect-more',
    [
      configure([custom, youtubeOauth]),
      TITLE,
      seed({ preflight: signInAgain([custom]) }),
      MORE_YOUTUBE
    ],
    { close: [{ key: 'Escape', wait: 300 }, ...CANCEL] }
  ),
  // P821: Reconnect YouTube… (the page is captured) turns into Check again.
  state('gl-check-again', [
    { cmd: ['os-integration-parity-seed', { interceptUrls: true }], wait: 300 },
    configure([custom, youtubeOauth]),
    TITLE,
    seed({ preflight: signInAgain([custom]) }),
    { click: { name: 'Reconnect YouTube…', role: 'button' }, wait: 1200 }
  ]),
  // P824: Go live without YouTube leaves it out; the row offers Add back.
  state('gl-excluded', [
    configure([custom, youtubeOauth]),
    TITLE,
    seed({ preflight: signInAgain([custom]) }),
    MORE_YOUTUBE,
    { click: { name: 'Go live without YouTube', role: 'menu-item' }, wait: 1500 }
  ]),
  // P825: no destination is on.
  state('gl-empty', [
    configure([custom], { enabled: [] }),
    seed({ preflight: { valid: false, destinations: [], issues: [] } })
  ]),
  // P826: captions on, readiness unverified: "Captions can't start".
  state('gl-captions-blocked', [
    configure([custom], { captions: true }),
    seed({ preflight: { valid: true, destinations: [destination(custom)], issues: [] } })
  ]),
  // P826, P827: "Go live without captions" turns into "No captions this time".
  state('gl-captions-skipped', [
    configure([custom], { captions: true }),
    seed({ preflight: { valid: true, destinations: [destination(custom)], issues: [] } }),
    { click: { name: 'Go live without captions', role: 'button' }, wait: 1000 }
  ]),
  // P828: six destinations on a plan that sends to five.
  state(
    'gl-plan-lock',
    (() => {
      const six = ['a', 'b', 'c', 'd', 'e', 'f'].map((id) =>
        target(`custom-${id}`, 'custom', `Custom ${id.toUpperCase()}`)
      )
      return [
        configure(six),
        seed({
          preflight: { valid: true, destinations: six.map((t) => destination(t)), issues: [] }
        })
      ]
    })()
  ),
  // P829, P830: a general error and a chat warning.
  state('gl-fix-and-chat', [
    configure([custom, twitch]),
    seed({
      preflight: {
        valid: false,
        destinations: [destination(custom), destination(twitch)],
        issues: [
          { severity: 'error', message: 'The stream output could not be checked.' },
          {
            targetId: 'tw',
            platform: 'twitch',
            severity: 'warning',
            message: 'Chat is read-only.'
          }
        ]
      }
    })
  ]),
  // P831, P832: both orientations, and Facebook with a stream key.
  state(
    'gl-simulcast-producer',
    (() => {
      const targets = [
        target('custom', 'custom', 'Custom RTMP'),
        target('tt', 'tiktok', 'TikTok', {
          outputOrientation: 'vertical',
          outputBitrateKbps: 4500
        }),
        target('fb', 'facebook', 'Facebook')
      ]
      return [
        configure(targets),
        seed({
          preflight: { valid: true, destinations: targets.map((t) => destination(t)), issues: [] },
          outputCheck: { effectiveBridgeOutput: 'nv12' }
        })
      ]
    })()
  ),
  // P833, P834: nothing held steady in the measurement; chat on the stream only, one shared encode.
  state(
    'gl-output-overlays',
    (() => {
      const floor = video('tutorial-540p30', 960, 540, 30, 2500)
      return [
        configure([custom], { record: true }),
        seed({
          preflight: { valid: true, destinations: [destination(custom)], issues: [] },
          outputCheck: {
            streamProfile: video('stream-safe-1080p30', 1920, 1080, 30, 6000),
            effectiveEncodeBackend: 'software-open-h264',
            outputRoles: ['shared']
          },
          performance: {
            running: false,
            stale: false,
            result: {
              capabilityKey: 'performance-check-v2:harness',
              checkedAt: NOW,
              appVersion: '0.0.0',
              durationMs: 1,
              recommended: floor,
              belowFloor: true,
              rungs: [{ video: floor, verdict: 'failed', compositorBackend: 'cpu', reasons: [] }]
            }
          },
          overlayLayout: { chat: { showOnStream: true, showInRecording: false } }
        })
      ]
    })()
  ),
  // P840: Unlisted, then the primary asks first ("Go live unlisted?").
  state(
    'gl-privacy-step',
    [
      configure([youtube]),
      TITLE,
      seed({ preflight: { valid: true, destinations: [destination(youtube)], issues: [] } }),
      { click: { name: 'Unlisted', role: 'radio-button' }, wait: 600 },
      { click: { id: 'go-live-confirm' }, wait: 1000 }
    ],
    {
      close: [
        { click: { name: 'Change privacy', role: 'button' }, opt: true, wait: 500 },
        ...CANCEL
      ]
    }
  ),
  // P839: Ctrl+Enter is the primary from anywhere in the dialog (the same privacy step asks).
  state(
    'gl-ctrl-enter',
    [
      configure([youtube]),
      TITLE,
      seed({ preflight: { valid: true, destinations: [destination(youtube)], issues: [] } }),
      { click: { name: 'Unlisted', role: 'radio-button' }, wait: 600 },
      { key: 'Enter', mods: ['cmd'], wait: 1000 }
    ],
    {
      close: [
        { click: { name: 'Change privacy', role: 'button' }, opt: true, wait: 500 },
        ...CANCEL
      ]
    }
  ),
  // P835: YouTube couldn't be set up (its API paused, so the stream key is the way), Custom RTMP ready. Nothing in the
  // alert is pressed.
  state('gl-partial', [
    configure([youtubeOauth, custom]),
    TITLE,
    seed({
      preflight: {
        valid: true,
        destinations: [destination(youtubeOauth), destination(custom)],
        issues: []
      },
      partial: {
        failures: [
          {
            targetId: 'yt',
            platform: 'youtube',
            label: 'YouTube',
            message: "Proof: YouTube's API is paused for today.",
            manualFallback: true
          }
        ],
        readyLabels: ['Custom RTMP']
      }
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
const RECONNECT = ['gl-reconnect']
const MORE = ['gl-reconnect-more']

export const ROWS = [
  text('P814', 'Dialog "Go live"', READY, '^Go live$', 'dialog'),
  text(
    'P814',
    'Description',
    READY,
    '^Check your destinations and stream details before Videorc starts'
  ),
  text('P815', '"Stream details"', READY, '^Stream details$'),
  control('P815', '"Title"', READY, '^Title$', 'text-input'),
  control('P815', '"Description"', READY, '^Description$', 'multiline-text-input'),
  control('P815', 'Privacy "Public"', READY, '^Public$', 'radio-button'),
  text('P816', 'Summary "3 of 3 ready"', READY, '^3 of 3 ready$'),
  text('P816', 'Summary "1 of 2 ready"', RECONNECT, '^1 of 2 ready$'),
  text(
    'P817',
    'Scheduled-event alert',
    ['gl-scheduled'],
    '^A scheduled event starts now',
    'status'
  ),
  text('P817', 'Row "Scheduled: Friday build"', ['gl-scheduled'], '^Scheduled: Friday build$'),
  text('P818', 'Row "YouTube"', READY, '^YouTube$'),
  text('P818', 'Row "Ready"', READY, '^Ready$'),
  text('P818', 'Row "Needs reconnect"', RECONNECT, '^Needs reconnect$'),
  text('P818', 'Row problem', RECONNECT, '^Sign in to YouTube again\\.$'),
  text('P819', 'Row "Chat needs sign-in"', READY, '^Chat needs sign-in$'),
  text('P819', 'Chat line', READY, '^Sign in to Videorc to read and send Twitch chat\\.$'),
  control('P820', '"Sign in to Videorc"', READY, '^Sign in to Videorc$', 'button'),
  control('P821', '"Reconnect YouTube…"', RECONNECT, '^Reconnect YouTube…$', 'button'),
  control('P821', '"Check again"', ['gl-check-again'], '^Check again$', 'button'),
  control('P822', '⋯ "More for YouTube"', RECONNECT, '^More for YouTube$', 'button'),
  control('P822', '"Use stream key" in ⋯', MORE, '^Use stream key$', 'menu-item'),
  control('P823', '"Go live without YouTube" in ⋯', MORE, '^Go live without YouTube$', 'menu-item'),
  text('P824', 'Excluded "Left out"', ['gl-excluded'], '^Left out$'),
  text(
    'P824',
    'Excluded note',
    ['gl-excluded'],
    '^Only for this livestream\\. Your destination stays on\\.$'
  ),
  control('P824', '"Add back"', ['gl-excluded'], '^Add back$', 'button'),
  text(
    'P825',
    '"No destination is on…"',
    ['gl-empty'],
    '^No destination is on\\. Turn one on in Destinations → Setup\\.$'
  ),
  text(
    'P826',
    '"Captions can\'t start"',
    ['gl-captions-blocked'],
    "^Captions can't start$",
    'alert'
  ),
  text(
    'P826',
    '"No captions this time"',
    ['gl-captions-skipped'],
    '^No captions this time$',
    'status'
  ),
  control(
    'P827',
    '"Go live without captions"',
    ['gl-captions-blocked'],
    '^Go live without captions$',
    'button'
  ),
  text('P828', 'Plan lock', ['gl-plan-lock'], '\\b5\\b.*destination', 'status'),
  text('P829', '"Fix before going live"', ['gl-fix-and-chat'], '^Fix before going live$', 'alert'),
  text('P829', 'General error', ['gl-fix-and-chat'], '^The stream output could not be checked\\.$'),
  text('P830', '"Chat limits"', ['gl-fix-and-chat'], '^Chat limits$', 'status'),
  text('P830', 'Chat warning', ['gl-fix-and-chat'], '^Twitch: Chat is read-only\\.$'),
  text(
    'P831',
    '"Streaming both orientations"',
    ['gl-simulcast-producer'],
    '^Streaming both orientations$',
    'status'
  ),
  text(
    'P831',
    'Simulcast advice',
    ['gl-simulcast-producer'],
    '^The horizontal scene streams to your landscape destinations'
  ),
  text(
    'P832',
    '"Publish in Live Producer"',
    ['gl-simulcast-producer'],
    '^Publish in Live Producer$',
    'status'
  ),
  text(
    'P832',
    'Facebook step',
    ['gl-simulcast-producer'],
    '^Facebook: once Videorc starts sending'
  ),
  text(
    'P833',
    '"This computer may not keep up"',
    ['gl-output-overlays'],
    '^This computer may not keep up$'
  ),
  text('P833', 'Advice', ['gl-output-overlays'], '^Nothing held steady in its performance check'),
  text('P834', '"Overlays this time"', ['gl-output-overlays'], '^Overlays this time$', 'status'),
  text(
    'P834',
    'Overlay line',
    ['gl-output-overlays'],
    'Both the stream and the recording will include'
  ),
  control('P836', '"Cancel"', READY, '^Cancel$', 'button'),
  control('P837', '"Go live on 3 destinations"', READY, '^Go live on 3 destinations$', 'button'),
  text(
    'P838',
    'Blocked primary with its reason',
    RECONNECT,
    // Audit U3: the primary counts only the ready destinations (1 of 2).
    '^Go live on 1 destination$',
    'button',
    {
      disabled: true,
      description: '^Fix the items above, then go live\\.$'
    }
  ),
  text(
    'P839',
    'Ctrl+Enter asks the privacy step',
    ['gl-ctrl-enter'],
    '^Go live unlisted\\?$',
    'dialog'
  ),
  text('P840', '"Go live unlisted?"', ['gl-privacy-step'], '^Go live unlisted\\?$', 'dialog'),
  control('P840', '"Go live unlisted"', ['gl-privacy-step'], '^Go live unlisted$', 'button'),
  control('P840', '"Change privacy"', ['gl-privacy-step'], '^Change privacy$', 'button'),
  text('P835', 'The alert', ['gl-partial'], "^Some destinations couldn't be set up$"),
  text(
    'P835',
    'The failure',
    ['gl-partial'],
    "^YouTube: YouTube\\. Proof: YouTube's API is paused for today\\.$"
  ),
  control('P835', '"Use stream key"', ['gl-partial'], '^Use stream key$', 'button'),
  control(
    'P835',
    'The YouTube Studio link',
    ['gl-partial'],
    '^YouTube Studio → Go live → Stream key$',
    'button'
  ),
  text('P835', 'The ready list', ['gl-partial'], '^Ready: Custom RTMP$')
]
