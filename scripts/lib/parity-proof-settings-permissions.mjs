// Windows parity proof for Settings → Permissions (docs/gpui/parity.md P1398-P1400): "System access" with Refresh,
// each access row (its name, status, what it is for, and its button when there is one), and "Change a permission"
// with "Open Windows Settings…".
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area settings-permissions \
//     --scenarios scripts/lib/parity-proof-settings-permissions.mjs \
//     --rows scripts/lib/parity-proof-settings-permissions.mjs
//
// Read-only: the access this PC has, then a denied camera from the debug `os-integration-2-parity-seed`
// `permissionsOverride` (cleared after). No button is pressed, so no Windows Settings page opens and nothing is asked.

const PERMISSIONS = { tab: 'settings', subTab: 'permissions' }
const UP = { scroll: { dy: -5000 }, wait: 300 }

const SEED = 'os-integration-2-parity-seed'
const CLEAR = { cmd: [SEED, { clear: true }], optional: true, wait: 300 }

export const SCENARIOS = [
  { id: 'pm-page', open: PERMISSIONS, steps: [], close: [], finally: [UP] },
  // P1399: a row that is off shows its status, why, and its button.
  {
    id: 'pm-denied',
    open: PERMISSIONS,
    steps: [
      CLEAR,
      { cmd: [SEED, { permissionsOverride: { camera: 'denied' } }], wait: 600 },
      {
        check: {
          has: [{ role: 'button', label: 'Camera: Open Windows Settings…' }],
          timeoutMs: 4000
        }
      }
    ],
    close: [],
    finally: [CLEAR, UP]
  }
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

const PAGE = ['pm-page']

export const ROWS = [
  text('P1398', 'Section "System access"', PAGE, '^System access$', 'heading'),
  control('P1398', '"Refresh"', PAGE, '^Refresh$', 'button'),
  text('P1399', 'The "Microphone" row', PAGE, '^Microphone$'),
  text('P1399', 'The "Camera" row', PAGE, '^Camera$'),
  text('P1399', "A row's status", PAGE, '^(Ready|Granted)$'),
  text('P1399', 'What a row is for', PAGE, '^Record your displays and app windows\\.$'),
  text('P1399', "A denied row's status", ['pm-denied'], '^Not granted$'),
  text(
    'P1399',
    'Why it is off',
    ['pm-denied'],
    '^In Windows Settings → Privacy & security → Camera'
  ),
  control('P1399', 'Its button', ['pm-denied'], '^Camera: Open Windows Settings…$', 'button'),
  text('P1400', '"Change a permission"', PAGE, '^Change a permission$', 'group'),
  control('P1400', '"Open Windows Settings…"', PAGE, '^Open Windows Settings…$', 'button')
]
