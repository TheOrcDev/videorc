// The default sweep of `pnpm proof:parity`: the 45 parity lines the I18 review re-proved (Studio and Scene states) as
// data. `SCENARIOS` are the states to open and shoot (steps are ui-driver clicks and keys; `close` steps put the page
// back), `ROWS` map each parity line to the state and the tree node that proves it, and `PRIVATE_STATES` are the
// states whose shots and trees list the owner's open windows (the sweep keeps their records in a private folder and
// deletes it). Another set of lines is another pair of arrays passed with `--scenarios` and `--rows`.

const closeDlg = [{ click: { name: 'Close', role: 'button' }, opt: true }, { key: 'Escape' }]
const cancel = [{ click: { name: 'Cancel', role: 'button' }, opt: true }, { key: 'Escape' }]
const esc = [{ key: 'Escape' }]
const lower = { scroll: { dy: 500 } }
const sceneTab = { tab: 'layout' }
const menu = (item) => [
  { group: [{ click: { name: 'Actions for Demo' } }, { click: { name: item, role: 'menu-item' } }] }
]
const chip = (name) => [{ click: { name } }]
// The Add scene / Change screen picker lists this machine's own apps and displays. macOS proves against the owner's Mac
// (Calendar and Finder's app cards, the built-in display). Elsewhere the picker has no app cards (P305 and P490 are n/a
// there) and is seeded with fixture devices (`studio-screen-privacy-seed`'s fixtureDevices), so the same lines read the
// same cards on any machine: two of them are picked, a display and a window.
const isMac = process.platform === 'darwin'
const fixtureWindow = (id, app, pid, windowTitle) => ({
  id: `window:screencapturekit:smoke-fixture-${id}`,
  name: `${app} - ${windowTitle}`,
  kind: 'window',
  status: 'available',
  windowTitle,
  app: { bundleId: `com.videorc.fixture.${pid}`, name: app, pid }
})
export const PICKER_FIXTURE_DEVICES = Object.freeze([
  {
    id: 'screen:screencapturekit:smoke-fixture-display',
    name: 'Fixture Display',
    kind: 'screen',
    status: 'available',
    width: 1920,
    height: 1080
  },
  fixtureWindow('app', 'Fixture App', 99991, 'Main'),
  fixtureWindow('files-one', 'Fixture Files', 99992, 'One'),
  fixtureWindow('files-two', 'Fixture Files', 99992, 'Two')
])
export const PICKER = isMac
  ? {
      app: 'Calendar',
      first: 'Calendar',
      second: 'Finder, 2 windows',
      display: 'Built-in Retina Display'
    }
  : {
      app: null,
      first: 'Fixture Display, 1920 × 1080',
      second: 'Fixture Files - One',
      display: 'Fixture Display'
    }
const seedPicker = isMac
  ? []
  : [
      {
        cmd: ['studio-screen-privacy-seed', { clear: true, fixtureDevices: PICKER_FIXTURE_DEVICES }]
      }
    ]
const unseedPicker = isMac ? [] : [{ cmd: ['studio-screen-privacy-seed', { clear: true }] }]
const pickTwo = [{ click: { name: PICKER.first } }, { click: { name: PICKER.second } }]
const sw = (name) => ({ click: { name, role: 'switch' } })
export const ALL_SCENARIOS = [
  // Studio page states
  { id: 'studio-idle', steps: [], close: esc },
  { id: 'studio-lower', steps: [lower], close: esc },
  {
    id: 'add-scene',
    steps: [...seedPicker, { click: { name: 'Add scene…' } }],
    close: closeDlg,
    finally: unseedPicker
  },
  {
    id: 'add-scene-two',
    steps: [...seedPicker, { click: { name: 'Add scene…' } }, ...pickTwo],
    close: closeDlg,
    finally: unseedPicker
  },
  {
    id: 'change-screen',
    steps: [...seedPicker, lower, { click: { name: 'Change screen…' } }],
    close: closeDlg,
    finally: unseedPicker
  },
  { id: 'scene-setkey', steps: menu('Set key…'), close: closeDlg },
  { id: 'scene-guests', steps: menu('Guests in the room…'), close: closeDlg },
  { id: 'scene-delete', steps: menu('Delete'), close: cancel },
  {
    id: 'hide-screen',
    steps: [lower, { click: { name: 'Hide screen' } }],
    close: [{ click: { name: 'Show screen' } }]
  },
  { id: 'layout-select', steps: [lower, { click: { name: 'Layout' } }], close: esc },
  // Scene page states
  { id: 'sc-idle', open: sceneTab, steps: [], close: [] },
  { id: 'sc-menu', open: sceneTab, steps: [{ click: { name: 'Actions for Demo' } }], close: esc },
  { id: 'sc-delete', open: sceneTab, steps: menu('Delete'), close: cancel },
  { id: 'sc-guests', open: sceneTab, steps: menu('Guests in the room…'), close: closeDlg },
  { id: 'sc-setkey', open: sceneTab, steps: menu('Set key…'), close: closeDlg },
  {
    id: 'sc-add-two',
    open: sceneTab,
    steps: [...seedPicker, { click: { name: 'Add scene…' } }, ...pickTwo],
    close: closeDlg,
    finally: unseedPicker
  },
  {
    id: 'sc-change',
    open: sceneTab,
    steps: [...seedPicker, ...menu('Change screen…')],
    close: closeDlg,
    finally: unseedPicker
  },
  { id: 'sc-src-screen', open: sceneTab, steps: chip('Select Test pattern'), close: [] },
  { id: 'sc-src-banner', open: sceneTab, steps: chip('Select banner-lower-third'), close: [] },
  // C5: Scene page states beyond the I18 set (freeform editor, the four overlay inspectors, the banner's timing).
  {
    id: 'sc-freeform',
    open: sceneTab,
    steps: [{ click: { name: 'Select Test pattern' } }, { click: { name: 'Freeform' } }],
    close: [{ click: { name: 'Screen only' }, opt: true }]
  },
  { id: 'sc-overlay-highlight', open: sceneTab, steps: chip('Select Highlight'), close: [] },
  { id: 'sc-overlay-captions', open: sceneTab, steps: chip('Select Captions, off'), close: [] },
  { id: 'sc-overlay-avatar', open: sceneTab, steps: chip('Select Avatar, off'), close: [] },
  { id: 'sc-overlay-chat', open: sceneTab, steps: chip('Select Chat, off'), close: [] },
  // C5 follow-up: the states that show the rest of five lines the first sweep showed in part.
  // P515: a chip says which output shows the item (stream only / recording only), or that a selected banner is hidden.
  {
    id: 'sc-chip-stream-only',
    open: sceneTab,
    steps: [{ click: { name: 'Select Highlight' } }, sw('Show in recording')],
    close: [sw('Show in recording')]
  },
  {
    id: 'sc-chip-recording-only',
    open: sceneTab,
    steps: [{ click: { name: 'Select Highlight' } }, sw('Show on stream')],
    close: [sw('Show on stream')]
  },
  {
    id: 'sc-chip-hidden',
    open: sceneTab,
    steps: [
      { click: { name: 'Select banner-lower-third' } },
      { click: { name: 'Hide', role: 'button' } }
    ],
    close: [{ click: { name: 'Show', role: 'button' }, opt: true }]
  },
  // P540: the live preview docked here, so the stage offers "Pop out" (the first sweep saw only "Show preview here").
  {
    id: 'sc-preview-docked',
    platforms: ['darwin', 'linux'],
    open: sceneTab,
    steps: [lower, { click: { name: 'Show preview here' } }],
    close: [{ cmd: ['preview-toggle-open'] }]
  },
  // P607: the banner at the front, so "Send to back" is the enabled one and "Bring to front" is disabled.
  // Restore it in `close` so every look starts from the back and a missed click is never hidden by `opt`. A look
  // that throws after "Bring to front" landed skips `close`, so the step's `restore` sends the banner back in the
  // scenario's cleanup (only then, `createRestoreTracker`): later states such as `sc-src-banner` start from the back.
  {
    id: 'sc-banner-front',
    open: sceneTab,
    steps: [
      { click: { name: 'Select banner-lower-third' } },
      {
        click: { name: 'Bring to front' },
        restore: [
          { click: { name: 'Select banner-lower-third' }, opt: true },
          { click: { name: 'Send to back' }, opt: true }
        ]
      }
    ],
    close: [{ click: { name: 'Send to back' }, opt: true }]
  },
  // P608: the Timing section open and its "Hide after" list open. The select closes its own combo node when it opens,
  // so the driver's last wait on it is optional.
  {
    id: 'sc-timing-open',
    open: sceneTab,
    steps: [
      { click: { name: 'Select banner-lower-third' } },
      { click: { name: 'Timing', role: 'button' } },
      { click: { name: 'Hide after', role: 'combo-box' }, opt: true }
    ],
    close: esc
  },
  // P595: a vertical stream armed (the gallery seam), the overlays on Vertical, an overlay selected.
  {
    id: 'sc-vertical-snap',
    open: sceneTab,
    steps: [
      { cmd: ['gallery-seed-vertical-stream', { on: true }], wait: 1500 },
      { click: { name: 'Vertical', role: 'radio-button' }, opt: true },
      { click: { name: 'Select Highlight' } }
    ],
    close: [{ cmd: ['gallery-seed-vertical-stream', { on: false }], wait: 1500 }],
    // Also when a step above threw: a vertical stream left armed would change every later state.
    finally: [{ cmd: ['gallery-seed-vertical-stream', { on: false }] }]
  },
  // The Scene actions menu, walked with arrows (WAI-ARIA menu pattern).
  {
    id: 'sc-menu-walk',
    open: sceneTab,
    steps: [{ click: { name: 'Actions for Demo' } }],
    menuWalk: 9,
    close: [{ key: 'Escape' }]
  }
]

export const PRIVATE_STATES = Object.freeze([
  'add-scene',
  'add-scene-two',
  'change-screen',
  'sc-add-two',
  'sc-change'
])

// `platforms`: the platforms where a line is not `n/a` in docs/gpui/parity.md; the sweep leaves it out elsewhere.
export const ALL_ROWS = [
  {
    row: 'P248',
    title: '"Camera" picker',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Camera$',
    role: 'combo-box'
  },
  {
    row: 'P249',
    title: '"Open Sources" cog',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Open Sources$',
    role: 'button'
  },
  {
    row: 'P268',
    title: '"Open Images" cog',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Open Images$',
    role: 'button'
  },
  {
    row: 'P302',
    title: 'Dialog "Add scene"',
    kind: 'control',
    states: ['add-scene-two'],
    label: '^Add 2 scenes$',
    role: 'button'
  },
  {
    row: 'P303',
    title: 'Dialog "Change screen"',
    kind: 'control',
    states: ['change-screen'],
    label: '^No screen',
    role: 'button'
  },
  {
    row: 'P305',
    platforms: ['darwin'],
    title: '"Apps" group',
    kind: 'control',
    states: ['add-scene'],
    label: `^${PICKER.app}`,
    role: 'button'
  },
  {
    row: 'P307',
    title: '"Displays" group',
    kind: 'control',
    states: ['add-scene'],
    label: `^${PICKER.display}`,
    role: 'button'
  },
  {
    row: 'P308',
    title: '"Camera" group',
    kind: 'control',
    states: ['add-scene'],
    label: '^Camera only, Camera is off',
    role: 'button'
  },
  {
    row: 'P313',
    title: 'Dialog "Set key"',
    kind: 'control',
    states: ['scene-setkey'],
    label: '^Done$',
    role: 'button'
  },
  {
    row: 'P314',
    title: 'Dialog "Guests in the room"',
    kind: 'control',
    states: ['scene-guests'],
    label: '^Save$',
    role: 'button'
  },
  {
    row: 'P317',
    title: 'Confirm "Delete scene?"',
    kind: 'control',
    states: ['scene-delete'],
    label: '^Delete scene$',
    role: 'button'
  },
  {
    row: 'P318',
    title: '"On stream: {name}" header',
    kind: 'text',
    states: ['studio-lower'],
    label: '^On stream',
    role: null
  },
  {
    row: 'P319',
    title: '"Screen" field description/note',
    kind: 'text',
    states: ['studio-lower'],
    label: '^Shows your whole screen',
    role: null
  },
  {
    row: 'P320',
    title: '"Hide screen"/"Show screen"',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Hide screen$',
    role: 'button'
  },
  {
    row: 'P321',
    title: '"Screen hidden" chip',
    kind: 'text',
    states: ['hide-screen'],
    label: 'Screen hidden',
    role: null
  },
  {
    row: 'P322',
    title: '"Change screen…"',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Change screen…$',
    role: 'button'
  },
  {
    row: 'P325',
    title: '"Layout" select',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Layout$',
    role: 'combo-box'
  },
  {
    row: 'P326',
    title: 'Camera line',
    kind: 'text',
    states: ['studio-lower'],
    label: '^Choose a camera in Sources',
    role: null
  },
  {
    row: 'P327',
    title: '"Framing" Fill / Fit',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Fill$',
    role: 'radio-button'
  },
  {
    row: 'P340',
    title: '"Soundboard" header description',
    kind: 'text',
    states: ['studio-lower'],
    label: '^Only you hear sounds',
    role: null
  },
  {
    row: 'P476',
    title: 'Dialog "Delete scene?"',
    kind: 'control',
    states: ['sc-delete'],
    label: '^Delete scene$',
    role: 'button'
  },
  {
    row: 'P478',
    title: 'Dialog "Set key": recorder, Done',
    kind: 'control',
    states: ['sc-setkey'],
    label: '^Done$',
    role: 'button'
  },
  {
    row: 'P480',
    title: 'Dialog "Guests": segmented control',
    kind: 'control',
    states: ['sc-guests'],
    label: '^Beside$',
    role: 'radio-button'
  },
  {
    row: 'P486',
    title: 'Title "Add scene"/"Change screen" + description',
    kind: 'text',
    states: ['sc-add-two', 'sc-change'],
    label: '^(Add scene|Change screen)$',
    role: null
  },
  {
    row: 'P490',
    platforms: ['darwin'],
    title: '"Apps" group (app cards)',
    kind: 'control',
    states: ['sc-add-two'],
    label: `^${PICKER.app}`,
    role: 'button'
  },
  {
    row: 'P494',
    title: '"Displays" group (cards)',
    kind: 'control',
    states: ['sc-add-two', 'sc-change'],
    label: `^${PICKER.display}`,
    role: 'button'
  },
  {
    row: 'P496',
    title: '"Camera only" / "No screen" card',
    kind: 'control',
    states: ['sc-add-two', 'sc-change'],
    label: '^(Camera only|No screen)',
    role: 'button'
  },
  {
    row: 'P498',
    title: '"Cancel"; "Add N scenes"/"Change screen"',
    kind: 'control',
    states: ['sc-change'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P512',
    title: 'Canvas description',
    kind: 'text',
    states: ['sc-idle'],
    label: 'Changes save to',
    role: null
  },
  {
    row: 'P514',
    title: 'Source/overlay chips toolbar',
    kind: 'control',
    states: ['sc-idle'],
    label: '^Select Test pattern$',
    role: 'button'
  },
  {
    row: 'P544',
    title: '"Visible in scene" switch',
    kind: 'control',
    states: ['sc-src-screen'],
    label: '^Visible in scene$',
    role: 'switch'
  },
  {
    row: 'P545',
    title: 'Full-canvas source compact panel',
    kind: 'text',
    states: ['sc-src-screen'],
    label: 'Fills the whole canvas',
    role: null
  },
  {
    row: 'P601',
    title: 'Banner inspector header Show/Hide + state',
    kind: 'control',
    states: ['sc-src-banner'],
    label: '^(Show|Hide)$',
    role: 'button'
  },
  {
    row: 'P602',
    title: '"Place" group',
    kind: 'control',
    states: ['sc-src-banner'],
    label: '^Top left$',
    role: 'button'
  },
  {
    row: 'P603',
    title: 'Size advice lines and warning',
    kind: 'text',
    states: ['sc-src-banner'],
    label: '(sharp at this size|Sharp|size)',
    role: null
  },
  {
    row: 'P606',
    title: '"Appears in": Stream / Recording',
    kind: 'control',
    states: ['sc-src-banner'],
    label: '^Stream$',
    role: 'switch'
  },
  {
    row: 'P610',
    title: '"Manage in Images"',
    kind: 'control',
    states: ['sc-src-banner'],
    label: '^Manage in Images$',
    role: 'button'
  },
  {
    row: 'P624',
    platforms: ['darwin'],
    title: '"Follow the app in front" switch',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Follow the app in front$',
    role: 'switch'
  },
  // C5: Scene and Studio page lines proved by the sweep with the real Tab walk.
  {
    row: 'P515',
    title: 'Chip badges: the state word in each chip name',
    kind: 'control',
    states: ['sc-idle'],
    label: '^Select (Captions|Avatar|Chat), off$',
    role: 'button'
  },
  {
    row: 'P535',
    title: '"Undo" button',
    kind: 'control',
    states: ['sc-freeform'],
    label: '^Undo$',
    role: 'button'
  },
  {
    row: 'P539',
    title: '"Snap" toggle (Freeform)',
    kind: 'control',
    states: ['sc-freeform'],
    label: '^Snap$',
    role: 'button'
  },
  {
    row: 'P540',
    platforms: ['darwin', 'linux'],
    title: '"Show preview here" (dock the live preview)',
    kind: 'control',
    states: ['sc-idle'],
    label: '^Show preview here$',
    role: 'button'
  },
  {
    row: 'P547',
    title: 'Placement "Reset" button',
    kind: 'control',
    states: ['sc-freeform'],
    label: '^Reset$',
    role: 'button'
  },
  {
    row: 'P549',
    title: 'Position and size: X input',
    kind: 'control',
    states: ['sc-freeform'],
    label: '^X percent of canvas$',
    role: 'text-input'
  },
  {
    row: 'P550',
    title: 'Aspect lock button',
    kind: 'control',
    states: ['sc-freeform'],
    label: '^(Lock|Unlock) aspect ratio$',
    role: 'button'
  },
  {
    row: 'P555',
    title: 'Nudge d-pad (Nudge source up)',
    kind: 'control',
    states: ['sc-freeform'],
    label: '^Nudge source up$',
    role: 'button'
  },
  {
    row: 'P589',
    title: 'Overlay inspector section title',
    kind: 'text',
    states: ['sc-overlay-highlight'],
    label: '^Highlight$',
    role: 'heading'
  },
  {
    row: 'P592',
    title: '"Show on stream" switch',
    kind: 'control',
    states: ['sc-overlay-highlight'],
    label: '^Show on stream$',
    role: 'switch'
  },
  {
    row: 'P593',
    title: '"Show in recording" switch',
    kind: 'control',
    states: ['sc-overlay-highlight'],
    label: '^Show in recording$',
    role: 'switch'
  },
  {
    row: 'P594',
    title: 'Captions row "Live captions"',
    kind: 'control',
    states: ['sc-overlay-captions'],
    label: '^Live captions, ',
    role: 'button'
  },
  {
    row: 'P595',
    title: '"Snap to" overlay placement',
    kind: 'control',
    states: ['sc-overlay-highlight'],
    label: '^Top left$',
    role: 'button'
  },
  {
    row: 'P597',
    title: 'Banner row "Show" / "Hide"',
    kind: 'control',
    states: ['sc-idle'],
    label: '^(Show|Hide) banner-',
    role: 'button'
  },
  {
    row: 'P607',
    title: 'Banner order: "Bring to front"',
    kind: 'control',
    states: ['sc-src-banner'],
    label: '^Bring to front$',
    role: 'button'
  },
  {
    row: 'P608',
    title: 'Banner "Timing" collapsible',
    kind: 'control',
    states: ['sc-src-banner'],
    label: '^Timing$',
    role: 'button'
  },
  // The rest of P515, P540, P595, P607 and P608 (their first rows above show one part each).
  {
    row: 'P515',
    title: 'Chip badge "Stream only": the state word in the chip name',
    kind: 'control',
    states: ['sc-chip-stream-only'],
    label: '^Select Highlight, stream only$',
    role: 'button'
  },
  {
    row: 'P515',
    title: 'Chip badge "Recording only": the state word in the chip name',
    kind: 'control',
    states: ['sc-chip-recording-only'],
    label: '^Select Highlight, recording only$',
    role: 'button'
  },
  {
    row: 'P515',
    title: 'Chip badge "Hidden": a selected banner that is hidden',
    kind: 'control',
    states: ['sc-chip-hidden'],
    label: '^Select banner-lower-third, hidden$',
    role: 'button'
  },
  {
    row: 'P540',
    platforms: ['darwin', 'linux'],
    title: '"Pop out" (the live preview is docked here)',
    kind: 'control',
    states: ['sc-preview-docked'],
    label: '^Pop out$',
    role: 'button'
  },
  {
    row: 'P595',
    title: '"Snap on the vertical stream": a placement button in the vertical view',
    kind: 'control',
    states: ['sc-vertical-snap'],
    label: '^Top left$',
    role: 'button'
  },
  // P513: the "Overlays on" segmented control, seen with a vertical stream armed (the same state as P595).
  ...['Horizontal', 'Vertical'].map((word) => ({
    row: 'P513',
    title: `"Overlays on" segmented control: ${word}`,
    kind: 'control',
    states: ['sc-vertical-snap'],
    label: `^${word}$`,
    role: 'radio-button'
  })),
  {
    row: 'P513',
    title: '"Overlays on" segmented control: the group',
    kind: 'text',
    states: ['sc-vertical-snap'],
    label: '^Overlays on$',
    role: 'radio-group'
  },
  {
    row: 'P607',
    title: 'Banner order: "Send to back" (the banner is at the front)',
    kind: 'control',
    states: ['sc-banner-front'],
    label: '^Send to back$',
    role: 'button'
  },
  {
    row: 'P607',
    title:
      'Banner order: "Bring to front" disabled at the front, with its reason as the description',
    kind: 'text',
    states: ['sc-banner-front'],
    label: '^Bring to front$',
    role: 'button',
    disabled: true,
    description: '^This banner is already in front\\.$'
  },
  {
    row: 'P607',
    title: 'Banner order: "Send to back" disabled at the back, with its reason as the description',
    kind: 'text',
    states: ['sc-src-banner'],
    label: '^Send to back$',
    role: 'button',
    disabled: true,
    description: '^This banner is already at the back\\.$'
  },
  ...['Off', '10 s', '30 s', '1 min', '5 min'].map((word) => ({
    row: 'P608',
    title: `"Hide after" list: ${word}`,
    kind: 'text',
    states: ['sc-timing-open'],
    label: `^${word}$`,
    role: 'list-box-option'
  })),
  {
    row: 'P625',
    title: 'Studio Scenes section: "Edit scene"',
    kind: 'control',
    states: ['studio-idle'],
    label: '^Edit scene$',
    role: 'button'
  },
  // The scene actions menu items: named, the trigger is a Tab stop, the arrow walk visits them.
  {
    row: 'P468',
    title: '"Rename…"',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Rename…$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  },
  {
    row: 'P469',
    title: '"Change screen…" (menu)',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Change screen…$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  },
  {
    row: 'P470',
    title: '"Set key…"',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Set key…$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  },
  {
    row: 'P472',
    title: '"Save audio to scene"',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Save audio to scene$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  },
  {
    row: 'P473',
    title: '"Guests in the room…"',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Guests in the room…$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  },
  {
    row: 'P474',
    title: '"Duplicate"',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Duplicate$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  },
  {
    row: 'P475',
    title: '"Delete" (destructive)',
    kind: 'menu-item',
    states: ['sc-menu-walk'],
    label: '^Delete$',
    role: 'menu-item',
    trigger: { state: 'sc-idle', label: 'Actions for Demo' }
  }
]

// A row or scenario without `platforms` runs everywhere.
export const onPlatform = (entry, platform = process.platform) =>
  !entry.platforms || entry.platforms.includes(platform)
export const SCENARIOS = ALL_SCENARIOS.filter((scenario) => onPlatform(scenario))
export const ROWS = ALL_ROWS.filter((row) => onPlatform(row))
