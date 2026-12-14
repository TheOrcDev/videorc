// Parity proof scenarios and rows for the Show stage (P357-P394, the lines not proved yet on Windows): the section and
// Close the room, the room view (tiles, plates, the connection pill), join requests, Layout and Screens, sharing, the
// people lists and their menus, and the Program monitor.
//
//   pnpm proof:parity --mitm --build <dir> --area show-stage \
//     --scenarios scripts/lib/parity-proof-show-stage.mjs \
//     --rows scripts/lib/parity-proof-show-stage.mjs --out <records dir>
//
// Fake data only: the debug `gallery-seed-show-stage` opens a synthetic room (no LiveKit, no network), and states the
// seeds don't have (join requests, an empty stage, an empty backstage, the room's message) are `cloud.state` events
// the backend proxy pushes (`--mitm`), each the gallery's open room with one thing changed. Close the room, Rename and
// the share picker are opened and cancelled; nothing is shared, moved, muted or removed. No sound plays.

const STUDIO = { tab: 'studio' }
const seed = (kind) => ({ cmd: ['gallery-seed-show-stage', { kind }], wait: 2000 })
const UNSEED = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], wait: 600 }
const SCROLL_TOP = { scroll: { dy: -5000 }, wait: 300 }
// Share screen… and the people's ⋯ sit below the 1280×800 window's fold.
const SCROLL_DOWN = { scroll: { dy: 400 }, wait: 400 }
const CANCEL = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]

// The gallery's open room (crates/videorc-app-core/src/studio/gallery_show_stage.rs), as `cloud.state`.
const HOST = 'host:sh_gallery_show_stage'
function participant(identity, name, role, extra = {}) {
  return {
    identity,
    name,
    role,
    onStage: true,
    video: true,
    audio: true,
    muted: false,
    screen: false,
    quality: 'good',
    sinceMs: 1000,
    away: false,
    ...extra
  }
}
export function room({
  onStage = [HOST, 'g_ada'],
  requests = [],
  message = null,
  adaMuted = false,
  live = false,
  nodeId = 'node_gallery'
} = {}) {
  const on = (identity) => onStage.includes(identity)
  return {
    phase: 'live',
    entitled: true,
    plan: 'max',
    connected: true,
    show: { id: 'sh_gallery_show_stage', nodeId, kind: 'talk' },
    room: {
      phase: 'open',
      doorOpen: true,
      inviteUrl: 'https://videorc.com/guest/galleryShowStage',
      platforms: ['youtube', 'twitch'],
      requests,
      guests: [
        {
          guestId: 'g_ada',
          name: 'Ada',
          joinedAt: '2026-11-25T12:00:00Z',
          muted: adaMuted,
          screenShareAllowed: false
        },
        {
          guestId: 'g_grace',
          name: 'Grace',
          joinedAt: '2026-11-25T12:01:00Z',
          muted: true,
          screenShareAllowed: true
        }
      ],
      participants: [
        participant(HOST, 'You', 'host', { onStage: on(HOST), quality: 'excellent' }),
        participant('g_ada', 'Ada', 'guest', {
          onStage: on('g_ada'),
          muted: adaMuted,
          sinceMs: 2000
        }),
        participant('g_grace', 'Grace', 'guest', {
          onStage: on('g_grace'),
          video: false,
          muted: true,
          sinceMs: 3000
        })
      ],
      stage: { layout: 'side-by-side', onStage, hostShape: 'rounded' },
      connected: true,
      client: 'connected',
      limits: { guestsOnStage: 5, roomSize: 10, recordingRetentionDays: 30 },
      stageSet: true,
      live,
      message
    }
  }
}
const request = (n, name) => ({
  requestId: `r_${n}`,
  name,
  askedAt: `2026-11-25T12:0${n}:00Z`,
  device: 'laptop'
})
// The backend's own `cloud.state` may land after the push, so it is pushed twice.
export const push = (payload) => [
  { event: 'cloud.state', payload, wait: 900 },
  { event: 'cloud.state', payload, wait: 900 }
]

export const SCENARIOS = [
  {
    // P357, P358, P359, P361, P363, P369, P370, P372, P373, P377-P380, P385, P388, P390.
    id: 'ss-open',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('open')],
    close: [],
    finally: [UNSEED]
  },
  {
    // P358: Close the room asks first.
    id: 'ss-close-question',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      { click: { name: 'Close the room', role: 'button' }, wait: 700 }
    ],
    close: CANCEL,
    finally: [...CANCEL, UNSEED]
  },
  {
    // P362.
    id: 'ss-joining',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('joining')],
    close: [],
    finally: [UNSEED]
  },
  {
    id: 'ss-reconnecting',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('reconnecting')],
    close: [],
    finally: [UNSEED]
  },
  {
    // P363 (Waiting for the screen), P371, P374.
    id: 'ss-screens',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('screens')],
    close: [],
    finally: [UNSEED]
  },
  {
    // P363 (Back in a moment).
    id: 'ss-away',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('away')],
    close: [],
    finally: [UNSEED]
  },
  {
    // P375: the share picker (cancelled).
    id: 'ss-share-dialog',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      SCROLL_DOWN,
      { click: { name: 'Share screen…', role: 'button' }, wait: 1500 }
    ],
    close: CANCEL,
    finally: [...CANCEL, UNSEED]
  },
  {
    // P376: nothing to share. A pushed `devices.changed` lists no screens or windows; the real list is read again after
    // (Sources' Refresh).
    id: 'ss-share-nothing',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      { event: 'devices.changed', payload: { devices: [], warnings: [] }, wait: 800 },
      SCROLL_DOWN,
      { click: { name: 'Share screen…', role: 'button' }, wait: 1500 }
    ],
    close: CANCEL,
    finally: [
      ...CANCEL,
      UNSEED,
      { cmd: ['open-tab', { tab: 'sources' }], wait: 800 },
      { click: { id: 'sources-refresh', role: 'button' }, opt: true, wait: 1500 },
      { cmd: ['open-tab', { tab: 'studio' }], wait: 800 }
    ]
  },
  {
    // P381, P383: a guest's menu.
    id: 'ss-guest-menu',
    open: STUDIO,
    menuWalk: 8,
    steps: [
      SCROLL_TOP,
      seed('open'),
      SCROLL_DOWN,
      { click: { name: 'More for Ada', role: 'button' }, wait: 600 }
    ],
    close: [{ key: 'Escape', wait: 300 }],
    finally: [{ key: 'Escape', wait: 300 }, UNSEED]
  },
  {
    // P382: the host's menu.
    id: 'ss-host-menu',
    open: STUDIO,
    menuWalk: 6,
    steps: [
      SCROLL_TOP,
      seed('open'),
      SCROLL_DOWN,
      { click: { name: 'More for You', role: 'button' }, wait: 600 }
    ],
    close: [{ key: 'Escape', wait: 300 }],
    finally: [{ key: 'Escape', wait: 300 }, UNSEED]
  },
  {
    // P383: Rename… asks for the name (cancelled).
    id: 'ss-rename-guest',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      SCROLL_DOWN,
      { click: { name: 'More for Ada', role: 'button' }, wait: 600 },
      { click: { name: 'Rename…', role: 'menu-item' }, wait: 700 }
    ],
    close: CANCEL,
    finally: [...CANCEL, UNSEED]
  },
  {
    // P364 (Muted), P366, P367, P368: five people ask to join, Ada is muted, the room has a problem.
    id: 'ss-requests',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('open'),
      ...push(
        room({
          adaMuted: true,
          message: 'Proof: your camera stopped sending to the room.',
          requests: [
            request(1, 'Lin'),
            request(2, 'Bo'),
            request(3, 'Kai'),
            request(4, 'Mo'),
            request(5, 'Sam')
          ]
        })
      )
    ],
    close: [],
    finally: [UNSEED]
  },
  {
    // P360: nobody on stage.
    id: 'ss-empty-stage',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('open'), ...push(room({ onStage: [] }))],
    close: [],
    finally: [UNSEED]
  },
  {
    // P384: everyone on stage, backstage empty.
    id: 'ss-empty-backstage',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('open'), ...push(room({ onStage: [HOST, 'g_ada', 'g_grace'] }))],
    close: [],
    finally: [UNSEED]
  },
  {
    // P390: the managed show is live and the page has reported no stage yet.
    id: 'ss-program-waiting',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('program'), ...push(room({ live: true, nodeId: 'livekit' }))],
    close: [],
    finally: [UNSEED]
  },
  {
    // P385 (Program preview), P391, P394.
    id: 'ss-program',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('program')],
    close: [],
    finally: [UNSEED]
  },
  {
    // P388: the room sends the program's sound, so Listen is enabled. No room is connected: listening plays nothing.
    id: 'ss-program-audio',
    open: STUDIO,
    steps: [SCROLL_TOP, seed('program-audio')],
    close: [],
    finally: [UNSEED]
  },
  {
    // P388: Listen turns into Mute the program, and Mute turns it back.
    id: 'ss-program-listening',
    open: STUDIO,
    steps: [
      SCROLL_TOP,
      seed('program-audio'),
      { click: { name: 'Listen to the program', role: 'button' }, wait: 800 },
      { check: { has: [{ role: 'button', label: 'Mute the program' }], timeoutMs: 3000 } }
    ],
    close: [
      { click: { name: 'Mute the program', role: 'button' }, wait: 800 },
      { check: { has: [{ role: 'button', label: 'Listen to the program' }], timeoutMs: 3000 } }
    ],
    finally: [UNSEED]
  }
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
const item = (row, title, states, label, trigger) => ({
  row,
  title,
  kind: 'menu-item',
  states,
  label,
  role: 'menu-item',
  trigger: { state: 'ss-open', label: trigger }
})
const OPEN = ['ss-open']

export const ROWS = [
  text('P357', '"Show stage" section', OPEN, '^Show stage$', 'heading'),
  control('P358', '"Close the room"', OPEN, '^Close the room$', 'button'),
  text('P358', 'Confirm "Close the room?"', ['ss-close-question'], '^Close the room\\?$'),
  control('P358', 'Confirm "Cancel"', ['ss-close-question'], '^Cancel$', 'button'),
  text('P359', '"Room view" well', OPEN, '^Room view$'),
  text('P360', '"Nobody is on stage."', ['ss-empty-stage'], '^Nobody is on stage\\.$'),
  text('P361', '"Room" label', OPEN, '^Room$'),
  text('P362', '"Joining the room…"', ['ss-joining'], '^Joining the room…$', 'status'),
  text('P362', '"Reconnecting…"', ['ss-reconnecting'], '^Reconnecting…$', 'status'),
  text('P363', 'Tile "No picture yet"', OPEN, '^No picture yet$'),
  text('P363', 'Tile "Waiting for the screen"', ['ss-screens'], '^Waiting for the screen$'),
  text('P363', 'Tile "Back in a moment"', ['ss-away'], '^Back in a moment$'),
  text('P364', 'Name plate', OPEN, '^Ada$'),
  text('P364', 'Name plate "Muted"', ['ss-requests'], '^Muted$'),
  text(
    'P366',
    'Room problem alert',
    ['ss-requests'],
    '^Proof: your camera stopped sending to the room\\.$'
  ),
  text('P367', '"Wants to join"', ['ss-requests'], '^Wants to join'),
  control('P367', '"Let in"', ['ss-requests'], '^Let in', 'button'),
  control('P367', '"Decline"', ['ss-requests'], '^Decline', 'button'),
  control('P368', '"2 more want to join"', ['ss-requests'], '^2 more want to join$', 'button'),
  text('P369', '"Layout" cards', OPEN, '^Layout$', 'group'),
  control('P369', 'Layout "Side by side"', OPEN, '^Side by side$', 'button'),
  text('P370', 'Layout reasons line', OPEN, '^Solo shows one person\\.'),
  text('P371', '"Screens" cards', ['ss-screens'], '^Screens$', 'group'),
  control('P371', 'Screen card "Your screen"', ['ss-screens'], '^Your screen$', 'button'),
  control('P371', 'Screen card "Ada\'s screen"', ['ss-screens'], "^Ada's screen$", 'button'),
  text(
    'P372',
    'Screens empty text',
    OPEN,
    '^Nobody is sharing a screen\\. A guest can share theirs once you allow it on their row\\.$'
  ),
  control('P373', '"Share screen…"', OPEN, '^Share screen…$', 'button'),
  control('P374', '"Stop sharing"', ['ss-screens'], '^Stop sharing$', 'button'),
  text('P375', 'Dialog "Share a screen"', ['ss-share-dialog'], '^Share a screen$', 'dialog'),
  text(
    'P376',
    '"Nothing to share…"',
    ['ss-share-nothing'],
    '^Nothing to share\\. Check Screen Recording in System Settings\\.$'
  ),
  control('P377', '"Hide screen"', ['ss-screens'], '^Hide screen', 'button'),
  text('P378', '"On stage" list', OPEN, '^On stage$', 'list'),
  text('P378', '"Backstage" list', OPEN, '^Backstage$', 'list'),
  text('P378', 'Count "On stage 2"', OPEN, '^On stage 2$', 'group'),
  text('P378', 'Count "Backstage 1"', OPEN, '^Backstage 1$', 'group'),
  control('P379', '"Bring on"', OPEN, '^Bring on$', 'button'),
  control('P379', '"Send backstage"', OPEN, '^Send backstage$', 'button'),
  control('P380', 'Mic toggle', OPEN, '^Mute Ada$', 'button'),
  control('P380', 'Screen-share toggle', OPEN, '^Let Ada share their screen$', 'button'),
  item('P381', '⋯ "Spotlight"', ['ss-guest-menu'], '^Spotlight', 'More for Ada'),
  item('P382', 'Host ⋯ "Turn camera off"', ['ss-host-menu'], '^Turn camera off', 'More for You'),
  item('P383', 'Guest ⋯ "Rename…"', ['ss-guest-menu'], '^Rename…', 'More for Ada'),
  item('P383', 'Guest ⋯ "Remove…"', ['ss-guest-menu'], '^Remove…', 'More for Ada'),
  item('P383', 'Guest ⋯ "Ban…"', ['ss-guest-menu'], '^Ban…', 'More for Ada'),
  text('P383', 'Dialog "Rename guest"', ['ss-rename-guest'], '^Rename guest$'),
  text('P384', 'Backstage empty', ['ss-empty-backstage'], '^Nobody is backstage'),
  control('P384', '"Invite link"', ['ss-empty-backstage'], '^Invite link$', 'button'),
  text('P385', '"Program" monitor', OPEN, '^Program$', 'region'),
  text('P385', '"Program preview" monitor', ['ss-program'], '^Program preview$'),
  // Enabled while the room sends the program's audio (the `program-audio` seed).
  control(
    'P388',
    '"Listen to the program"',
    ['ss-program-audio'],
    '^Listen to the program$',
    'button'
  ),
  control('P388', '"Mute the program"', ['ss-program-listening'], '^Mute the program$', 'button'),
  text('P390', '"Waiting for the program…"', ['ss-program-waiting'], '^Waiting for the program…$'),
  text(
    'P391',
    'Graphics on the program',
    ['ss-program'],
    '^Graphics on the program preview: \\d+$'
  ),
  text('P391', 'Avatar failure text', ['ss-program'], 'couldn.t be drawn'),
  text('P394', 'Output profile chips', ['ss-program'], null, null, {
    label: undefined,
    words: ['1920×1080 · 30 fps · 6 Mbps']
  })
]
