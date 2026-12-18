// Linux proof of Destinations' lock and reveals (plan 260, Linux switch):
// P684 the Livestreaming lock alert (the debug-only plan seed), P691 Ready to
// go live's Open (the card expands, scrolls into view and takes focus) and
// P807 the Stream Manager's way to Chat commands, the composer's "!" list
// and its Edit chat commands… row (the section scrolls into view and takes
// focus; the footer's Chat commands… left with the owner's fix list,
// 2026-12-17). Fake destinations only: no account, no key, no network.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/destinations.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { anchorInView, inView, rawNodes } from '../../lib/input-proof-view.mjs'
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

/** A labelled node of the left column inside the window's viewport, to scroll at. */
const leftColumnAnchor = (tree) => anchorInView(tree, { minX: 240, maxX: 900 })

/** The raw node labelled `label` (with its bounds). */
const rawNode = (tree, label) => rawNodes(tree).find((n) => n.label === label)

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
    setup: [
      { command: 'comments-window-open', settleMs: 1200 },
      {
        command: 'stream-manager-cards-composer-seed',
        params: {
          clear: true,
          pane: 'chat',
          composer: { writableProviders: ['twitch'], draft: '!' }
        },
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('studio')
      await sleep(600)
      // A bare "!" in the composer offers Edit chat commands… under the
      // viewers' commands.
      await command('ui-click', {
        label: 'Edit chat commands…',
        window: 'stream-manager',
        timeoutMs: 8000
      })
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
    cleanup: [
      { command: 'stream-manager-cards-composer-seed', params: { clear: true } },
      { command: 'comments-window-close' }
    ]
  }
]
