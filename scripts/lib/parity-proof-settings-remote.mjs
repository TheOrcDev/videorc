// Windows parity proof for Settings → Remote (docs/gpui/parity.md P1407 to P1425): Remote control,
// Phone remote and Agents, their dialogs and their alerts.
//
// Fake data only. The three statuses are backend events the proof pushes (`remote.control.status`,
// `remote.lan.status`, `agents.status`, `agents.activity`), so the backend's own remote control,
// phone listener and agent bridge stay off. The pairing ticket (`remote.lan.pairing.begin`) is a
// mitm answer, so nothing pairs. No switch is pressed (a press would ask the backend), except
// Remote control's while phones are paired, which only asks first and is cancelled. Confirm
// buttons are never pressed, so nothing is removed. Connect is pressed once, against a mitm answer to
// `agents.create`, so no agent token is minted; "Add to …" and Copy are never pressed. A build with
// `videorc-mcp` beside the app has the bridge (the proof places it there), so Connect an agent… opens.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area settings-remote \
//     --scenarios scripts/lib/parity-proof-settings-remote.mjs \
//     --rows scripts/lib/parity-proof-settings-remote.mjs

const REMOTE = { tab: 'settings', subTab: 'remote' }
const ESC = { key: 'Escape', wait: 400 }
const ok = (payload) => ({ ok: true, payload })
const event = (name, payload) => ({ event: name, payload, wait: 600 })

const REMOTE_ON = event('remote.control.status', {
  enabled: true,
  token: 'vrc-proof-0000-1111-2222',
  port: 7438,
  connectedClients: 1,
  discoveryPath: null
})
const REMOTE_OFF = event('remote.control.status', {
  enabled: false,
  token: null,
  port: 0,
  connectedClients: 0,
  discoveryPath: null
})
const PHONE = {
  id: 'proof-phone',
  name: 'Proof Pixel',
  createdAt: '2026-12-01T10:00:00.000Z',
  lastSeenAt: '2026-12-09T10:00:00.000Z',
  connected: false
}
const LAN = (fields) =>
  event('remote.lan.status', {
    enabled: true,
    port: 7450,
    addresses: ['192.168.1.20', '10.0.0.5'],
    devices: [PHONE],
    ...fields
  })
const LAN_ON = LAN({})
const LAN_OFF = event('remote.lan.status', { enabled: false, addresses: [], devices: [] })
const AGENT = { id: 'proof-agent', name: 'Proof Agent', connected: false, lastUsedAt: null }
const AGENTS = (fields) =>
  event('agents.status', { enabled: true, agents: [AGENT], bindErrorKind: null, ...fields })
const AGENTS_ON = AGENTS({})
const AGENTS_OFF = event('agents.status', { enabled: false, agents: [] })
const ACTIVITY = event('agents.activity', {
  id: 'proof-activity-1',
  agentId: 'proof-agent',
  agentName: 'Proof Agent',
  tool: 'switch_scene',
  outcome: 'ok',
  summary: 'Switched to Demo',
  at: '2026-12-10T10:00:00.000Z'
})
const ALL_ON = [REMOTE_ON, LAN_ON, AGENTS_ON]
// Back to the backend's own state (all off) after each state.
const ALL_OFF = [{ mitmClear: true, wait: 100 }, REMOTE_OFF, LAN_OFF, AGENTS_OFF]

// A pairing ticket that expires in 30 minutes, or already has.
const ticket = (expiresAt) =>
  ok({
    url: 'https://192.168.1.20:7450/pair#proof-only',
    address: '192.168.1.20',
    addresses: ['192.168.1.20', '10.0.0.5'],
    expiresAt
  })
const PAIRING = (expiresAt) => ({
  mitm: {
    'remote.lan.pairing.begin': ticket(expiresAt),
    'remote.lan.pairing.cancel': ok({})
  },
  wait: 100
})
const LATER = new Date(Date.now() + 30 * 60_000).toISOString()
const EARLIER = '2026-12-01T10:00:00.000Z'
// While a code shows, the phone status carries its expiry; without one the dialog reads it as
// a phone that just scanned the code, and closes.
const PAIRING_LAN = (expiresAt) => LAN({ pairingExpiresAt: expiresAt })
const PAIR = { click: { name: 'Pair a phone…' }, wait: 1000 }

export const SCENARIOS = [
  {
    // P1407, P1411, P1419: the three switches and their off lines.
    id: 'rm-off',
    open: REMOTE,
    steps: [REMOTE_OFF, LAN_OFF, AGENTS_OFF],
    expect: ['Enable remote control', 'Enable phone remote', 'Let AI agents control Videorc'],
    close: [],
    finally: ALL_OFF
  },
  {
    // P1408, P1413, P1417, P1421, P1422, P1423: everything on, a paired phone, an agent and
    // one action.
    id: 'rm-on',
    open: REMOTE,
    steps: [...ALL_ON, ACTIVITY],
    expect: ['Pairing token', 'Pair a phone…', 'Proof Pixel', 'Connect an agent…', 'Proof Agent'],
    close: [],
    finally: ALL_OFF
  },
  {
    // P1423: an agent and no actions yet.
    id: 'rm-no-actions',
    open: REMOTE,
    steps: ALL_ON,
    expect: ['No actions yet.'],
    close: [],
    finally: ALL_OFF
  },
  {
    // P1409: New token → Regenerate asks first (cancelled).
    id: 'rm-regenerate',
    open: REMOTE,
    steps: [...ALL_ON, { click: { name: 'Regenerate' }, wait: 800 }],
    expect: ['Regenerate the pairing token?', 'Regenerate token'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1410: turning Remote control off with a phone paired asks first (cancelled).
    id: 'rm-off-confirm',
    open: REMOTE,
    steps: [...ALL_ON, { click: { id: 'remote-control' }, wait: 800 }],
    expect: ['Turn off remote control?', 'Turn off remote control'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1412: no network, so the phone remote can't run.
    id: 'rm-phone-blocked',
    open: REMOTE,
    steps: [REMOTE_ON, LAN({ addresses: [] }), AGENTS_ON],
    expect: [/^No Wi-Fi or Ethernet network found/],
    close: [],
    finally: ALL_OFF
  },
  {
    // P1414, P1415: Pair a phone… with the code hidden, its countdown and the network choice.
    id: 'rm-pair',
    open: REMOTE,
    steps: [...ALL_ON, PAIRING_LAN(LATER), PAIRING(LATER), PAIR],
    expect: ['Pair a phone', 'Show code', /^Expires in /],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1414, P1416: the code shown, and Copy link instead.
    id: 'rm-pair-shown',
    open: REMOTE,
    steps: [
      ...ALL_ON,
      PAIRING_LAN(LATER),
      PAIRING(LATER),
      PAIR,
      { click: { name: 'Show code' }, wait: 600 }
    ],
    expect: ['Pairing QR code', 'Copy link instead'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1414: an expired code offers New code.
    id: 'rm-pair-expired',
    open: REMOTE,
    steps: [...ALL_ON, PAIRING_LAN(EARLIER), PAIRING(EARLIER), PAIR],
    expect: ['This code expired.', 'New code'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1418: Rename phone (cancelled).
    id: 'rm-phone-rename',
    open: REMOTE,
    // Save waits for a changed name: Tab to the field, then one more letter.
    steps: [
      ...ALL_ON,
      { click: { name: 'Rename…' }, wait: 800 },
      { key: 'Tab', wait: 200 },
      { key: 'End', wait: 100 },
      { key: 'x', wait: 300 }
    ],
    expect: ['Rename phone'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1418: Remove the phone asks first (cancelled). The phone's Remove… is the first one.
    id: 'rm-phone-remove',
    open: REMOTE,
    steps: [...ALL_ON, { click: { name: 'Remove…' }, wait: 800 }],
    expect: ['Remove Proof Pixel?', 'Remove phone'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1422: removing the agent asks first (cancelled).
    id: 'rm-agent-remove',
    open: REMOTE,
    steps: [...ALL_ON, { click: { id: 'NamedInteger("remove-agent", 0)' }, wait: 800 }],
    expect: ['Remove Proof Agent?', 'Remove agent'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1420: the agents' bind error.
    id: 'rm-agents-error',
    open: REMOTE,
    steps: [REMOTE_ON, LAN_ON, AGENTS({ bindErrorKind: 'ports-busy' })],
    expect: [/^Ports 7440 to 7449 are all in use/],
    close: [],
    finally: ALL_OFF
  },
  {
    // P1424: Connect an agent… opens its dialog (cancelled).
    id: 'rm-connect',
    open: REMOTE,
    steps: [...ALL_ON, { click: { name: 'Connect an agent…' }, wait: 1000 }],
    expect: ['Connect an agent', 'Connect'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  },
  {
    // P1425: Connect's second step, with a fake token from the proxy (never shown, copied or added).
    id: 'rm-connect-show',
    open: REMOTE,
    steps: [
      ...ALL_ON,
      {
        mitm: {
          'agents.create': ok({
            token: 'proof-token-not-real',
            agent: { id: 'proof-agent-2', name: 'Proof Desk' }
          })
        }
      },
      { click: { name: 'Connect an agent…' }, wait: 1000 },
      { click: { name: 'Connect', role: 'button' }, wait: 1200 }
    ],
    expect: ['Connect Proof Desk', 'Show token'],
    close: [ESC],
    finally: [ESC, ...ALL_OFF]
  }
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

export const ROWS = [
  control(
    'P1407',
    'Switch "Enable remote control"',
    ['rm-off', 'rm-on'],
    '^Enable remote control$',
    'switch'
  ),
  text('P1407', 'Off line', ['rm-off'], '^Turning this on makes a pairing token'),
  text('P1408', 'Pairing token', ['rm-on'], '^vrc-', 'remote-token-preview'),
  control('P1408', '"Copy"', ['rm-on'], '^Copy$'),
  text('P1408', 'Connected clients', ['rm-on'], '.', 'remote-connected-clients'),
  control('P1409', '"Regenerate"', ['rm-on'], '^Regenerate$'),
  text('P1409', 'New token description', ['rm-on'], '.', 'remote-new-token-description'),
  control('P1409', 'Confirm "Regenerate token"', ['rm-regenerate'], '^Regenerate token$'),
  control('P1409', 'Confirm "Cancel"', ['rm-regenerate'], '^Cancel$'),
  text(
    'P1410',
    'Confirm "Turn off remote control?"',
    ['rm-off-confirm'],
    '^Turn off remote control\\?$'
  ),
  control(
    'P1410',
    'Confirm "Turn off remote control"',
    ['rm-off-confirm'],
    '^Turn off remote control$'
  ),
  control(
    'P1411',
    'Switch "Enable phone remote"',
    ['rm-off', 'rm-on'],
    '^Enable phone remote$',
    'switch'
  ),
  text('P1411', 'Off line', ['rm-off'], '^Turning this on also turns on Remote control'),
  text('P1412', 'Blocked alert', ['rm-phone-blocked'], '^No Wi-Fi or Ethernet network found'),
  control('P1413', '"Pair a phone…"', ['rm-on'], '^Pair a phone…$'),
  text('P1413', 'Phones line', ['rm-on'], '.', 'phone-pair-hint'),
  control('P1414', '"Show code"', ['rm-pair'], '^Show code$'),
  text('P1414', 'Countdown', ['rm-pair'], '^Expires in ', 'pair-expires'),
  text('P1414', 'Expired', ['rm-pair-expired'], '^This code expired\\.$'),
  control('P1414', '"New code"', ['rm-pair-expired'], '^New code$'),
  control('P1415', '"Network"', ['rm-pair'], '^192\\.168\\.1\\.20$', 'radio-button'),
  text('P1415', 'More than one network', ['rm-pair'], '^This computer is on more than one network'),
  control('P1416', '"Copy link instead"', ['rm-pair-shown'], '^Copy link instead$'),
  text('P1417', 'Phone row', ['rm-on'], '^Proof Pixel$'),
  text('P1417', 'Phone activity', ['rm-on'], '.', 'phone-0/activity'),
  control('P1417', '"Rename…"', ['rm-on'], '^Rename…$'),
  control('P1417', '"Remove…"', ['rm-on'], '^Remove…$'),
  control('P1418', 'Dialog "Rename phone": "Save"', ['rm-phone-rename'], '^(Save|Rename)$'),
  text('P1418', 'Confirm "Remove Proof Pixel?"', ['rm-phone-remove'], '^Remove Proof Pixel\\?$'),
  control('P1418', 'Confirm "Remove phone"', ['rm-phone-remove'], '^Remove phone$'),
  control(
    'P1419',
    'Switch "Let AI agents control Videorc"',
    ['rm-off', 'rm-on'],
    '^Let AI agents control Videorc$',
    'switch'
  ),
  text('P1420', 'Bind error alert', ['rm-agents-error'], '^Ports 7440 to 7449 are all in use'),
  control('P1421', '"Connect an agent…"', ['rm-on'], '^Connect an agent…$'),
  text('P1422', 'Your agents: "Proof Agent"', ['rm-on'], '^Proof Agent$'),
  control('P1422', 'Confirm "Remove agent"', ['rm-agent-remove'], '^Remove agent$'),
  text('P1422', 'Confirm "Remove Proof Agent?"', ['rm-agent-remove'], '^Remove Proof Agent\\?$'),
  text('P1422', 'Last action', ['rm-on'], '.', 'agent-0/last-action'),
  text('P1423', 'Activity detail', ['rm-on'], '.', 'activity-0/detail'),
  control('P1423', 'Select "Activity from"', ['rm-on'], '^Activity from$', 'combo-box'),
  text('P1423', '"No actions yet."', ['rm-no-actions'], '^No actions yet\\.$'),
  control('P1424', 'Dialog "Connect an agent": "Name"', ['rm-connect'], '^Name$', 'text-input'),
  control('P1424', '"App"', ['rm-connect'], '^App$', 'combo-box'),
  control('P1424', '"Connect"', ['rm-connect'], '^Connect$'),
  control('P1424', '"Cancel"', ['rm-connect'], '^Cancel$'),
  text('P1425', 'Dialog "Connect Proof Desk"', ['rm-connect-show'], '^Connect Proof Desk$'),
  control('P1425', '"Show token"', ['rm-connect-show'], '^Show token$'),
  control('P1425', '"Copy"', ['rm-connect-show'], '^Copy$'),
  control('P1425', '"Add to Claude Desktop"', ['rm-connect-show'], '^Add to Claude Desktop$'),
  control('P1425', '"Done"', ['rm-connect-show'], '^Done$')
]
