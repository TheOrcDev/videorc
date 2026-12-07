// Linux proof of Destinations' lock and reveals (plan 260, Linux switch):
// P684 the Livestreaming lock alert (the debug-only plan seed), P691 Ready to
// go live's Open (the card expands, scrolls into view and takes focus) and
// P807 the Stream Manager's ⋯ Chat commands… (the section scrolls into view
// and takes focus). Fake destinations only: no account, no key, no network.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/destinations.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { collectNodes, focusedStop } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const LOCK = "Livestreaming isn't included in your plan."
const NOW = '2026-12-04T10:00:00Z'

function target(id, platform, label, extra = {}) {
  return {
    id,
    platform,
    label,
    enabled: true,
    serverUrl: 'rtmp://127.0.0.1:1/live',
    urlMode: 'server-and-key',
    streamKeyPresent: true,
    authMode: 'manual-rtmp',
    outputOrientation: 'horizontal',
    createdAt: NOW,
    updatedAt: NOW,
    ...extra
  }
}
const TARGETS = [
  target('custom', 'custom', 'Custom RTMP'),
  target('twitch', 'twitch', 'Twitch'),
  target('youtube', 'youtube', 'YouTube'),
  // No stream key: Ready to go live offers Open for it.
  target('kick', 'kick', 'Kick', { streamKeyPresent: false, serverUrl: '' })
]

/** Every node of the raw tree, with its bounds and `visible` (collectNodes keeps neither). */
function rawNodes(tree) {
  const out = []
  const walk = (node) => {
    if (!node || typeof node !== 'object') return
    out.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return out
}

/** The window's height: the lowest edge of anything shown (the root has no bounds). */
function windowBottom(tree) {
  return Math.max(
    ...rawNodes(tree)
      .filter((n) => n.visible !== false && n.bounds)
      .map((n) => n.bounds.y + n.bounds.height)
  )
}

/** A labelled node of the left column that is in view, to scroll at. */
function leftColumnAnchor(tree) {
  const bottom = windowBottom(tree)
  return rawNodes(tree).find(
    (n) =>
      n.label &&
      n.visible !== false &&
      n.bounds &&
      n.bounds.x > 240 &&
      n.bounds.x < 900 &&
      n.bounds.y > 200 &&
      n.bounds.y + n.bounds.height < bottom - 100
  )
}

/** The raw node labelled `label` (its bounds and `visible`). */
const rawNode = (tree, label) => rawNodes(tree).find((n) => n.label === label)

/** Whether a node is shown: not clipped away, and inside the window. */
function inView(tree, node) {
  const b = node?.bounds
  if (!b || node.visible === false) return false
  return b.y >= 0 && b.y + b.height <= windowBottom(tree)
}

export const scenarios = [
  {
    id: 'p684-livestreaming-lock',
    rows: [{ row: 'P684', title: 'Livestreaming LockAlert', verb: 'force-state' }],
    setup: [
      {
        command: 'studio-destinations-parity-seed',
        params: { livestreamingLocked: LOCK },
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(1000)
      const alert = collectNodes(await ui.tree()).find((n) => n.label === LOCK)
      return { checks: [check('P684', alert, `a plan without Livestreaming: ${said(alert)}`)] }
    },
    cleanup: [{ command: 'studio-destinations-parity-seed', params: { livestreamingLocked: null } }]
  },
  {
    id: 'p691-open-reveals-the-card',
    rows: [
      { row: 'P691', title: 'Open expands, scrolls and focuses a destination card', verb: 'click' }
    ],
    setup: [
      {
        command: 'studio-capture-configure',
        params: {
          config: {
            streamEnabled: true,
            streaming: {
              enabled: true,
              mode: 'multi',
              targets: TARGETS,
              enabledTargetIds: TARGETS.map((t) => t.id)
            }
          }
        },
        settleMs: 1000
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('live')
      await sleep(1000)
      // Ready to go live sits below the fold: scroll down to it, as a person
      // does, then press its Open.
      // Ready to go live sits far down the left column: scroll that column
      // (at a node of it in view, the pointer over it as a person's would be)
      // until its Open is on screen, then press Open.
      let clicked = false
      for (let step = 0; step < 8 && !clicked; step += 1) {
        clicked = await ui
          .click({ id: 'ready-open-kick' }, { timeoutMs: 1000 })
          .then(() => true)
          .catch(() => false)
        if (clicked) break
        const anchor = leftColumnAnchor(await ui.tree())
        if (!anchor) break
        await command('ui-scroll', { dy: 500, label: anchor.label, role: anchor.role })
        await sleep(400)
      }
      await sleep(1200)
      const tree = await ui.tree()
      const focused = focusedStop(tree)
      const card = rawNode(tree, 'Kick destination')
      return {
        checks: [
          check(
            'P691',
            clicked && /Kick destination/.test(focused ?? '') && inView(tree, card),
            `Open ${clicked ? 'pressed' : 'never reached'}; after it: focus ${focused ?? 'none'}; card ${said(card)} ${inView(tree, card) ? 'in view' : 'out of view'}`
          )
        ]
      }
    }
  },
  {
    id: 'p807-chat-commands-reveal',
    rows: [{ row: 'P807', title: 'Reveal from Stream Manager "Chat commands…"', verb: 'click' }],
    setup: [{ command: 'comments-window-open', settleMs: 1200 }],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('studio')
      await sleep(600)
      // A wide Stream Manager shows Chat commands… in its status bar; a narrow
      // one keeps it in the ⋯ menu.
      const inline = await command('ui-click', {
        label: 'Chat commands…',
        role: 'button',
        window: 'stream-manager',
        timeoutMs: 8000
      }).catch(() => null)
      if (!inline) {
        await command('ui-click', {
          label: 'More Stream Manager actions',
          role: 'button',
          window: 'stream-manager',
          timeoutMs: 8000
        })
        await sleep(600)
        await command('ui-click', {
          label: 'Chat commands…',
          role: 'menu-item',
          window: 'stream-manager',
          timeoutMs: 8000
        })
      }
      await sleep(1500)
      const tree = await ui.tree()
      const focused = focusedStop(tree)
      const section = rawNodes(tree).find((n) => n.role === 'group' && n.label === 'Chat commands')
      return {
        checks: [
          check(
            'P807',
            /^Destinations /.test(String(tree?.label ?? '')) &&
              /Chat commands/.test(focused ?? '') &&
              inView(tree, section),
            `window "${tree?.label}"; focus ${focused ?? 'none'}; section ${said(section)} ${inView(tree, section) ? 'in view' : 'out of view'}`
          )
        ]
      }
    },
    cleanup: [{ command: 'comments-window-close' }]
  }
]
