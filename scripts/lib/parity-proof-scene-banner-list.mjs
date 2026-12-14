// Windows parity proof for the Scene page's banner list and Opacity (docs/gpui/parity.md P596, P605): the "Banners"
// section's list (each banner by name with "Showing" and its Hide), a row selecting its banner on the stage, and the
// inspector's "Opacity" slider moved one step with its arrow key and back.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area scene-banner-list \
//     --scenarios scripts/lib/parity-proof-scene-banner-list.mjs \
//     --rows scripts/lib/parity-proof-scene-banner-list.mjs
//
// The banners are the proof profile's own (banner-lower-third and banner-logo). Nothing is shown, hidden or deleted;
// the opacity is put back. Nothing records or goes live.

const SCENE = { tab: 'layout' }

export const SCENARIOS = [
  // P596: the list; its row selects the banner (the inspector's heading names it).
  {
    id: 'sbl-list',
    open: SCENE,
    steps: [
      { click: { name: 'banner-logo', role: 'button' }, wait: 900 },
      { check: { has: [{ role: 'heading', label: 'banner-logo' }], timeoutMs: 4000 } }
    ],
    close: [{ key: 'Escape', wait: 300 }]
  },
  // P605: Opacity one step down and back up.
  {
    id: 'sbl-opacity',
    open: SCENE,
    steps: [
      { click: { name: 'Select banner-lower-third' }, wait: 900 },
      { cmd: ['ui-focus', { label: 'Opacity', role: 'slider' }], wait: 300 },
      { check: { has: [{ role: 'label', label: '100%' }], timeoutMs: 3000 } },
      { key: 'ArrowLeft', wait: 700 },
      // The readout is a text node, so a screen reader hears the value move with the slider.
      { check: { has: [{ role: 'label', label: '99%' }], timeoutMs: 3000 } },
      { key: 'ArrowRight', wait: 700 },
      { check: { has: [{ role: 'label', label: '100%' }], timeoutMs: 3000 } }
    ],
    close: [{ key: 'Escape', wait: 300 }]
  }
]

const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})
const control = (row, title, states, label, role) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})

export const ROWS = [
  text('P596', 'Section "Banners"', ['sbl-list'], '^Banners$', 'heading'),
  control('P596', 'A banner row by name', ['sbl-list'], '^banner-lower-third$', 'button'),
  text('P596', 'Its "Showing"', ['sbl-list'], '^Showing$'),
  text('P596', 'Pressed, the banner is selected', ['sbl-list'], '^banner-logo$', 'heading'),
  control('P605', '"Opacity"', ['sbl-opacity'], '^Opacity$', 'slider'),
  text('P605', 'Its readout "100%"', ['sbl-opacity'], '^100%$', 'label')
]
