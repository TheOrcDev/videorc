// Parity proof scenarios and rows for Avatar → My avatars (P1055-P1076, the lines not proved yet on Windows): the
// section and its sync spinner, New avatar…, the invitation, the local-only and picked-elsewhere alerts, the busy line,
// the Official and Made by you galleries, the signed-out, empty and unavailable states, a card's Use, tags and menu,
// the Rename, Edit personality and Delete dialogs, and the section's error.
//
//   pnpm proof:parity --mitm --build <dir> --area avatar-library \
//     --scenarios scripts/lib/parity-proof-avatar-library.mjs \
//     --rows scripts/lib/parity-proof-avatar-library.mjs --out <records dir>
//
// Fake data only: the library (`cohost.library.get`), the persona's picture and the web's allowance are the backend
// proxy's answers (`--mitm`); the page reads them again on `account.changed`. Nothing is used, saved, renamed, edited,
// made Alive, deleted or dismissed: the menus and dialogs are opened and cancelled, and Use, Start, Dismiss, Save to
// my library and Sign in are never pressed.

const AVATAR = { tab: 'avatar' }
const ESC = { key: 'Escape', wait: 400 }
const ok = (payload) => ({ ok: true, payload })
const RELOAD = { event: 'account.changed', payload: {}, wait: 2500 }
const CLEAR = [{ mitmClear: true, wait: 100 }, RELOAD]
const TOP = { scroll: { dy: -5000 }, wait: 300 }
const click = (name, role = 'button', wait = 900) => ({ click: { name, role }, wait })
const opt = (name, role = 'button', wait = 600) => ({ click: { name, role }, opt: true, wait })

const official = (id, slug, name, tagline, alive) => ({
  id,
  slug,
  name,
  kind: 'official',
  tagline,
  alive
})
const OFFICIAL = [
  official('official:golem', 'golem', 'Flint', 'The original. Steady as stone.', 'bundled'),
  official('official:orc', 'orc', 'Golmar', 'Loud, loyal, all horde.', 'none')
]
const mine = (id, name, description, alive = false) => ({
  id,
  name,
  description,
  personality: 'Cheerful and quick.',
  context: '',
  poses: {},
  ...(alive ? { alive: { packId: `pack-${id}`, cellSize: 192 } } : {})
})
const MINE = [
  mine('mine-bot', 'Proof Bot', 'A tidy robot that counts the chat.'),
  mine('mine-cat', 'Proof Cat', 'A cat that naps between streams.', true)
]
const library = (fields) => ({
  signedIn: true,
  official: OFFICIAL,
  mine: MINE,
  activeAvatarId: 'official:golem',
  limit: 30,
  ...fields
})
const answer = (fields, extra = {}) => [
  { mitm: { 'cohost.library.get': ok(library(fields)), ...extra }, wait: 100 },
  RELOAD,
  TOP
]
const state = (id, steps, close = [], fin = CLEAR) => ({
  id,
  open: AVATAR,
  steps: [TOP, ...steps],
  close,
  finally: [...fin, TOP]
})
// The cards sit below the fold: a fixed distance down first.
const MORE = [{ scroll: { dy: 500 }, wait: 500 }, click('More for Proof Bot', 'button', 900)]

export const SCENARIOS = [
  // P1056, P1057, P1058, P1062, P1064, P1066, P1067 (Active): signed out, the default avatar in use.
  state('lib-signed-out', answer({ signedIn: false, mine: null })),
  // P1055: syncing, Made by you still loading.
  state('lib-syncing', answer({ mine: null, busy: { kind: 'sync' } })),
  // P1063, P1067 (Alive), P1068: your own avatars.
  state('lib-mine', answer({})),
  // P1069-P1072: a card's menu.
  state('lib-menu', [...answer({}), ...MORE], [ESC]),
  // P1074: Rename.
  state(
    'lib-rename',
    [
      ...answer({}),
      ...MORE,
      click('Rename', 'menu-item', 1000),
      // The page has its own Name field behind the dialog, so the dialog's is reached with Tab.
      { key: 'Tab', wait: 400 },
      { key: 'End', wait: 200 },
      { key: '2', wait: 500 }
    ],
    [opt('Cancel'), ESC]
  ),
  // P1075: Edit personality.
  state(
    'lib-edit',
    [...answer({}), ...MORE, click('Edit personality', 'menu-item', 1000)],
    [opt('Cancel'), ESC]
  ),
  // P1073: Delete asks first.
  state(
    'lib-delete',
    [...answer({}), ...MORE, click('Delete', 'menu-item', 1000)],
    [opt('Cancel'), ESC]
  ),
  // P1065: nothing made yet, and the library that can't load.
  state('lib-empty', answer({ mine: [] })),
  state('lib-unavailable', answer({ mine: null })),
  // P1076: a failed sync.
  state(
    'lib-error',
    answer({ error: { code: 'network', message: 'Proof: the library could not sync.' } })
  ),
  // P1060: moves downloading.
  state('lib-busy', answer({ busy: { kind: 'alive-download', avatarId: 'official:orc' } })),
  // P1061: picked on videorc.com.
  state('lib-elsewhere', answer({ serverActiveAvatarId: 'official:orc' })),
  // P1059: the avatar in use is only on this computer.
  state(
    'lib-local',
    answer(
      { mine: [], activeAvatarId: null },
      {
        'cohost.settings.get': { patch: { persona: { images: { idle: 'proof/idle.png' } } } },
        'ai.capabilities.get': ok({
          cohost: { buddyLibrary: { alive: true, limit: 30, count: 0 } }
        })
      }
    )
  )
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
const menu = (row, title, states, label) => ({
  row,
  title,
  kind: 'menu-item',
  states,
  label,
  role: 'menu-item'
})
const OUT = ['lib-signed-out']
const MINE_STATE = ['lib-mine']
const MENU = ['lib-menu']

export const ROWS = [
  text('P1055', 'Section "My avatars"', OUT, '^My avatars$'),
  text('P1055', 'Spinner "Syncing"', ['lib-syncing'], '^Syncing$'),
  control('P1056', '"New avatar…"', OUT, '^New avatar…$', 'button'),
  text('P1057', 'Invitation', OUT, '^Make this avatar your own, or pick another\\.$'),
  control('P1057', '"Start"', OUT, '^Start$', 'button'),
  control('P1058', '"Dismiss"', OUT, '^Dismiss$', 'button'),
  text(
    'P1059',
    'Alert "Flint is only on this computer."',
    ['lib-local'],
    '^Flint is only on this computer\\.$'
  ),
  control('P1059', '"Save to my library"', ['lib-local'], '^Save to my library$', 'button'),
  text('P1060', 'Busy line', ['lib-busy'], "^Downloading Golmar's moves\\.$"),
  text(
    'P1061',
    'Alert "Golmar was picked in your Videorc account."',
    ['lib-elsewhere'],
    '^Golmar was picked in your Videorc account\\.$'
  ),
  control('P1061', '"Use"', ['lib-elsewhere'], '^Use$', 'button'),
  text('P1062', 'Group "Official"', OUT, '^Official$'),
  text('P1062', 'Card "Golmar"', OUT, '^Golmar$'),
  text('P1063', 'Group "Made by you"', MINE_STATE, '^Made by you$'),
  text('P1063', 'Card "Proof Bot"', MINE_STATE, '^Proof Bot$'),
  text(
    'P1064',
    'Signed-out line',
    OUT,
    '^Sign in to see the avatars you made on videorc\\.com\\.$'
  ),
  control('P1064', '"Sign in"', OUT, '^Sign in$', 'button'),
  text('P1065', 'Empty line', ['lib-empty'], '^Avatars you create show up here'),
  text(
    'P1065',
    'Unavailable line',
    ['lib-unavailable'],
    '^The avatar library is not available right now\\.$'
  ),
  control('P1066', '"Use Golmar"', OUT, '^Use Golmar$', 'button'),
  text('P1067', 'Tag "Active"', OUT, '^Active$'),
  text('P1067', 'Tag "Alive"', MINE_STATE, '^Alive$'),
  control('P1068', '"More for Proof Bot"', MINE_STATE, '^More for Proof Bot$', 'button'),
  menu('P1069', '"Rename"', MENU, '^Rename$'),
  menu('P1070', '"Edit personality"', MENU, '^Edit personality$'),
  menu('P1071', '"Make it Alive"', MENU, '^Make it Alive$'),
  menu('P1072', '"Delete"', MENU, '^Delete$'),
  text('P1073', 'Confirm "Delete Proof Bot?"', ['lib-delete'], '^Delete Proof Bot\\?$'),
  control('P1073', '"Cancel"', ['lib-delete'], '^Cancel$', 'button'),
  control('P1073', '"Delete"', ['lib-delete'], '^Delete$', 'button'),
  control('P1074', '"Name"', ['lib-rename'], '^Name$', 'text-input'),
  control('P1074', '"Save"', ['lib-rename'], '^Save$', 'button'),
  control('P1074', '"Cancel"', ['lib-rename'], '^Cancel$', 'button'),
  control('P1075', '"Personality"', ['lib-edit'], '^Personality$', 'multiline-text-input'),
  control('P1075', '"About you (optional)"', ['lib-edit'], '^About you', 'multiline-text-input'),
  text('P1076', 'Error', ['lib-error'], '^Proof: the library could not sync\\.$')
]
