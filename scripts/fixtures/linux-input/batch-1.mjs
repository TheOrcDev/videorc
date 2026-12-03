// The input harness's first proof batch (plan 260, Linux switch step 2):
// one line per input kind, as `pnpm proof:linux-input` runs them.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --mitm --scenarios scripts/fixtures/linux-input/batch-1.mjs --out <dir>
//
// Every check reads the window's accessibility tree; a line whose words have
// no node there fails by name, as a screen reader would miss it.

import { collectNodes, focusedStop } from '../../lib/parity-proof.mjs'

const nodes = (tree) => collectNodes(tree)
const has = (tree, role, label) =>
  nodes(tree).some((node) => node.role === role && label.test(node.label))
const windowTitle = (tree) => String(tree?.label ?? tree?.tree?.label ?? '')
const sceneCards = async (ui) =>
  nodes(await ui.tree())
    .filter((node) => node.role === 'button' && node.id.startsWith('scene-card'))
    .map((node) => node.label)

/** A check: `pass` with what the tree showed. */
const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })

export const scenarios = [
  {
    id: 'p018-page-chords',
    rows: [{ row: 'P018', title: 'Page-key routing', verb: 'keyboard' }],
    act: async (h, { ui, sleep }) => {
      const seen = []
      for (const [digit, page] of [
        ['2', /^Sources\b/],
        ['1', /^Studio\b/]
      ]) {
        const answer = await h.chord(digit, ['control'])
        await sleep(500)
        const title = windowTitle(await ui.tree())
        seen.push({ chord: `ctrl+${digit}`, handled: answer.handled, title, ok: page.test(title) })
      }
      return {
        checks: [
          check(
            'P018',
            seen.every((step) => step.ok),
            seen.map((step) => `${step.chord} -> window "${step.title}"`).join('; ')
          )
        ],
        seen
      }
    }
  },
  {
    id: 'p282-scene-alt-arrows',
    rows: [{ row: 'P282', title: 'Alt+Left / Alt+Right move a scene card', verb: 'keyboard' }],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(800)
      const before = await sceneCards(ui)
      if (before.length < 2)
        return { checks: [check('P282', false, `${before.length} scene cards`)] }
      await ui.focus({ name: before[0], role: 'button' })
      await h.chord('ArrowRight', ['alt'])
      await sleep(500)
      const moved = await sceneCards(ui)
      await h.chord('ArrowLeft', ['alt'])
      await sleep(500)
      const back = await sceneCards(ui)
      return {
        checks: [
          check(
            'P282',
            moved[1] === before[0] && JSON.stringify(back) === JSON.stringify(before),
            `before [${before.join(', ')}], alt+right [${moved.join(', ')}], alt+left [${back.join(', ')}]`
          )
        ]
      }
    }
  },
  {
    id: 'p281-scene-drag',
    rows: [{ row: 'P281', title: 'Drag to reorder (scene cards)', verb: 'drag' }],
    act: async (h, { ui, sleep }) => {
      const before = await sceneCards(ui)
      if (before.length < 2)
        return { checks: [check('P281', false, `${before.length} scene cards`)] }
      const dragged = await h.dragBetween(
        { name: before[0], role: 'button' },
        { name: before[1], role: 'button' },
        { steps: 16, offset: { x: 20, y: 0 } }
      )
      await sleep(600)
      const after = await sceneCards(ui)
      // Put it back by the keyboard, so later states see the seeded order.
      if (after[1] === before[0]) {
        await ui.focus({ name: before[0], role: 'button' })
        await h.chord('ArrowLeft', ['alt'])
        await sleep(400)
      }
      return {
        checks: [
          check(
            'P281',
            after[1] === before[0],
            `dragged (${Math.round(dragged.from.x)},${Math.round(dragged.from.y)}) -> (${Math.round(dragged.to.x)},${Math.round(dragged.to.y)}): [${before.join(', ')}] -> [${after.join(', ')}]`
          )
        ]
      }
    }
  },
  {
    id: 'p037-health-tooltip',
    rows: [{ row: 'P037', title: 'Tooltip "Open Health"', verb: 'hover' }],
    act: async (h, { ui }) => {
      await ui.openTab('studio')
      const tip = await h.hoverTooltip({ name: 'Open Health' }).catch(async () => null)
      const shown = tip?.shown
      return {
        checks: [
          check(
            'P037',
            shown && /Open Health/.test(tip.text),
            shown
              ? `tooltip node shown; its words in the tree: "${tip.text}"`
              : 'no tooltip node after the hover'
          )
        ],
        tip
      }
    }
  },
  {
    id: 'p1510-text-context-menu',
    rows: [{ row: 'P1510', title: 'Text context menu', verb: 'right-click' }],
    act: async (h, { sleep }) => {
      await h.chord('k', ['control'])
      await sleep(500)
      const field = await h
        .readTree()
        .then((tree) => nodes(tree).find((node) => node.role === 'text-input'))
      if (!field) return { checks: [check('P1510', false, 'no text field after ctrl+k')] }
      const menu = await h.contextMenu({ name: field.label, role: 'text-input' })
      const words = menu.items.map((item) => item.label)
      const wanted = ['Cut', 'Copy', 'Paste', 'Select All']
      return {
        checks: [
          check(
            'P1510',
            wanted.every((word) => words.some((label) => label.startsWith(word))),
            `right-click on "${field.label}": [${words.join(', ')}]`
          )
        ]
      }
    },
    cleanup: [{ command: 'ui-key', params: { key: 'Escape' } }]
  },
  {
    id: 'p1034-notification-keys',
    rows: [{ row: 'P1034', title: 'Notification centre keys', verb: 'keyboard' }],
    act: async (h, { ui, sleep, command }) => {
      for (const n of [1, 2]) {
        await ui.toast('info', `Harness notice ${n}`, { durationMs: 2000 })
        await sleep(200)
      }
      await sleep(2500)
      await command('open-tab', { tab: 'notifications' }).catch(() => null)
      await sleep(600)
      const tree = await ui.tree()
      const rows = nodes(tree).filter((node) => /Harness notice/.test(node.label) && node.focus)
      if (rows.length < 2) {
        return { checks: [check('P1034', false, `${rows.length} notice rows in the tree`)] }
      }
      await ui.focus({ name: rows[0].label, role: rows[0].role })
      const start = focusedStop(await ui.tree())
      await h.chord('ArrowDown')
      await sleep(200)
      const down = focusedStop(await ui.tree())
      await h.chord('ArrowUp')
      await sleep(200)
      const up = focusedStop(await ui.tree())
      await h.chord('Delete')
      await sleep(400)
      const left = nodes(await ui.tree()).filter((node) => /Harness notice/.test(node.label))
      return {
        checks: [
          check(
            'P1034',
            down !== start && up === start && left.length < rows.length,
            `focus ${start} -> down ${down} -> up ${up}; Delete left ${left.length} of ${rows.length}`
          )
        ]
      }
    }
  },
  {
    id: 'p803-chat-commands-error',
    rows: [
      {
        row: 'P803',
        title: '"Couldn\'t read your chat commands." + "Try again"',
        verb: 'force-state'
      }
    ],
    setup: [{ rpc: { 'chatCommands.list': { ok: false } } }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(1200)
      const tree = await ui.tree()
      const alert = has(tree, 'alert', /Couldn.t read your chat commands/)
      const retry = has(tree, 'button', /^Try again$/)
      return {
        checks: [
          check(
            'P803',
            alert && retry,
            `alert node ${alert ? 'yes' : 'no'}, "Try again" button ${retry ? 'yes' : 'no'}`
          )
        ]
      }
    }
  },
  {
    id: 'p1491-linux-device-groups',
    rows: [{ row: 'P1491', title: '"Videorc can\'t open {devices}"', verb: 'force-state' }],
    setup: [
      {
        rpc: {
          'diagnostics.linuxDesktop': {
            patch: {
              groups: [
                { name: 'video', exists: true, member: false, accessible: 0, devices: 1 },
                { name: 'render', exists: true, member: false, accessible: 0, devices: 1 }
              ]
            }
          }
        }
      }
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('diagnostics')
      await sleep(1500)
      const tree = await ui.tree()
      const alert = nodes(tree).find((node) => /^Videorc can.t open /.test(node.label))
      return {
        checks: [
          check('P1491', Boolean(alert), alert ? `${alert.role} "${alert.label}"` : 'no alert node')
        ]
      }
    }
  },
  {
    id: 'p863-schedule-tab',
    rows: [
      {
        row: 'P863',
        title: 'Schedule dialog Tab order (Title / Description / Privacy)',
        verb: 'tab'
      }
    ],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(800)
      await ui.click({ name: 'Schedule', role: 'button' }, { timeoutMs: 4000 }).catch(() => null)
      await sleep(800)
      const walk = await h.tabWalk({ maxTabs: 30 })
      const at = (pattern) => walk.walk.findIndex((stop) => pattern.test(stop))
      const order = [at(/Title/), at(/Description/), at(/Public|Unlisted|Private|Privacy/)]
      return {
        checks: [
          check(
            'P863',
            order.every((index) => index >= 0) && order[0] < order[1] && order[1] < order[2],
            `walk: ${walk.walk.join(' > ')}; reverse ok: ${walk.backIsReverse}`
          )
        ],
        walk
      }
    }
  },
  {
    id: 'p1468-first-run-nothing-to-grant',
    rows: [{ row: 'P1468', title: '"Nothing to grant here" empty state', verb: 'force-state' }],
    act: async (_h, { ui, sleep, command }) => {
      await command('first-run-open', {}).catch(() => null)
      await sleep(800)
      const tree = await ui.tree()
      const empty = nodes(tree).find((node) => /Nothing to grant here/.test(node.label))
      return {
        checks: [
          check('P1468', Boolean(empty), empty ? `${empty.role} "${empty.label}"` : 'no node')
        ]
      }
    }
  }
]
