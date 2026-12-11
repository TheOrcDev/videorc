// Windows parity proof for the Health page (docs/gpui/parity.md P062 to P084): Checks with its
// verdict, a permission warning and the check chips, Cloud room, Support bundle and each group
// under Technical details.
//
// Fake data only: the permission warning is a `health.event` the proof pushes over a debug
// override that refuses the camera grant, and the Cloud room is the debug
// `gallery-seed-show-stage` (a synthetic room). The missing recorder (P068) is
// `parity-proof-health-recorder.mjs`: Health reads `health.ping` only at launch. Nothing is exported (Export support bundle would
// write a file), and the warning's fix is never pressed (it opens Windows Settings).
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area health \
//     --scenarios scripts/lib/parity-proof-health.mjs --rows scripts/lib/parity-proof-health.mjs

const HEALTH = { tab: 'diagnostics' }
const STUDIO_TAB = { cmd: ['open-tab', { tab: 'studio' }], wait: 600 }
const HEALTH_TAB = { cmd: ['open-tab', { tab: 'diagnostics' }], wait: 1200 }
// Technical details stays open from one look to the next: open it only while closed (its first
// group, Overview, shows only while it's open).
const DETAILS = { click: { name: 'Technical details' }, unless: 'Overview', wait: 800 }
// One metric group open, by its disclosure's id, and closed again after each look.
const TOGGLE = (id) => ({ click: { id: `toggle-${id}` }, wait: 800 })
const GROUP = (id) => ({ steps: [DETAILS, TOGGLE(id)], close: [TOGGLE(id)] })

// The camera grant refused (a debug override), so the warning has a fix to offer.
const CAMERA_DENIED = {
  cmd: ['os-integration-2-parity-seed', { permissionsOverride: { camera: 'denied' } }],
  wait: 800
}
const GRANTS_BACK = { cmd: ['os-integration-2-parity-seed', { clear: true }], optional: true }
// A camera permission warning, as the backend reports a refused grant.
const PERMISSION = (id) => ({
  event: 'health.event',
  payload: {
    id,
    sessionId: null,
    level: 'warn',
    code: 'camera-permission-denied',
    message: 'Videorc could not open the camera.',
    permissionPane: 'camera',
    createdAt: '2026-12-10T10:00:00.000Z'
  },
  wait: 800
})
const ROOM_ON = { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 1200 }
const ROOM_OFF = { cmd: ['gallery-seed-show-stage', { kind: 'none' }], optional: true, wait: 600 }

export const SCENARIOS = [
  {
    // P062, P063, P069, P071, P072: the page at rest.
    id: 'h-open',
    open: HEALTH,
    steps: [],
    expect: [
      'Checks',
      'Is anything wrong right now?',
      /^Show all checks \(\d+\)$/,
      'Support bundle'
    ],
    close: []
  },
  {
    // P069: every check, then Show fewer checks.
    id: 'h-all-checks',
    open: HEALTH,
    steps: [{ click: { id: 'health-show-checks' }, wait: 600 }],
    expect: ['Show fewer checks'],
    close: [{ click: { id: 'health-show-checks' }, wait: 400 }]
  },
  {
    // P064, P065: a permission warning names the grant, when it was asked, and its fix.
    id: 'h-permission',
    open: HEALTH,
    steps: [CAMERA_DENIED, PERMISSION('proof-permission-1')],
    expect: ['Camera needs permission', 'Dismiss'],
    close: [],
    finally: [GRANTS_BACK]
  },
  {
    // P066: Dismiss hides the warning.
    id: 'h-permission-dismissed',
    open: HEALTH,
    // A new event each look: a dismissed one stays dismissed.
    steps: [
      CAMERA_DENIED,
      PERMISSION('proof-permission-2'),
      { click: { name: 'Dismiss' }, wait: 600 }
    ],
    expect: ['Checks'],
    absent: ['Camera needs permission'],
    close: [],
    finally: [GRANTS_BACK]
  },
  {
    // P070: a cloud room's health while it's open.
    id: 'h-cloud-room',
    open: HEALTH,
    steps: [ROOM_ON, STUDIO_TAB, HEALTH_TAB],
    expect: ['Cloud room'],
    close: [],
    finally: [ROOM_OFF]
  },
  { id: 'h-overview', open: HEALTH, ...GROUP('overview') },
  { id: 'h-start-stop', open: HEALTH, ...GROUP('start-and-stop') },
  { id: 'h-connection', open: HEALTH, ...GROUP('app-connection') },
  { id: 'h-preview', open: HEALTH, ...GROUP('preview') },
  { id: 'h-encoder', open: HEALTH, ...GROUP('recording-and-encoder') },
  { id: 'h-system', open: HEALTH, ...GROUP('system-and-sources') },
  { id: 'h-pipeline', open: HEALTH, ...GROUP('pipeline') },
  { id: 'h-recording-log', open: HEALTH, ...GROUP('recording-log') },
  { id: 'h-app-log', open: HEALTH, ...GROUP('app-log') }
]

const control = (row, title, states, label, role = 'button', id) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role,
  ...(id ? { id } : {})
})
const text = (row, title, states, label, id) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role: null,
  ...(id ? { id } : {})
})
// A group: its disclosure (named by its title and meta) and its first row's words.
const group = (row, title, state, id, label, first) => [
  control(row, `Group "${title}"`, [state], label, 'button', `toggle-${id}`),
  text(row, `"${title}": first row`, [state], '.', first ?? `${id}-0/title`)
]

export const ROWS = [
  text('P062', 'Section "Checks"', ['h-open'], '^Checks$'),
  text('P062', '"Is anything wrong right now?"', ['h-open'], '^Is anything wrong right now\\?$'),
  text('P063', 'Verdict alert', ['h-open'], '^Everything looks healthy$'),
  text('P064', '"Camera needs permission"', ['h-permission'], '^Camera needs permission$'),
  text('P064', 'When it was asked', ['h-permission'], 'Last asked at', 'permission-camera/detail'),
  control(
    'P065',
    'Fix button',
    ['h-permission'],
    '^(Allow…|Reopen Videorc|Open Windows Settings…)$'
  ),
  control('P066', '"Dismiss"', ['h-permission'], '^Dismiss$'),
  control('P069', '"Show all checks (N)"', ['h-open'], '^Show all checks \\(\\d+\\)$'),
  control('P069', '"Show fewer checks"', ['h-all-checks'], '^Show fewer checks$'),
  text('P070', 'Section "Cloud room"', ['h-cloud-room'], '^Cloud room$'),
  text(
    'P070',
    'Program preview note',
    ['h-cloud-room'],
    '^The program preview is drawn on this computer'
  ),
  text('P071', 'Section "Support bundle"', ['h-open'], '^Support bundle$'),
  text('P071', 'Its description', ['h-open'], '^Redacted logs and Health'),
  control('P071', '"Export support bundle"', ['h-open'], '^Export support bundle$'),
  control('P072', 'Collapsible "Technical details"', ['h-open'], '^Technical details$'),
  ...group('P073', 'Overview', 'h-overview', 'overview', '^Overview'),
  ...group('P074', 'Start and stop', 'h-start-stop', 'start-and-stop', '^Start and stop'),
  ...group('P075', 'App connection', 'h-connection', 'app-connection', '^App connection'),
  ...group('P076', 'Preview', 'h-preview', 'preview', '^Preview'),
  ...group(
    'P077',
    'Recording and encoder',
    'h-encoder',
    'recording-and-encoder',
    '^Recording and encoder'
  ),
  ...group('P078', 'System and sources', 'h-system', 'system-and-sources', '^System and sources'),
  ...group('P081', 'Pipeline', 'h-pipeline', 'pipeline', '^Pipeline', 'pipeline-empty'),
  ...group(
    'P083',
    'Log of the last recording',
    'h-recording-log',
    'recording-log',
    '^Log of (this|the last) recording',
    'recording-log-log-0/message'
  ),
  ...group('P084', 'App log', 'h-app-log', 'app-log', '^App log', 'app-log-log-0/message')
]
