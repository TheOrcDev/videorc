// Parity proof scenarios and rows for the Studio Watchdog alert cards (P176-P182).
// Uses the debug-only allowlisted `studio-watchdog-seed` smoke command with fake data.

const CLOUD_ALERT = {
  id: 'smoke-watchdog-cloud',
  check: 'destination-down',
  severity: 'critical',
  state: 'open',
  since: '2026-11-29T12:00:00Z',
  title: 'YouTube stream stopped',
  detail: 'No video reached YouTube for 20s.',
  source: 'cloud',
  platform: 'youtube',
  targetId: 'target-yt-1',
  fixes: [
    { kind: 'reconnect-destination', label: 'Reconnect' },
    { kind: 'open-health', label: 'Open Health' }
  ]
}

const MIC_MUTED_ALERT = {
  id: 'smoke-watchdog-mic',
  check: 'mic-muted',
  severity: 'warning',
  state: 'open',
  since: '2026-11-29T12:00:05Z',
  title: 'Microphone is muted',
  detail: 'You have been muted for 30s.',
  source: 'desktop',
  fixes: [{ kind: 'unmute', label: 'Unmute' }]
}

const SEEN_ALERT = {
  ...CLOUD_ALERT,
  state: 'acknowledged'
}

const clearWatchdog = [{ key: 'Escape' }, { cmd: ['studio-watchdog-seed', { alerts: [] }] }]

export const SCENARIOS = [
  {
    id: 'watchdog-cards',
    steps: [{ cmd: ['studio-watchdog-seed', { alerts: [CLOUD_ALERT, MIC_MUTED_ALERT] }] }],
    finally: clearWatchdog
  },
  {
    id: 'watchdog-kebab',
    steps: [
      { cmd: ['studio-watchdog-seed', { alerts: [CLOUD_ALERT, MIC_MUTED_ALERT] }] },
      { click: { name: 'More for YouTube stream stopped' } }
    ],
    menuWalk: 2,
    finally: clearWatchdog
  },
  {
    id: 'watchdog-seen',
    steps: [{ cmd: ['studio-watchdog-seed', { alerts: [SEEN_ALERT] }] }],
    finally: clearWatchdog
  }
]

export const ROWS = [
  {
    row: 'P176',
    title: 'Card (critical/warning/notice tone)',
    kind: 'text',
    states: ['watchdog-cards'],
    label: '^YouTube stream stopped$',
    role: 'alert'
  },
  {
    row: 'P177',
    title: 'Kebab "Snooze 10 min"',
    kind: 'menu-item',
    states: ['watchdog-kebab'],
    label: '^Snooze 10 min$',
    role: 'menu-item',
    trigger: { state: 'watchdog-cards', label: 'More for YouTube stream stopped' }
  },
  {
    row: 'P178',
    title: '"Source: Videorc Cloud"',
    kind: 'text',
    states: ['watchdog-cards'],
    label: '^Source: Videorc Cloud$',
    role: null
  },
  {
    row: 'P179',
    title: 'Primary fix button',
    kind: 'control',
    states: ['watchdog-cards'],
    label: '^Reconnect$',
    role: 'button'
  },
  {
    row: 'P180',
    title: 'Extra fix buttons',
    kind: 'control',
    states: ['watchdog-cards'],
    label: '^Open Health$',
    role: 'button'
  },
  {
    row: 'P181',
    title: '"Got it" / "Seen"',
    kind: 'control',
    states: ['watchdog-cards', 'watchdog-seen'],
    label: '^(Got it|Seen)$',
    role: 'button'
  },
  {
    row: 'P182',
    title: '"I meant to"',
    kind: 'control',
    states: ['watchdog-cards'],
    label: '^I meant to$',
    role: 'button'
  }
]
