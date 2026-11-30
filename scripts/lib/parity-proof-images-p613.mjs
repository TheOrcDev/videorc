// Visual + AccessKit parity proof scenarios and rows for P613:
// Images -> Banners drag-reorderable list items, keyboard reorder coexistence,
// and inline row rename (Enter commits, Escape cancels).
//
// Live pointer drag-reorder, Alt+Left/Alt+Right keyboard reorder coexistence,
// and inline rename Enter/Escape/validation are additionally verified end-to-end
// by `scripts/smoke-images-p613-parity.mjs`.

const ASSETS_TAB = { tab: 'assets' }
const ESC = [{ key: 'Escape', wait: 200 }]
const SCROLL_BANNERS = { scroll: { dy: 450 }, wait: 250 }

export const SCENARIOS = [
  // P613: Focusable, drag-reorderable banner list items on Images page
  {
    id: 'img-p613-banners-list',
    open: ASSETS_TAB,
    steps: [
      SCROLL_BANNERS,
      { cmd: ['ui-focus', { role: 'list-item', label: 'banner-lower-third' }], wait: 150 }
    ],
    close: [],
    finally: [{ scroll: { dy: -1200 }, wait: 150 }]
  },

  // P613: Inline banner rename input right inside the banner row
  {
    id: 'img-p613-inline-rename',
    open: ASSETS_TAB,
    steps: [
      SCROLL_BANNERS,
      { click: { role: 'button', name: 'Actions for banner-lower-third' }, wait: 300 },
      { click: { role: 'menu-item', name: 'Rename…' }, wait: 350 }
    ],
    close: ESC,
    finally: [...ESC, { scroll: { dy: -1200 }, wait: 150 }]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P613',
    title: 'Draggable/focusable banner row (first)',
    kind: 'control',
    states: ['img-p613-banners-list'],
    role: 'list-item',
    label: '^banner-lower-third$'
  },
  {
    row: 'P613',
    title: 'Draggable/focusable banner row (second)',
    kind: 'control',
    states: ['img-p613-banners-list'],
    role: 'list-item',
    label: '^banner-logo$'
  },
  {
    row: 'P613',
    title: 'Inline banner rename input',
    kind: 'control',
    states: ['img-p613-inline-rename'],
    role: 'text-input',
    label: '^Rename banner-lower-third$'
  }
]
