// Parity proof scenarios and rows for Library → Local (P1319-P1351): the page key, tabs and header, the toolbar
// (Filter, Sort, search, Import…, Open Studio), the selection bar, the partial notice and its Load all, the empty
// states, the table (header, rows, checkboxes, badges, Play, the footer) and the row menu with its Rename and Delete
// questions.
//
//   pnpm proof:parity --mitm --build <dir> --area library-local \
//     --scenarios scripts/lib/parity-proof-library-local.mjs \
//     --rows scripts/lib/parity-proof-library-local.mjs --out <records dir>
//
// Fake recordings only: `sessions.list` and `sessions.storage` are answered by the backend proxy (`--mitm`), their
// files paths that don't exist, so nothing on disk is read, renamed, copied or deleted. The Library reads its list again
// when a capture ends, so a pushed `recording.status` (recording, then idle; nothing records) makes it read the fake
// list. Every question is cancelled, never answered; no menu item but Rename… and Delete is pressed. Load all and Load
// more are never pressed (the fake list always has more). No sound plays.
//
// `library-free-space` plants a chosen recordings folder (an empty folder in the temp directory, by a pushed
// `ui.settings.changed`, as `parity-proof-output-folder.mjs`) for the footer's free space, and takes it away again.

import { mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const LIBRARY = { tab: 'library' }
const NOW = Date.UTC(2026, 11, 9, 12, 0, 0)

function recording(n, title, extra = {}) {
  const started = new Date(NOW - n * 86_400_000)
  return {
    id: `proof-rec-${n}`,
    title,
    startedAt: started.toISOString(),
    endedAt: new Date(started.getTime() + 300_000).toISOString(),
    status: 'completed',
    mode: 'record',
    outputPath: `C:\\nonexistent\\videorc-proof\\proof-rec-${n}.mp4`,
    mp4Path: `C:\\nonexistent\\videorc-proof\\proof-rec-${n}.mp4`,
    container: 'mp4',
    durationMs: 300_000,
    fileSizeBytes: 52_428_800,
    healthEventCount: 0,
    sessionLogCount: 0,
    aiArtifactCount: 0,
    commentCount: 0,
    ...extra
  }
}

const RECORDINGS = [
  // P1349: repaired, so Restore original is there.
  recording(1, 'Proof talk', {
    sceneLabel: 'Screen + Camera',
    qualityStatus: {
      status: 'repaired',
      path: 'C:\\nonexistent\\proof-rec-1.mp4',
      interpolated: false
    }
  }),
  // P1340, P1346: livestreamed with chat; P1333 its quality warning.
  recording(2, 'Proof stream', {
    mode: 'record+stream',
    commentCount: 12,
    qualityStatus: {
      status: 'not-hundred-percent',
      path: 'C:\\nonexistent\\proof-rec-2.mp4',
      reasons: ['Proof: three frames dropped.'],
      needs_attention: true
    }
  }),
  // P1333: a separate source take's role.
  recording(3, 'Proof screen take', { takeId: 'proof-take-1', recordingRole: 'screen' }),
  // P1333: a cleaned copy.
  recording(4, 'Proof cleaned', {
    processingKind: 'noise-cleanup',
    sourceTitle: 'Proof talk',
    derivedFromSessionId: 'proof-rec-1'
  }),
  // P1333, P1345: an MKV whose MP4 export failed.
  recording(5, 'Proof MKV', {
    outputPath: 'C:\\nonexistent\\videorc-proof\\proof-rec-5.mkv',
    mp4Path: undefined,
    container: 'mkv',
    finalizationState: 'failed',
    finalizationError: 'Proof: the MP4 export stopped.'
  })
]

const LIST = { ok: true, payload: { items: RECORDINGS, nextCursor: 'proof-more' } }
const EMPTY = { ok: true, payload: { items: [] } }
const STORAGE = { ok: true, payload: { count: 7, totalBytes: 367_001_600 } }

// A capture that starts and ends: the Library reads its list again.
const REREAD = [
  {
    event: 'recording.status',
    payload: {
      state: 'recording',
      sessionId: 'proof-reread',
      startedAt: new Date(NOW).toISOString(),
      durationMs: 0
    },
    wait: 400
  },
  { event: 'recording.status', payload: { state: 'idle' }, wait: 1500 }
]
const FAKE_LIST = [
  { mitm: { 'sessions.list': LIST, 'sessions.storage': STORAGE }, wait: 100 },
  ...REREAD
]

const FOLDER = join(tmpdir(), 'videorc-proof-recordings')
mkdirSync(FOLDER, { recursive: true })
// The stored folder put and taken away as another window's write; the revision is the clock's, so each push is past
// the store's last.
const FOLDER_KEY = 'videorc.recordingsFolder'
const CHOOSE_FOLDER = (chosen) => ({
  run: async ({ mitm, sleep }) => {
    await mitm.push('ui.settings.changed', {
      revision: Date.now(),
      put: chosen
        ? {
            [FOLDER_KEY]: JSON.stringify({ path: FOLDER, displayName: 'videorc-proof-recordings' })
          }
        : {},
      delete: chosen ? [] : [FOLDER_KEY]
    })
    await sleep(800)
  }
})

const SEARCH = (value) => ({
  cmd: ['ui-set-value', { role: 'text-input', label: 'Search recordings', value }],
  wait: 600
})
const CLEAR_SEARCH = { ...SEARCH(''), optional: true }
const MENU = (n) => ({ click: { id: `actions-proof-rec-${n}/trigger` }, wait: 500 })
const CLOSE_MENU = [{ key: 'Escape', wait: 300 }]
const CANCEL = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 400 },
  { key: 'Escape', wait: 300 }
]
const CLEAR_PICKS = { click: { name: 'Clear selection', role: 'button' }, opt: true, wait: 300 }

export const SCENARIOS = [
  {
    // P1319-P1326, P1330-P1333, P1336-P1338.
    id: 'library-rows',
    open: LIBRARY,
    steps: FAKE_LIST,
    close: []
  },
  {
    // P1328: a search over a partial list says so, with Load all.
    id: 'library-partial-search',
    open: LIBRARY,
    steps: [SEARCH('Proof')],
    close: [CLEAR_SEARCH],
    finally: [CLEAR_SEARCH]
  },
  {
    // P1329: no match, and its clear button.
    id: 'library-no-match',
    open: LIBRARY,
    steps: [SEARCH('zzzz-no-match')],
    close: [CLEAR_SEARCH],
    finally: [CLEAR_SEARCH]
  },
  {
    // P1327, P1331: a row's checkbox brings the selection bar.
    id: 'library-one-picked',
    open: LIBRARY,
    steps: [CLEAR_PICKS, { click: { id: 'pick-proof-rec-3' }, wait: 500 }],
    close: [CLEAR_PICKS],
    finally: [CLEAR_PICKS]
  },
  {
    // P1335: Ctrl+A in the list picks every row in view.
    id: 'library-all-picked',
    open: LIBRARY,
    steps: [
      CLEAR_PICKS,
      { click: { id: 'session-proof-rec-1' }, wait: 400 },
      { key: 'a', mods: ['cmd'], wait: 500 }
    ],
    close: [CLEAR_PICKS],
    finally: [CLEAR_PICKS]
  },
  {
    // P1339, P1342-P1344, P1347-P1350: the menu of a repaired recording.
    id: 'library-menu-repaired',
    open: LIBRARY,
    menuWalk: 18,
    steps: [MENU(1)],
    close: CLOSE_MENU,
    finally: CLOSE_MENU
  },
  {
    // P1340, P1346: a livestream's menu.
    id: 'library-menu-stream',
    open: LIBRARY,
    menuWalk: 18,
    steps: [MENU(2)],
    close: CLOSE_MENU,
    finally: CLOSE_MENU
  },
  {
    // P1345: an MKV whose MP4 failed.
    id: 'library-menu-mkv',
    open: LIBRARY,
    menuWalk: 18,
    steps: [MENU(5)],
    close: CLOSE_MENU,
    finally: CLOSE_MENU
  },
  {
    // P1347: Rename… asks for the new name.
    id: 'library-rename-dialog',
    open: LIBRARY,
    steps: [MENU(1), { click: { name: 'Rename…', role: 'menu-item' }, wait: 600 }],
    close: CANCEL,
    finally: CANCEL
  },
  {
    // P1351: Delete asks first.
    id: 'library-delete-question',
    open: LIBRARY,
    steps: [MENU(1), { click: { name: 'Delete', role: 'menu-item' }, wait: 600 }],
    close: CANCEL,
    finally: CANCEL
  },
  {
    // P1337: with a chosen recordings folder, the footer adds its free space.
    id: 'library-free-space',
    open: LIBRARY,
    steps: [CHOOSE_FOLDER(true), ...FAKE_LIST],
    close: [CHOOSE_FOLDER(false)],
    finally: [CHOOSE_FOLDER(false)]
  },
  {
    // P1329: no recordings at all. Last: it leaves the empty list behind.
    id: 'library-empty',
    open: LIBRARY,
    steps: [
      { mitm: { 'sessions.list': EMPTY, 'sessions.storage': STORAGE }, wait: 100 },
      ...REREAD
    ],
    close: [],
    finally: [{ mitmClear: true, wait: 100 }, ...REREAD]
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
const ROWS_STATE = ['library-rows']
// A menu item is reached by arrows from its menu (WAI-ARIA menu), the menu's trigger by Tab.
const item = (row, title, states, label) => ({
  row,
  title,
  kind: 'menu-item',
  states,
  label,
  role: 'menu-item',
  trigger: { state: 'library-rows', label: 'Session actions' }
})

export const ROWS = [
  control('P1319', 'Page key (sidebar "Library")', ROWS_STATE, '^Library$', 'button', {
    id: 'Shell::library'
  }),
  text('P1319', 'Page key hint "Ctrl+0"', ROWS_STATE, '^Ctrl\\+0$'),
  control('P1320', 'Tab "Local"', ROWS_STATE, '^Local$', 'tab'),
  control('P1320', 'Tab "Cloud"', ROWS_STATE, '^Cloud$', 'tab'),
  text('P1321', 'Header "Library"', ROWS_STATE, '^Library$', 'heading'),
  control('P1322', '"Filter" select', ROWS_STATE, '^Filter$', 'combo-box'),
  control('P1323', '"Sort" select', ROWS_STATE, '^Sort$', 'combo-box'),
  control('P1324', '"Search recordings…"', ROWS_STATE, '^Search recordings$', 'text-input'),
  control('P1325', '"Import…"', ROWS_STATE, '^Import…$', 'button'),
  control('P1326', '"Open Studio"', ROWS_STATE, '^Open Studio$', 'button'),
  text('P1327', 'Selection bar count', ['library-one-picked'], '^1 selected$'),
  control('P1327', 'Selection bar "Delete"', ['library-one-picked'], '^Delete$', 'button', {
    id: 'library-delete-selected'
  }),
  control(
    'P1327',
    'Selection bar "Clear selection"',
    ['library-one-picked'],
    '^Clear selection$',
    'button'
  ),
  text(
    'P1328',
    'Partial notice',
    ['library-partial-search'],
    '^Searched the 5 newest recordings\\.$'
  ),
  control('P1328', '"Load all"', ['library-partial-search'], '^Load all$', 'button'),
  text('P1329', '"No recordings yet"', ['library-empty'], '^No recordings yet$'),
  text('P1329', '"No recordings match"', ['library-no-match'], '^No recordings match$'),
  control('P1329', '"Clear search"', ['library-no-match'], '^Clear search$', 'button'),
  control(
    'P1330',
    '"Select all recordings in view"',
    ROWS_STATE,
    '^Select all recordings in view$',
    'check-box'
  ),
  text('P1330', 'Column headers', ROWS_STATE, null, null, {
    label: undefined,
    words: ['Name', 'Scene', 'Duration', 'Size', 'File', 'Actions']
  }),
  control('P1331', 'Row checkbox "Select {title}"', ROWS_STATE, '^Select Proof talk$', 'check-box'),
  text('P1333', 'Quality warning', ROWS_STATE, '^Quality issues$'),
  text('P1333', 'Role badge ("Screen")', ROWS_STATE, '^Screen$', 'label'),
  text('P1333', '"Noise cleaned"', ROWS_STATE, '^Noise cleaned$'),
  text('P1333', 'Status ("MP4 failed")', ROWS_STATE, '^MP4 failed$'),
  // The list holds focus and names its active row (aria-activedescendant), so the row has no focus action of its own.
  text('P1334', 'Row (click selects)', ROWS_STATE, '^Proof talk$', 'list-item'),
  text('P1335', 'Ctrl+A picks every row in view', ['library-all-picked'], '^5 selected$'),
  control('P1336', '"Play recording"', ROWS_STATE, '^Play recording$', 'button', {
    id: 'play-proof-rec-1'
  }),
  text('P1337', 'Footer storage line', ROWS_STATE, '^7 recordings · 350 MB$'),
  text(
    'P1337',
    "Footer storage line with a chosen folder's free space",
    ['library-free-space'],
    '^7 recordings · 350 MB · [0-9.]+ (KB|MB|GB|TB) free$'
  ),
  control('P1337', '"Load more"', ROWS_STATE, '^Load more$', 'button'),
  control('P1338', '"Session actions"', ROWS_STATE, '^Session actions$', 'button', {
    id: 'actions-proof-rec-1/trigger'
  }),
  item('P1339', 'Menu "Play"', ['library-menu-repaired'], '^Play$'),
  item('P1340', 'Menu "Sidekick report"', ['library-menu-stream'], '^Sidekick report'),
  item('P1341', 'Menu "Make a clean cut…"', ['library-menu-repaired'], '^Make a clean cut…'),
  item('P1342', 'Menu "Markers"', ['library-menu-repaired'], '^Markers'),
  item('P1343', 'Menu "Show in Explorer"', ['library-menu-repaired'], '^Show in Explorer'),
  item('P1344', 'Menu noise cleanup', ['library-menu-repaired'], '^Reduce noise'),
  item('P1345', 'Menu "Retry MP4 export"', ['library-menu-mkv'], '^Retry MP4 export'),
  item(
    'P1346',
    'Menu "Open in Stream Manager"',
    ['library-menu-stream'],
    '^Open in Stream Manager'
  ),
  item('P1347', 'Menu "Rename…"', ['library-menu-repaired'], '^Rename…'),
  text('P1347', 'Dialog "Rename recording"', ['library-rename-dialog'], '^Rename recording$'),
  control('P1347', 'Dialog "Rename"', ['library-rename-dialog'], '^Rename$', 'button'),
  control('P1347', 'Dialog "Cancel"', ['library-rename-dialog'], '^Cancel$', 'button'),
  item('P1348', 'Menu "Duplicate"', ['library-menu-repaired'], '^Duplicate'),
  item('P1349', 'Menu "Check quality"', ['library-menu-repaired'], '^Check quality'),
  item('P1349', 'Menu "Restore original"', ['library-menu-repaired'], '^Restore original'),
  item('P1350', 'Menu "Delete"', ['library-menu-repaired'], '^Delete'),
  text(
    'P1351',
    'Confirm "Move this recording to the Recycle Bin?"',
    ['library-delete-question'],
    '^Move this recording to the Recycle Bin\\?$'
  ),
  control(
    'P1351',
    '"Move to Recycle Bin"',
    ['library-delete-question'],
    '^Move to Recycle Bin$',
    'button'
  )
]
