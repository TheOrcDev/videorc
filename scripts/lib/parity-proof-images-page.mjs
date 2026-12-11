// Parity proof scenarios and rows for the Images page (P1281-P1306, the lines not proved yet on Windows): the page
// key and header, Backgrounds (import, the current background, live backgrounds and their style, the picture tiles,
// their status, menu, rename, style and remove), Banners (import, tiles, menu, rename, empty and loading, delete) and
// Takeovers (import, tiles, rename, move, delete, empty).
//
//   pnpm proof:parity --mitm --build <dir> --area images-page \
//     --scenarios scripts/lib/parity-proof-images-page.mjs \
//     --rows scripts/lib/parity-proof-images-page.mjs --out <records dir>
//
// The banners and takeovers are the proof profile's baseline fixtures (two banners, two takeovers), imported by the
// seeding launch into the run's own profile. Renames are cancelled with Escape and every Delete is opened and
// cancelled. One background slot is removed and restored to its built-in picture (the Empty slot), one background is
// applied and taken off again, and the takeovers' empty list is the backend proxy's answer (`--mitm`, the delete
// answered there too, so no file goes). A recording is a pushed `recording.status` event; nothing records. The debug
// `studio-scene-banners-parity-seed` forces the banners' empty, loading and offline states and the Replace dialog.
// No file picker opens.

const IMAGES = { tab: 'assets' }
const ESC = { key: 'Escape', wait: 400 }
const state = (id, steps = [], close = [ESC], extra = {}) => ({
  id,
  open: IMAGES,
  steps,
  close,
  finally: [...close, { scroll: { dy: -3000 }, wait: 300 }],
  ...extra
})
const click = (name, role = 'button', wait = 700) => ({ click: { name, role }, wait })
const opt = (name, role = 'button', wait = 600) => ({ click: { name, role }, opt: true, wait })
const SEED = (params) => ({ cmd: ['studio-scene-banners-parity-seed', params], wait: 600 })
const UNSEED = SEED({ clear: true })
const ok = (payload) => ({ ok: true, payload })
const SLOT = 'Focus'
const BANNER = 'banner-lower-third'
const TAKEOVER = 'Takeover Be Right Back'
const RECORDING = {
  event: 'recording.status',
  payload: {
    state: 'recording',
    sessionId: 'proof-images',
    startedAt: '2026-12-10T10:00:00.000Z',
    durationMs: 0
  },
  wait: 1000
}
// The banners and takeovers sit below the fold: from the top, a fixed distance down.
const TO = (dy) => [
  { scroll: { dy: -3000 }, wait: 300 },
  { scroll: { dy }, wait: 500 }
]
const TO_BANNERS = TO(400)
const TO_TAKEOVERS = TO(700)
const IDLE = { event: 'recording.status', payload: { state: 'idle' }, wait: 1000 }

export const SCENARIOS = [
  // P1281: the page key from the Studio.
  {
    id: 'img-key',
    open: { tab: 'studio' },
    steps: [{ key: 'g', mods: ['cmd', 'shift'], wait: 900 }],
    close: [],
    finally: []
  },
  // P1282, P1283, P1285, P1287, P1288 (no badge on a ready tile), P1295, P1296, P1301, P1304, P1305.
  state('img-top', [], []),
  // P1286: a live background's Adjust style.
  state('img-live-style', [click('Adjust style for Silk')]),
  // P1284, P1288 ("In use"): a picture background applied to the scene.
  state(
    'img-applied',
    [click(`Apply ${SLOT} to the scene`, 'button', 1200)],
    [opt('Use no background', 'button', 1000)]
  ),
  // P1292: the applied picture's Adjust style.
  state(
    'img-picture-style',
    [click(`Apply ${SLOT} to the scene`, 'button', 1200), click(`Adjust style for ${SLOT}`)],
    [ESC, opt('Use no background', 'button', 1000)]
  ),
  // P1291: the tile's actions menu.
  state('img-menu', [click(`Actions for ${SLOT}`)]),
  // P1290: inline rename (Escape cancels).
  state('img-rename', [click(`Actions for ${SLOT}`), click('Rename…', 'menu-item')]),
  // P1293: removing the applied background asks first (cancelled; a slot not in use goes at once, as in Electron).
  state(
    'img-remove-ask',
    [
      click(`Apply ${SLOT} to the scene`, 'button', 1200),
      click(`Actions for ${SLOT}`),
      click('Remove', 'menu-item')
    ],
    [opt('Cancel'), ESC, opt('Use no background', 'button', 1000)]
  ),
  // P1288 ("Empty"), P1289: the slot removed, then restored to its built-in picture.
  state(
    'img-empty-slot',
    [
      opt(`Actions for ${SLOT}`),
      opt('Remove', 'menu-item'),
      { click: { id: 'images-delete-confirm' }, opt: true, wait: 1200 }
    ],
    [opt('Restore default', 'button', 1200)]
  ),
  // P1294: Replace which background? (the debug seed opens it; nothing is replaced).
  state('img-replace', [SEED({ openReplaceBackground: true })], [opt('Cancel'), ESC, UNSEED]),
  // P1297: the banner menu.
  state('img-banner-menu', [...TO_BANNERS, click(`Actions for ${BANNER}`)]),
  // P1298: the banner's inline rename.
  state('img-banner-rename', [
    ...TO_BANNERS,
    click(`Actions for ${BANNER}`),
    click('Rename…', 'menu-item')
  ]),
  // P1300: Delete banner asks first (cancelled).
  state(
    'img-banner-delete',
    [...TO_BANNERS, click(`Actions for ${BANNER}`), click('Delete…', 'menu-item')],
    [opt('Cancel'), ESC]
  ),
  // P1299: no banners, still loading, and offline.
  state('img-banners-empty', [SEED({ bannersMode: 'empty' })], [UNSEED]),
  state('img-banners-loading', [SEED({ bannersMode: 'loading' })], [UNSEED]),
  state('img-offline', [SEED({ offline: true })], [UNSEED]),
  // P1302: a recording (a pushed status, nothing records) locks the takeovers' editing.
  state('img-quiet', [RECORDING], [IDLE]),
  // P1303: a takeover's name.
  state('img-takeover-rename', [...TO_TAKEOVERS, click('Rename…')]),
  // P1305: Delete takeover asks first (cancelled).
  state('img-takeover-delete', [...TO_TAKEOVERS, click('Delete takeover')], [opt('Cancel'), ESC]),
  // P1306: no takeovers (the proxy answers the list and the delete; no file goes). Last: the list stays empty.
  state(
    'img-takeovers-empty',
    [
      { mitm: { 'screens.list': ok([]), 'screens.delete': ok({}) }, wait: 100 },
      ...TO_TAKEOVERS,
      opt('Delete takeover'),
      { click: { id: 'images-delete-confirm' }, opt: true, wait: 1500 }
    ],
    []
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
const TOP = ['img-top']

export const ROWS = [
  text('P1281', 'Ctrl+Shift+G opens Images', ['img-key'], '^Images$', 'heading'),
  text('P1282', 'Header "Images"', TOP, '^Images$', 'heading'),
  text('P1283', 'Section "Backgrounds"', TOP, '^Backgrounds$', 'heading'),
  control('P1283', '"Import image…"', TOP, '^Import image…$', 'button'),
  control('P1284', '"Use no background"', ['img-applied'], '^Use no background$', 'button'),
  control('P1285', 'Live tile "Silk"', TOP, '^Silk$', 'button'),
  control('P1286', 'Live "Look"', ['img-live-style'], '^Look$', 'combo-box'),
  text('P1286', 'Live "Motion"', ['img-live-style'], '^Motion$', 'radio-group'),
  control('P1286', 'Motion "Calm"', ['img-live-style'], '^Calm$', 'radio-button'),
  control('P1286', 'Slider "Visibility"', ['img-live-style'], '^Visibility$', 'slider'),
  control('P1287', 'Image tile', TOP, `^Apply ${SLOT} to the scene$`, 'button'),
  control('P1287', 'Applied tile', ['img-applied'], `^Remove ${SLOT} from the scene$`, 'button'),
  text('P1288', 'Badge "Empty"', ['img-empty-slot'], '^Empty$'),
  control('P1289', '"Add image…"', ['img-empty-slot'], '^Add image…$', 'button'),
  control('P1289', '"Restore default"', ['img-empty-slot'], '^Restore default$', 'button'),
  control('P1290', 'Inline rename', ['img-rename'], '^Background name$', 'text-input'),
  control('P1291', '"Actions for …"', TOP, `^Actions for ${SLOT}$`, 'button'),
  menu('P1291', '"Rename…"', ['img-menu'], '^Rename…$'),
  menu('P1291', '"Replace image…"', ['img-menu'], '^Replace image…$'),
  menu('P1291', '"Show in Explorer"', ['img-menu'], '^Show in Explorer$'),
  menu('P1291', '"Reset style to defaults"', ['img-menu'], '^Reset style to defaults$'),
  menu('P1291', '"Remove"', ['img-menu'], '^Remove$'),
  text('P1292', '"Fit"', ['img-picture-style'], '^Fit$', 'radio-group'),
  control('P1292', 'Fit "Fill"', ['img-picture-style'], '^Fill$', 'radio-button'),
  control('P1292', 'Slider "Blur"', ['img-picture-style'], '^Blur$', 'slider'),
  text(
    'P1293',
    'Confirm "Remove applied background?"',
    ['img-remove-ask'],
    '^Remove applied background\\?$',
    'dialog'
  ),
  text(
    'P1294',
    '"Replace which background?"',
    ['img-replace'],
    '^Replace which background\\?$',
    'dialog'
  ),
  control('P1294', '"Replace …"', ['img-replace'], '^Replace ', 'button'),
  control('P1295', 'Banners "Import image…"', TOP, '^Import image…$', 'button'),
  text('P1295', '"Import HTML…" (HTML banners come later)', TOP, '^Import HTML…$', 'button', {
    disabled: true,
    description: '^HTML banners come in a later update\\.$'
  }),
  control('P1296', `Banner tile "${BANNER}"`, TOP, `^${BANNER}$`, 'list-item'),
  text('P1296', 'Chip "Showing"', TOP, '^Showing$'),
  menu('P1297', '"Hide"', ['img-banner-menu'], '^(Show|Hide)$'),
  menu('P1297', '"Place on Scene"', ['img-banner-menu'], '^Place on Scene$'),
  menu('P1297', '"Rename…"', ['img-banner-menu'], '^Rename…$'),
  menu('P1297', '"Move later"', ['img-banner-menu'], '^Move later$'),
  menu('P1297', '"Delete…"', ['img-banner-menu'], '^Delete…$'),
  control('P1298', 'Banner rename', ['img-banner-rename'], `^Rename ${BANNER}$`, 'text-input'),
  text('P1299', '"No banners yet"', ['img-banners-empty'], '^No banners yet$'),
  text('P1299', '"Loading banners…"', ['img-banners-loading'], '^Loading banners…$'),
  text('P1299', 'Offline alert', ['img-offline'], '^Videorc is reconnecting\\.'),
  text('P1300', 'Confirm "Delete banner?"', ['img-banner-delete'], '^Delete banner\\?$', 'dialog'),
  text('P1301', 'Section "Takeovers"', TOP, '^Takeovers$', 'heading'),
  control('P1301', '"Import images…"', TOP, '^Import images…$', 'button'),
  text('P1302', 'Quiet alert', ['img-quiet'], '^You can import images now\\.'),
  control('P1303', '"Takeover name"', ['img-takeover-rename'], '^Takeover name$', 'text-input'),
  control(
    'P1303',
    '"Save takeover name"',
    ['img-takeover-rename'],
    '^Save takeover name$',
    'button'
  ),
  control('P1304', '"Move later"', TOP, '^Move later$', 'button'),
  control('P1304', '"Move earlier"', TOP, '^Move earlier$', 'button'),
  control('P1305', '"Delete takeover"', TOP, '^Delete takeover$', 'button'),
  text(
    'P1305',
    `Confirm "Delete ${TAKEOVER}?"`,
    ['img-takeover-delete'],
    `^Delete ${TAKEOVER}\\?$`,
    'dialog'
  ),
  text('P1306', '"No takeovers yet"', ['img-takeovers-empty'], '^No takeovers yet$')
]
