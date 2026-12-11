// macOS parity proof for slice Q of the 2026-12-03 "ticked but not built" lines: first run's
// "Where you stream" step: "Sign in…" (P1482), YouTube's consent first (P1485), the browser
// wait with "Copy link" and "Cancel" (P1484), and "Authorize X Live…" (P1483).
//
// Fake data only, and no provider page ever opens: the debug `os-integration-parity-seed`
// captures every page the app would open (`interceptUrls`); the X account and X Live's
// "needs authorization" are the debug `studio-destinations-parity-seed`'s.
//
//   pnpm proof:parity --build <dir> --area slice-q \
//     --scenarios scripts/lib/parity-proof-first-run-destinations.mjs \
//     --rows scripts/lib/parity-proof-first-run-destinations.mjs

const STUDIO = { tab: 'studio' }
const OPEN_STEP = {
  cmd: ['open-tab', { ...STUDIO, dialog: 'first-run', step: 'destinations', goal: 'stream' }],
  wait: 1200
}
const CAPTURE_URLS = { cmd: ['os-integration-parity-seed', { interceptUrls: true }], wait: 200 }
const READY = ['youtube', 'twitch', 'kick', 'x'].map((platform) => ({
  platform,
  ready: true,
  clientIdSource: 'smoke'
}))
const X_NEEDS_APPROVAL = {
  cmd: [
    'studio-destinations-parity-seed',
    {
      credentials: READY,
      accounts: [
        {
          id: 'x-1',
          platform: 'x',
          accountId: 'x-1',
          accountLabel: '@grum',
          status: 'connected'
        }
      ],
      xCapability: { state: 'needs-authorization', nativeAvailable: false, message: '' },
      // The sign-in page the app gets back: fake, captured, never opened, no provider asked.
      oauthStartUrl: 'https://example.invalid/oauth/sign-in'
    }
  ],
  wait: 900
}
const CLEAR = [
  { cmd: ['studio-destinations-parity-seed', { clear: true }], optional: true },
  { cmd: ['os-integration-parity-seed', { clear: true }], optional: true }
]
// A waiting sign-in outlives the look, so each look cancels it before the next one.
const CANCEL_WAIT = { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 500 }
const LEAVE = [
  { click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 400 },
  { cmd: ['open-tab', STUDIO], optional: true, wait: 300 }
]

export const SCENARIOS = [
  {
    // P1481-P1483: the rows; X connected with X Live waiting for approval.
    id: 'q-destinations-rows',
    open: STUDIO,
    steps: [CAPTURE_URLS, X_NEEDS_APPROVAL, OPEN_STEP],
    expect: ['Twitch: Sign in…', 'Authorize X Live…'],
    close: LEAVE,
    finally: CLEAR
  },
  {
    // P1485: YouTube's Sign in… asks for consent first.
    id: 'q-youtube-consent',
    open: STUDIO,
    steps: [
      CAPTURE_URLS,
      X_NEEDS_APPROVAL,
      OPEN_STEP,
      { click: { name: 'YouTube: Sign in…' }, wait: 1000 },
      { click: { id: 'youtube-consent-agree' }, wait: 600 }
    ],
    expect: ['Continue to Google'],
    close: [{ click: { name: 'Cancel' }, opt: true, wait: 400 }, ...LEAVE],
    finally: CLEAR
  },
  {
    // P1482 + P1484: Twitch's Sign in… starts the browser sign-in (its page captured, never
    // opened); the row waits with Copy link and Cancel in place of its button.
    id: 'q-sign-in-waiting',
    open: STUDIO,
    steps: [
      CAPTURE_URLS,
      X_NEEDS_APPROVAL,
      OPEN_STEP,
      { click: { name: 'Twitch: Sign in…' }, wait: 2500 }
    ],
    expect: ['Waiting for your browser…', 'Copy link', 'Cancel'],
    close: [CANCEL_WAIT, ...LEAVE],
    finally: CLEAR
  },
  {
    // P1484's Copy link: the page goes to the clipboard and the button says so (the
    // clipboard is put back after the state).
    id: 'q-sign-in-copied',
    open: STUDIO,
    preserveClipboard: true,
    steps: [
      CAPTURE_URLS,
      X_NEEDS_APPROVAL,
      OPEN_STEP,
      { click: { name: 'Twitch: Sign in…' }, wait: 2500 },
      { click: { name: 'Copy link' }, wait: 900 }
    ],
    expect: ['Copied'],
    close: [CANCEL_WAIT, ...LEAVE],
    finally: CLEAR
  },
  {
    // P1484's Cancel: the button comes back.
    id: 'q-sign-in-cancelled',
    open: STUDIO,
    steps: [
      CAPTURE_URLS,
      X_NEEDS_APPROVAL,
      OPEN_STEP,
      { click: { name: 'Twitch: Sign in…' }, wait: 2500 },
      { click: { name: 'Cancel' }, wait: 900 }
    ],
    expect: ['Twitch: Sign in…'],
    close: LEAVE,
    finally: CLEAR
  },
  {
    // P1483's effect: Authorize X Live… gets X's approval page (the seed's fake one: X is not
    // asked) and opens it (captured, never opened), saying so in a toast.
    id: 'q-authorize-x-live',
    open: STUDIO,
    steps: [
      CAPTURE_URLS,
      X_NEEDS_APPROVAL,
      OPEN_STEP,
      { click: { name: 'Authorize X Live…' }, wait: 2500 }
    ],
    // Its effect isn't in the main window's tree: the page goes to the capture
    // (`os-integration-parity-seed` answers `openedUrls`) and "Approve X Live in your browser"
    // to the notifications list (`notifications-state`); see Q/p1483-authorize-x-live-effect.md.
    close: LEAVE,
    finally: CLEAR
  }
]

export const ROWS = [
  {
    row: 'P1482',
    title: '"Sign in…"',
    kind: 'control',
    states: ['q-destinations-rows', 'q-sign-in-cancelled'],
    label: '^Twitch: Sign in…$',
    role: 'button'
  },
  {
    row: 'P1483',
    title: '"Authorize X Live…"',
    kind: 'control',
    states: ['q-destinations-rows'],
    label: '^Authorize X Live…$',
    role: 'button'
  },
  {
    row: 'P1484',
    title: 'Pending "Waiting for your browser…" + "Copy link" + "Cancel"',
    kind: 'control',
    states: ['q-sign-in-waiting'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P1485',
    title: 'YouTube consent "Connect YouTube to Videorc"',
    kind: 'control',
    states: ['q-youtube-consent'],
    label: '^Continue to Google$',
    role: 'button'
  }
]
