// Stream Manager Narrow (<640 px) More menu parity proof scenarios and row specs (P1021).
// Verifies every Narrow More menu item owned in `status.rs` (hints, Hide screen, Highlight position,
// Keep on top, Hide from stream, Banners, Sounds…, Chat commands…, Open Preview, Notifications,
// Clear view) in dark, light, and Increase Contrast with a full arrow-key walk.

const CLOSE_SM = { cmd: ['comments-window-close'], wait: 400 }
const RESET_HIDDEN = {
  cmd: ['comments-window-set-hidden-from-stream', { hidden: false }],
  opt: true,
  wait: 200
}
const STUDIO_TAB = { tab: 'studio' }
const NARROW_BOUNDS = { x: 80, y: 80, width: 520, height: 720 }

export const SCENARIOS = [
  {
    id: 'p1021-narrow-idle',
    open: STUDIO_TAB,
    steps: [
      { cmd: ['comments-window-open'], wait: 1000 },
      { cmd: ['comments-window-set-bounds', NARROW_BOUNDS], wait: 800 }
    ],
    window: 'stream-manager',
    windowSteps: [
      {
        cmd: [
          'ui-find',
          { window: 'stream-manager', label: 'More Stream Manager actions', role: 'button' }
        ],
        wait: 400
      }
    ],
    close: [RESET_HIDDEN, CLOSE_SM],
    finally: [RESET_HIDDEN, CLOSE_SM]
  },
  {
    id: 'p1021-narrow-more-menu',
    open: STUDIO_TAB,
    steps: [
      { cmd: ['comments-window-open'], wait: 800 },
      { cmd: ['comments-window-set-bounds', NARROW_BOUNDS], wait: 600 }
    ],
    window: 'stream-manager',
    windowSteps: [
      {
        cmd: [
          'ui-find',
          { window: 'stream-manager', label: 'More Stream Manager actions', role: 'button' }
        ],
        wait: 400
      },
      { click: { name: 'More Stream Manager actions', role: 'button' }, wait: 600 }
    ],
    menuWalk: 16,
    close: [{ key: 'Escape' }, RESET_HIDDEN, CLOSE_SM],
    finally: [RESET_HIDDEN, CLOSE_SM]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P1021',
    title: 'Narrow More menu hint: Search chat',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Search chat$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu hint: Write in chat',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Write in chat$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu hint: Sidekick',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Sidekick$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Hide screen / Show screen',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^(Hide screen|Show screen)$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Highlight position submenu',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Highlight position$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Keep on top checkbox',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Keep on top$',
    role: 'menu-item-check-box'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Hide from stream checkbox',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Hide from stream$',
    role: 'menu-item-check-box'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Banners submenu',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Banners$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Sounds…',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Sounds…$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Chat commands…',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Chat commands…$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Open Preview',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Open Preview$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Notifications (n)',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Notifications( \\((?:[1-9]|9\\+)\\))?$',
    role: 'menu-item'
  },
  {
    row: 'P1021',
    title: 'Narrow More menu: Clear view',
    kind: 'menu-item',
    states: ['p1021-narrow-more-menu'],
    label: '^Clear view$',
    role: 'menu-item'
  }
]
