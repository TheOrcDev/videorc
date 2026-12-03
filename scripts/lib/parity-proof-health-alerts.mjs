// macOS parity proof for slice B of the 2026-12-03 "ticked but not built" lines
// (evidence/macos-ticks-not-built/RESULT.md): Health's "Alerts" group (P082), every watchdog
// alert of the log's session with when it opened and cleared.
//
// Fake data only: the debug `health-alerts-parity-seed` hands the page `watchdog-*` health
// events for the log's session, as `sessions.healthEvents.list` would answer them.
//
//   pnpm proof:parity --build <dir> --area slice-b \
//     --scenarios scripts/lib/parity-proof-health-alerts.mjs --rows scripts/lib/parity-proof-health-alerts.mjs

const HEALTH = { tab: 'diagnostics' }
const SEED = {
  cmd: [
    'health-alerts-parity-seed',
    {
      clear: true,
      title: 'Friday show',
      events: [
        {
          code: 'watchdog-mic-silent',
          message: 'Your microphone went quiet. Check it is plugged in.',
          createdAt: '2026-12-03T12:04:10Z'
        },
        {
          code: 'watchdog-mic-silent-cleared',
          message: 'Sound is back.',
          createdAt: '2026-12-03T12:05:02Z'
        },
        {
          code: 'watchdog-destination-down',
          message: 'YouTube has been down for 0:20. Videorc keeps trying.',
          createdAt: '2026-12-03T12:06:00Z'
        },
        {
          code: 'session-warning',
          message: 'Not a watchdog event: never a row.',
          createdAt: '2026-12-03T12:06:30Z'
        }
      ]
    }
  ],
  wait: 900
}
const CLEAR = { cmd: ['health-alerts-parity-seed', { clear: true }], optional: true }
const DETAILS = { click: { name: 'Technical details' }, wait: 900 }
const ALERTS = { click: { id: 'toggle-alerts' }, wait: 900 }

export const SCENARIOS = [
  {
    // The group, closed: its title and the session it belongs to.
    id: 'b-health-alerts-closed',
    open: HEALTH,
    steps: [SEED, DETAILS],
    expect: ['Alerts, Friday show'],
    // The steps run once per look; each look closes what it opened.
    close: [DETAILS],
    finally: [CLEAR]
  },
  {
    // Opened by its toggle: each alert, then when it opened and cleared or that it is still open.
    id: 'b-health-alerts-open',
    open: HEALTH,
    steps: [
      SEED,
      DETAILS,
      { scroll: { dy: 4000 }, wait: 700 },
      ALERTS,
      { scroll: { dy: 4000 }, wait: 700 }
    ],
    expect: [
      'Alerts, Friday show',
      /^Your microphone went quiet/,
      /^YouTube has been down for 0:20/,
      /\(0:52\)$/,
      /, still open$/
    ],
    close: [
      { scroll: { dy: -6000 }, wait: 400 },
      { scroll: { dy: 4000 }, wait: 500 },
      ALERTS,
      { scroll: { dy: -6000 }, wait: 400 },
      DETAILS
    ],
    finally: [CLEAR]
  },
  {
    // No watchdog event in the session: no group (Electron leaves it out).
    id: 'b-health-alerts-none',
    open: HEALTH,
    steps: [CLEAR, DETAILS],
    close: [DETAILS]
  }
]

export const ROWS = [
  {
    row: 'P082',
    title: 'Group "Alerts" (watchdog alert history for the session)',
    kind: 'control',
    states: ['b-health-alerts-closed', 'b-health-alerts-open'],
    label: '^Alerts, Friday show$',
    role: 'button'
  },
  {
    row: 'P082',
    title: 'Alerts row: the alert and its span',
    kind: 'text',
    states: ['b-health-alerts-open'],
    label: '^Your microphone went quiet, \\d',
    role: null
  }
]
