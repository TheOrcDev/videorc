// Parity proof scenarios and rows for Scene inspector, Camera Background,
// Studio Quick Background Popover, Overlay inspector, and Banners/Images
// (P543-P615 unticked macOS rows).
//
// Uses the debug-only allowlisted `studio-scene-banners-parity-seed` command
// for edge states (offline, loading/empty banners, synthetic Screen source
// without Screen Recording TCC, live-edit lock reasons, missing camera,
// empty Choose an image, and 10-slot Replace background dialog).

const SCENE_TAB = { tab: 'layout' }
const ASSETS_TAB = { tab: 'assets' }
const STUDIO_TAB = { tab: 'studio' }
const ESC = [{ key: 'Escape', wait: 200 }]
const CLOSE_DLG = [
  { click: { name: 'Close', role: 'button' }, opt: true },
  { key: 'Escape', wait: 200 }
]
const CLEAR_SEED = [{ cmd: ['studio-scene-banners-parity-seed', { clear: true }], optional: true }]

const FIXTURE_CAMERA_ID = 'camera:avfoundation-native:766964656f72632d666978747572652d63616d657261'

const SEED_CAMERA = [{ cmd: ['select-camera-device', { settleMs: 250 }], wait: 350 }]

const CLEAR_CAMERA = [
  { cmd: ['select-layout-preset', { preset: 'screen-only', settleMs: 200 }], optional: true },
  { cmd: ['select-camera-device', { off: true, settleMs: 200 }], optional: true },
  { cmd: ['studio-scene-banners-parity-seed', { clear: true }], optional: true }
]

const RESET_CAMERA_BG = [
  {
    cmd: [
      'studio-put-setting',
      {
        key: 'cameraBackgrounds',
        value: { [FIXTURE_CAMERA_ID]: { mode: 'off' } }
      }
    ],
    optional: true
  }
]

export const SCENARIOS = [
  // P543: Empty "Inspector" when no source/overlay/banner is selected.
  {
    id: 'scene-empty-inspector',
    open: SCENE_TAB,
    steps: [
      {
        cmd: ['studio-scene-banners-parity-seed', { emptyScene: true, bannersMode: 'empty' }],
        wait: 350
      }
    ],
    finally: CLEAR_SEED
  },

  // P546: "Screen size" slider (60-100%) + hint when a scene background is applied.
  {
    id: 'scene-screen-size',
    open: SCENE_TAB,
    steps: [
      { cmd: ['enable-synthetic-source', {}], wait: 350 },
      {
        cmd: ['studio-scene-background', { background: { assetId: 'builtin-bg-01' } }],
        wait: 400
      },
      { click: { name: 'Select Test pattern' }, wait: 300 }
    ],
    finally: [{ cmd: ['studio-scene-background', { background: null }], optional: true }]
  },

  // P548 (hint), P551 (pixel readout + forced-aspect reason), P552 (Screen Zoom + hint),
  // P553 (Crop L/T/R/B), P554 (Reset crop enabled after cropping).
  {
    id: 'scene-freeform-screen-crop',
    open: SCENE_TAB,
    steps: [
      {
        cmd: ['studio-scene-layout', { patch: { arrangementMode: 'freeform' } }],
        wait: 350
      },
      {
        cmd: ['studio-scene-banners-parity-seed', { screenSource: true, screenCropLeft: 0.1 }],
        wait: 350
      },
      { click: { name: 'Select Display 1' }, wait: 300 }
    ],
    finally: [
      ...CLEAR_SEED,
      {
        cmd: [
          'studio-scene-layout',
          { patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' } }
        ],
        optional: true
      }
    ]
  },

  // P548: Placement lock reason ("Position and size are locked...").
  {
    id: 'scene-placement-locked',
    open: SCENE_TAB,
    steps: [
      {
        cmd: ['studio-scene-layout', { patch: { arrangementMode: 'freeform' } }],
        wait: 350
      },
      {
        cmd: ['studio-scene-banners-parity-seed', { screenSource: true, liveEditMode: 'locked' }],
        wait: 350
      },
      { click: { name: 'Select Display 1' }, wait: 300 }
    ],
    finally: [
      ...CLEAR_SEED,
      {
        cmd: [
          'studio-scene-layout',
          { patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' } }
        ],
        optional: true
      }
    ]
  },

  // P548: Placement unavailable reason ("...isn't available on this recording...").
  {
    id: 'scene-placement-unavailable',
    open: SCENE_TAB,
    steps: [
      {
        cmd: ['studio-scene-layout', { patch: { arrangementMode: 'freeform' } }],
        wait: 350
      },
      {
        cmd: [
          'studio-scene-banners-parity-seed',
          { screenSource: true, liveEditMode: 'unavailable' }
        ],
        wait: 350
      },
      { click: { name: 'Select Display 1' }, wait: 300 }
    ],
    finally: [
      ...CLEAR_SEED,
      {
        cmd: [
          'studio-scene-layout',
          { patch: { layoutPreset: 'screen-only', arrangementMode: 'preset' } }
        ],
        optional: true
      }
    ]
  },

  // P557 (Split), P558 (Camera side), P571 (Camera look Reset),
  // P574 (Background section + desc), P576 (Off/Slight/Strong blur tiles),
  // P577 (2 image tiles), P578 (Choose image...), P579 (Green/Blue screen), P585 (default hint).
  {
    id: 'scene-camera-side-by-side',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 300 },
      { cmd: ['select-layout-preset', { preset: 'side-by-side', settleMs: 250 }], wait: 350 },
      {
        cmd: [
          'studio-capture-configure',
          {
            config: {
              layout: {
                cameraLook: { brightness: 0.25, contrast: 1.0, saturation: 1.0 }
              }
            }
          }
        ],
        wait: 350
      },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 }
    ],
    finally: [
      {
        cmd: ['studio-capture-configure', { config: { layout: { cameraLook: null } } }],
        optional: true
      },
      ...RESET_CAMERA_BG,
      ...CLEAR_CAMERA
    ]
  },

  // P566: Placement copy for Camera only.
  {
    id: 'scene-camera-only-copy',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['select-layout-preset', { preset: 'camera-only', settleMs: 250 }], wait: 350 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 }
    ],
    finally: CLEAR_CAMERA
  },

  // P566: Placement copy for vertical/stacked layout.
  {
    id: 'scene-camera-stacked-copy',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 300 },
      {
        cmd: ['select-layout-preset', { preset: 'vertical-camera-top', settleMs: 250 }],
        wait: 350
      },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 }
    ],
    finally: CLEAR_CAMERA
  },

  // P575: Focus Background from Studio popover "Settings" (reveals & focuses active pick).
  {
    id: 'scene-camera-focus-from-settings',
    open: STUDIO_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { click: { id: 'quick-settings-background-trigger' }, wait: 350 },
      { click: { name: 'Settings', role: 'button', id: 'camera-background-settings' }, wait: 500 }
    ],
    finally: [...RESET_CAMERA_BG, ...CLEAR_CAMERA]
  },

  // P585: Blur caveat hint line when Slight blur is active.
  {
    id: 'scene-camera-bg-blur',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 },
      { click: { name: 'Slight blur', role: 'radio-button' }, wait: 350 }
    ],
    finally: [...RESET_CAMERA_BG, ...CLEAR_CAMERA]
  },

  // P584 ("Show all edges") & P585 (screen hint) with Green screen + edge mask > 0%.
  {
    id: 'scene-camera-bg-green-edges',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 },
      { click: { name: 'Green screen', role: 'radio-button' }, wait: 350 },
      { scroll: { dy: 300 }, wait: 200 },
      {
        cmd: [
          'ui-set-value',
          { role: 'text-input', label: 'Hide left edge, percent of the camera', value: '12' }
        ],
        wait: 250
      },
      { key: 'Enter', wait: 350 }
    ],
    close: [{ click: { name: 'Off', role: 'radio-button' }, opt: true, wait: 200 }],
    finally: [...RESET_CAMERA_BG, ...CLEAR_CAMERA]
  },

  // P586: Dialog "Choose an image" with full image tiles, "Open Images", "Done".
  {
    id: 'scene-camera-choose-image',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 },
      { click: { name: 'Choose image…', role: 'button' }, wait: 350 }
    ],
    close: CLOSE_DLG,
    finally: CLEAR_CAMERA
  },

  // P586: Dialog "Choose an image" empty state ("No images yet. Add one in Images.").
  {
    id: 'scene-camera-choose-image-empty',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { cmd: ['studio-scene-banners-parity-seed', { chooseImageEmpty: true }], wait: 250 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 },
      { click: { name: 'Choose image…', role: 'button' }, wait: 350 }
    ],
    close: CLOSE_DLG,
    finally: CLEAR_CAMERA
  },

  // P580: Disabled reason when a talk-show room is open.
  {
    id: 'scene-camera-room-disabled',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { cmd: ['gallery-seed-show-stage', { kind: 'open' }], wait: 350 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 }
    ],
    finally: [
      { cmd: ['gallery-seed-show-stage', { kind: 'none' }], optional: true },
      ...CLEAR_CAMERA
    ]
  },

  // P573 ("Choose a camera in Sources.") & P580 ("Choose a camera first.").
  {
    id: 'scene-camera-missing-reasons',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { cmd: ['studio-scene-banners-parity-seed', { cameraMissing: true }], wait: 300 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 }
    ],
    finally: CLEAR_CAMERA
  },

  // P573 ("Videorc is reconnecting.") & P598 (Scene Banners offline alert).
  {
    id: 'scene-camera-offline',
    open: SCENE_TAB,
    steps: [
      ...SEED_CAMERA,
      { cmd: ['enable-synthetic-source', {}], wait: 250 },
      { cmd: ['select-layout-preset', { preset: 'screen-camera', settleMs: 250 }], wait: 350 },
      { click: { name: 'Select Camera' }, opt: true, wait: 300 },
      { cmd: ['studio-scene-banners-parity-seed', { offline: true }], wait: 350 }
    ],
    finally: CLEAR_CAMERA
  },

  // P587: Studio "Background" row popover (viewer, grouped tiles, Choose..., lock line, Settings).
  {
    id: 'studio-background-popover',
    open: STUDIO_TAB,
    steps: [...SEED_CAMERA, { click: { id: 'quick-settings-background-trigger' }, wait: 400 }],
    close: ESC,
    finally: CLEAR_CAMERA
  },

  // P590: Overlay off line ("Off. Viewers don't see your avatar.").
  {
    id: 'scene-overlay-avatar-off',
    open: SCENE_TAB,
    steps: [{ click: { name: 'Select Avatar, off' }, wait: 300 }],
    finally: CLEAR_SEED
  },

  // P591: Overlay offline lock alert.
  {
    id: 'scene-overlay-offline',
    open: SCENE_TAB,
    steps: [
      { click: { name: 'Select Highlight' }, wait: 300 },
      { cmd: ['studio-scene-banners-parity-seed', { offline: true }], wait: 350 }
    ],
    finally: CLEAR_SEED
  },

  // P599: Scene Banners "Loading banners...".
  {
    id: 'scene-banners-loading',
    open: SCENE_TAB,
    steps: [{ cmd: ['studio-scene-banners-parity-seed', { bannersMode: 'loading' }], wait: 350 }],
    finally: CLEAR_SEED
  },

  // P600: Scene Banners empty "No banners yet." + "Open Images".
  {
    id: 'scene-banners-empty',
    open: SCENE_TAB,
    steps: [{ cmd: ['studio-scene-banners-parity-seed', { bannersMode: 'empty' }], wait: 350 }],
    finally: CLEAR_SEED
  },

  // P609: Banner "Show every" repeat timer + note.
  {
    id: 'scene-banner-repeat-timer',
    open: SCENE_TAB,
    steps: [
      { click: { name: 'Select banner-lower-third' }, wait: 300 },
      { click: { name: 'Timing', role: 'button' }, wait: 300 }
    ],
    finally: CLEAR_SEED
  },

  // P611 (Import image... / Import HTML...) & P612 (Images row menu items).
  {
    id: 'images-banners-menu',
    open: ASSETS_TAB,
    steps: [
      { scroll: { dy: 450 }, wait: 250 },
      { click: { name: 'Actions for banner-lower-third', role: 'button' }, wait: 300 }
    ],
    menuWalk: 8,
    close: ESC,
    finally: CLEAR_SEED
  },
  // P612's "Move earlier" on the second banner: the first banner's is disabled (it is first already).
  {
    id: 'images-banners-menu-second',
    open: ASSETS_TAB,
    steps: [
      { scroll: { dy: 450 }, wait: 250 },
      { click: { name: 'Actions for banner-logo', role: 'button' }, wait: 300 }
    ],
    menuWalk: 8,
    close: ESC,
    finally: CLEAR_SEED
  },

  // P614: Images "Delete banner?" confirm dialog.
  {
    id: 'images-banner-delete-confirm',
    open: ASSETS_TAB,
    steps: [
      { scroll: { dy: 450 }, wait: 250 },
      { click: { name: 'Actions for banner-lower-third', role: 'button' }, wait: 300 },
      { click: { name: 'Delete…', role: 'menu-item' }, wait: 350 }
    ],
    close: [
      { click: { name: 'Cancel', role: 'button' }, opt: true },
      { key: 'Escape', wait: 200 }
    ],
    finally: CLEAR_SEED
  },

  // P615: Images empty "No banners yet".
  {
    id: 'images-banners-empty',
    open: ASSETS_TAB,
    steps: [
      { cmd: ['studio-scene-banners-parity-seed', { bannersMode: 'empty' }], wait: 350 },
      { scroll: { dy: 450 }, wait: 250 }
    ],
    finally: CLEAR_SEED
  },

  // P615: Images loading "Loading banners...".
  {
    id: 'images-banners-loading',
    open: ASSETS_TAB,
    steps: [
      { cmd: ['studio-scene-banners-parity-seed', { bannersMode: 'loading' }], wait: 350 },
      { scroll: { dy: 450 }, wait: 250 }
    ],
    finally: CLEAR_SEED
  },

  // P588: Images "Replace which background?" 10-slot dialog.
  {
    id: 'images-replace-background',
    open: ASSETS_TAB,
    steps: [
      { cmd: ['studio-scene-banners-parity-seed', { openReplaceBackground: true }], wait: 400 }
    ],
    close: [
      { click: { name: 'Cancel', role: 'button' }, opt: true },
      { key: 'Escape', wait: 200 }
    ],
    finally: CLEAR_SEED
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // Source / Placement / Camera Inspector (12 rows)
  {
    row: 'P543',
    title: 'Empty "Inspector" heading',
    kind: 'text',
    states: ['scene-empty-inspector'],
    label: '^Inspector$',
    role: 'heading'
  },
  {
    row: 'P543',
    title: 'Empty "Inspector" description',
    kind: 'text',
    states: ['scene-empty-inspector'],
    label: '^Click a source, an overlay or a banner'
  },
  {
    row: 'P546',
    title: '"Screen size" slider (60-100%)',
    kind: 'control',
    states: ['scene-screen-size'],
    label: '^Screen size$',
    role: 'slider'
  },
  {
    row: 'P546',
    title: '"Screen size" hint line',
    kind: 'text',
    states: ['scene-screen-size'],
    id: 'scene-screen-size-hint',
    label: 'background'
  },
  {
    row: 'P548',
    title: 'Placement description in Freeform',
    kind: 'text',
    states: ['scene-freeform-screen-crop'],
    label: '^Click the source on the stage to edit it',
    role: 'label'
  },
  {
    row: 'P548',
    title: 'Placement lock reason ("Position and size are locked...")',
    kind: 'text',
    states: ['scene-placement-locked'],
    id: 'scene-transform-disabled',
    label: 'Position and size are locked'
  },
  {
    row: 'P548',
    title: 'Placement unavailable reason ("...isn\'t available on this recording...")',
    kind: 'text',
    states: ['scene-placement-unavailable'],
    id: 'scene-transform-disabled',
    label: "isn't available on this recording"
  },
  {
    row: 'P551',
    title: 'Transform pixel readout',
    kind: 'text',
    states: ['scene-freeform-screen-crop'],
    id: 'scene-transform-pixels',
    label: 'px'
  },
  {
    row: 'P551',
    title: 'Forced-aspect reason ("The picture sets the shape. Crop to change it.")',
    kind: 'text',
    states: ['scene-freeform-screen-crop'],
    id: 'scene-transform-forced',
    label: '^The picture sets the shape\\. Crop to change it\\.$'
  },
  {
    row: 'P552',
    title: 'Screen "Zoom" slider (100-400%)',
    kind: 'control',
    states: ['scene-freeform-screen-crop'],
    label: '^Zoom$',
    role: 'slider'
  },
  {
    row: 'P552',
    title: 'Screen "Zoom" hint ("Zooming softens text...")',
    kind: 'text',
    states: ['scene-freeform-screen-crop'],
    id: 'scene-screen-zoom-hint',
    label: 'Zooming softens'
  },
  {
    row: 'P553',
    title: '"Crop" section label',
    kind: 'text',
    states: ['scene-freeform-screen-crop'],
    id: 'scene-crop-heading',
    label: '^Crop$'
  },
  {
    row: 'P553',
    title: '"Crop" Left % input',
    kind: 'control',
    states: ['scene-freeform-screen-crop'],
    label: '^Crop left percent of the picture$',
    role: 'text-input'
  },
  {
    row: 'P553',
    title: '"Crop" Top % input',
    kind: 'control',
    states: ['scene-freeform-screen-crop'],
    label: '^Crop top percent of the picture$',
    role: 'text-input'
  },
  {
    row: 'P553',
    title: '"Crop" Right % input',
    kind: 'control',
    states: ['scene-freeform-screen-crop'],
    label: '^Crop right percent of the picture$',
    role: 'text-input'
  },
  {
    row: 'P553',
    title: '"Crop" Bottom % input',
    kind: 'control',
    states: ['scene-freeform-screen-crop'],
    label: '^Crop bottom percent of the picture$',
    role: 'text-input'
  },
  {
    row: 'P554',
    title: '"Reset crop" button (enabled after crop)',
    kind: 'control',
    states: ['scene-freeform-screen-crop'],
    label: '^Reset crop$',
    role: 'button'
  },
  {
    row: 'P557',
    title: '"Split" 50/50 radio',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^50/50$',
    role: 'radio-button'
  },
  {
    row: 'P557',
    title: '"Split" 60/40 radio',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^60/40$',
    role: 'radio-button'
  },
  {
    row: 'P557',
    title: '"Split" 70/30 radio',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^70/30$',
    role: 'radio-button'
  },
  {
    row: 'P558',
    title: '"Camera side" Camera left radio',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Camera left$',
    role: 'radio-button'
  },
  {
    row: 'P558',
    title: '"Camera side" Camera right radio',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Camera right$',
    role: 'radio-button'
  },
  {
    row: 'P566',
    title: 'Placement copy for Camera only',
    kind: 'text',
    states: ['scene-camera-only-copy'],
    label: '^Camera only fills the frame',
    role: 'label'
  },
  {
    row: 'P566',
    title: 'Placement copy for stacked vertical layout',
    kind: 'text',
    states: ['scene-camera-stacked-copy'],
    label: 'band|stacked|vertical|fills'
  },
  {
    row: 'P571',
    title: '"Camera look" "Reset" button',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Reset camera look$',
    role: 'button'
  },
  {
    row: 'P573',
    title: 'Camera look disabled reason: "Videorc is reconnecting."',
    kind: 'text',
    states: ['scene-camera-offline'],
    id: 'scene-camera-look-reason',
    label: '^Videorc is reconnecting\\.$'
  },
  {
    row: 'P573',
    title: 'Camera look disabled reason: "Choose a camera in Sources."',
    kind: 'text',
    states: ['scene-camera-missing-reasons'],
    id: 'scene-camera-look-reason',
    label: '^Choose a camera in Sources\\.$'
  },

  // Camera Background + Studio Quick Popover + Replace Dialog (12 rows)
  {
    row: 'P574',
    title: '"Background" section heading',
    kind: 'text',
    states: ['scene-camera-side-by-side'],
    label: '^Background$',
    role: 'heading'
  },
  {
    row: 'P574',
    title: '"Background" section description',
    kind: 'text',
    states: ['scene-camera-side-by-side'],
    label: '^Blurs or replaces'
  },
  {
    row: 'P575',
    title: 'Background tile focused via "Background settings"',
    kind: 'control',
    states: ['scene-camera-focus-from-settings'],
    label: '^Off$',
    role: 'radio-button'
  },
  {
    row: 'P576',
    title: '"Off" background tile',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Off$',
    role: 'radio-button'
  },
  {
    row: 'P576',
    title: '"Slight blur" background tile',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Slight blur$',
    role: 'radio-button',
    platforms: ['darwin']
  },
  {
    row: 'P576',
    title: '"Strong blur" background tile',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Strong blur$',
    role: 'radio-button',
    platforms: ['darwin']
  },
  {
    row: 'P577',
    title: 'Background image tile 1',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    id: 'scene-background-image:builtin-bg-01',
    label: '.+',
    role: 'radio-button',
    platforms: ['darwin']
  },
  {
    row: 'P577',
    title: 'Background image tile 2',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    id: 'scene-background-image:builtin-bg-02',
    label: '.+',
    role: 'radio-button',
    platforms: ['darwin']
  },
  {
    row: 'P578',
    title: '"Choose image…" tile',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Choose image…$',
    role: 'button'
  },
  {
    row: 'P579',
    title: '"Green screen" tile',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Green screen$',
    role: 'radio-button'
  },
  {
    row: 'P579',
    title: '"Blue screen" tile',
    kind: 'control',
    states: ['scene-camera-side-by-side'],
    label: '^Blue screen$',
    role: 'radio-button'
  },
  {
    row: 'P580',
    title: 'Background disabled reason: room open',
    kind: 'text',
    states: ['scene-camera-room-disabled'],
    id: 'scene-background-reason',
    label: 'rooms in a later update',
    platforms: ['darwin']
  },
  {
    row: 'P580',
    title: 'Background disabled reason: choose a camera first',
    kind: 'text',
    states: ['scene-camera-missing-reasons'],
    id: 'scene-background-reason',
    label: '^Choose a camera first\\.$'
  },
  {
    row: 'P584',
    title: '"Show all edges" button',
    kind: 'control',
    states: ['scene-camera-bg-green-edges'],
    label: '^Show all edges$',
    role: 'button'
  },
  {
    row: 'P585',
    title: 'Background blur caveat hint line',
    kind: 'text',
    states: ['scene-camera-bg-blur'],
    id: 'scene-background-hint',
    label: '.+'
  },
  {
    row: 'P585',
    title: 'Background green screen hint line',
    kind: 'text',
    states: ['scene-camera-bg-green-edges'],
    id: 'scene-background-hint',
    label: '.+'
  },
  {
    row: 'P586',
    title: 'Dialog "Choose an image"',
    kind: 'text',
    states: ['scene-camera-choose-image'],
    label: '^Choose an image$',
    role: 'dialog'
  },
  {
    row: 'P586',
    title: 'Choose an image: image tile (shows >2 bundled images)',
    kind: 'control',
    states: ['scene-camera-choose-image'],
    id: 'camera-background-image-image:builtin-bg-03',
    label: '.+',
    role: 'button',
    platforms: ['darwin']
  },
  {
    row: 'P586',
    title: 'Choose an image: "Open Images" button',
    kind: 'control',
    states: ['scene-camera-choose-image'],
    label: '^Open Images$',
    role: 'button'
  },
  {
    row: 'P586',
    title: 'Choose an image: "Done" button',
    kind: 'control',
    states: ['scene-camera-choose-image'],
    label: '^Done$',
    role: 'button'
  },
  {
    row: 'P586',
    title: 'Choose an image: empty state "No images yet. Add one in Images."',
    kind: 'text',
    states: ['scene-camera-choose-image-empty'],
    label: '^No images yet\\. Add one in Images\\.$'
  },
  {
    row: 'P587',
    title: 'Studio Background popover viewer ("What viewers see")',
    kind: 'text',
    states: ['studio-background-popover'],
    label: '^What viewers see$'
  },
  {
    row: 'P587',
    title: 'Studio Background popover group "Blur"',
    kind: 'text',
    states: ['studio-background-popover'],
    id: 'camera-background-group-Blur',
    label: '^Blur$'
  },
  {
    row: 'P587',
    title: 'Studio Background popover group "Images"',
    kind: 'text',
    states: ['studio-background-popover'],
    id: 'camera-background-group-Images',
    label: '^Images$'
  },
  {
    row: 'P587',
    title: 'Studio Background popover group "Screen behind you"',
    kind: 'text',
    states: ['studio-background-popover'],
    id: 'camera-background-group-Screen behind you',
    label: '^Screen behind you$'
  },
  {
    row: 'P587',
    title: 'Studio Background popover "Choose…" tile',
    kind: 'control',
    states: ['studio-background-popover'],
    label: '^Choose…$',
    role: 'button'
  },
  {
    row: 'P587',
    title: 'Studio Background popover "Settings" button',
    kind: 'control',
    states: ['studio-background-popover'],
    id: 'camera-background-settings',
    label: '^Settings$',
    role: 'button'
  },
  {
    row: 'P588',
    title: 'Dialog "Replace which background?"',
    kind: 'text',
    states: ['images-replace-background'],
    label: '^Replace which background\\?$',
    role: 'dialog'
  },
  {
    row: 'P588',
    title: 'Replace background slot 1 tile',
    kind: 'control',
    states: ['images-replace-background'],
    id: 'bg-replace-tile-bg-01',
    label: '.+',
    role: 'button'
  },
  {
    row: 'P588',
    title: 'Replace background "Cancel" button',
    kind: 'control',
    states: ['images-replace-background'],
    id: 'images-bg-replace-cancel',
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P588',
    title: 'Replace background "Replace {name}" button',
    kind: 'control',
    states: ['images-replace-background'],
    id: 'images-bg-replace-confirm',
    label: '^Replace ',
    role: 'button'
  },

  // Overlay Inspector (2 rows)
  {
    row: 'P590',
    title: 'Overlay off line ("Off. Viewers don\'t see your avatar.")',
    kind: 'text',
    states: ['scene-overlay-avatar-off'],
    label: "^Off\\. Viewers don't see your avatar\\.$"
  },
  {
    row: 'P591',
    title: 'Overlay offline lock alert',
    kind: 'text',
    states: ['scene-overlay-offline'],
    id: 'scene-overlay-locked',
    label: '^Videorc is reconnecting\\.'
  },

  // Banners on Scene + Images (8 provable rows; P604 & P613 honestly unticked)
  {
    row: 'P598',
    title: 'Scene Banners offline alert',
    kind: 'text',
    states: ['scene-camera-offline'],
    id: 'scene-banners-offline',
    label: '^Videorc is reconnecting\\.'
  },
  {
    row: 'P599',
    title: 'Scene Banners "Loading banners…"',
    kind: 'text',
    states: ['scene-banners-loading'],
    label: '^Loading banners…$'
  },
  {
    row: 'P600',
    title: 'Scene Banners empty "No banners yet."',
    kind: 'text',
    states: ['scene-banners-empty'],
    label: '^No banners yet\\.$'
  },
  {
    row: 'P600',
    title: 'Scene Banners empty "Open Images" button',
    kind: 'control',
    states: ['scene-banners-empty'],
    label: '^Open Images$',
    role: 'button'
  },
  {
    row: 'P609',
    title: 'Banner "Show every" repeat timer select',
    kind: 'control',
    states: ['scene-banner-repeat-timer'],
    label: '^Show every$',
    role: 'combo-box'
  },
  {
    row: 'P609',
    title: 'Banner repeat timer note',
    kind: 'text',
    states: ['scene-banner-repeat-timer'],
    label: "^Repeats only while you're recording or live\\.$"
  },
  {
    row: 'P611',
    title: 'Images "Import image…" banner button',
    kind: 'control',
    states: ['images-banners-empty'],
    id: 'banner-import-image',
    label: '^Import image…$',
    role: 'button'
  },
  {
    row: 'P611',
    title: 'Images "Import HTML…" banner button (disabled with reason)',
    kind: 'text',
    states: ['images-banners-empty'],
    id: 'banner-import-html',
    label: '^Import HTML…$',
    role: 'button',
    disabled: true,
    description: 'HTML banners come in a later update\\.'
  },
  {
    row: 'P612',
    title: 'Images row menu: Show/Hide',
    kind: 'menu-item',
    states: ['images-banners-menu'],
    label: '^(Show|Hide)$',
    role: 'menu-item'
  },
  {
    row: 'P612',
    title: 'Images row menu: Place on Scene',
    kind: 'menu-item',
    states: ['images-banners-menu'],
    label: '^Place on Scene$',
    role: 'menu-item'
  },
  {
    row: 'P612',
    title: 'Images row menu: Rename…',
    kind: 'menu-item',
    states: ['images-banners-menu'],
    label: '^Rename…$',
    role: 'menu-item'
  },
  {
    row: 'P612',
    title: 'Images row menu: Move earlier (the second banner)',
    kind: 'menu-item',
    states: ['images-banners-menu-second'],
    label: '^Move earlier$',
    role: 'menu-item'
  },
  {
    row: 'P612',
    title: 'Images row menu: Move later',
    kind: 'menu-item',
    states: ['images-banners-menu'],
    label: '^Move later$',
    role: 'menu-item'
  },
  {
    row: 'P612',
    title: 'Images row menu: Delete…',
    kind: 'menu-item',
    states: ['images-banners-menu'],
    label: '^Delete…$',
    role: 'menu-item'
  },
  {
    row: 'P614',
    title: 'Images "Delete banner?" confirm dialog',
    kind: 'text',
    states: ['images-banner-delete-confirm'],
    label: '^Delete banner\\?$',
    role: 'dialog'
  },
  {
    row: 'P614',
    title: 'Images "Delete banner" confirm button',
    kind: 'control',
    states: ['images-banner-delete-confirm'],
    id: 'images-delete-confirm',
    label: '^Delete banner$',
    role: 'button'
  },
  {
    row: 'P615',
    title: 'Images empty "No banners yet"',
    kind: 'text',
    states: ['images-banners-empty'],
    id: 'images-banners-empty',
    label: '^No banners yet$'
  },
  {
    row: 'P615',
    title: 'Images loading "Loading banners…"',
    kind: 'text',
    states: ['images-banners-loading'],
    id: 'images-banners-loading',
    label: '^Loading banners…$'
  },
  // Windows and Linux have no background effects yet (plan 258 D13; their stages are S10 and S11), so as in
  // Electron the blur and image tiles are disabled and say why. These rows prove that; the macOS rows above
  // prove the enabled tiles.
  {
    row: 'P576',
    title: '"Slight blur" background tile (Windows: disabled, says why)',
    kind: 'text',
    states: ['scene-camera-side-by-side'],
    label: '^Slight blur$',
    role: 'radio-button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  },
  {
    row: 'P576',
    title: '"Strong blur" background tile (Windows: disabled, says why)',
    kind: 'text',
    states: ['scene-camera-side-by-side'],
    label: '^Strong blur$',
    role: 'radio-button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  },
  {
    row: 'P577',
    title: 'Background image tile 1 (Windows: disabled, says why)',
    kind: 'text',
    states: ['scene-camera-side-by-side'],
    id: 'scene-background-image:builtin-bg-01',
    label: '.+',
    role: 'radio-button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  },
  {
    row: 'P577',
    title: 'Background image tile 2 (Windows: disabled, says why)',
    kind: 'text',
    states: ['scene-camera-side-by-side'],
    id: 'scene-background-image:builtin-bg-02',
    label: '.+',
    role: 'radio-button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  },
  {
    row: 'P580',
    title: 'Background disabled reason (Windows: no effects yet, before a room)',
    kind: 'text',
    states: ['scene-camera-room-disabled'],
    id: 'scene-background-reason',
    label: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  },
  {
    row: 'P586',
    title: 'Choose an image: image tile (shows >2 bundled images) (Windows: disabled, says why)',
    kind: 'text',
    states: ['scene-camera-choose-image'],
    id: 'camera-background-image-image:builtin-bg-03',
    label: '.+',
    role: 'button',
    disabled: true,
    description: 'come to (Windows|Linux) in a later update',
    platforms: ['win32', 'linux']
  }
]
