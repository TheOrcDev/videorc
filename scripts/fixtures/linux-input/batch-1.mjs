// The input harness's first proof batch (plan 260, Linux switch step 2):
// the input kinds the Linux sweeps could not drive, one or more lines each.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --mitm --scenarios scripts/fixtures/linux-input/batch-1.mjs --out <dir>
//
// Every check reads the window's accessibility tree; a line whose words have
// no node there fails by name, as a screen reader would miss them. Fake data
// only: a crash record and backend replies seeded here, no account.

import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

import { collectNodes, focusedStop } from '../../lib/parity-proof.mjs'

const nodes = (tree) => collectNodes(tree)
const find = (tree, test) => nodes(tree).find(test)
const windowTitle = (tree) => String(tree?.label ?? '')
const isSceneCard = (node) => node.role === 'button' && node.id.includes('"scene-card"')
const sceneCards = async (ui) => nodes(await ui.tree()).filter(isSceneCard)
const names = (list) => list.map((node) => node.label)
const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })

const BLOCKED_GROUPS = [
  { name: 'video', exists: true, member: false, accessible: 0, devices: 1 },
  { name: 'render', exists: true, member: false, accessible: 0, devices: 1 }
]

// Read once at launch, so in place from the first frame.
export const launch = {
  initOverrides: {
    'chatCommands.list': { ok: false, error: { code: 'io', message: 'Harness failure.' } },
    'diagnostics.linuxDesktop': { patch: { groups: BLOCKED_GROUPS } }
  }
}

/** A crash record the app has not told about yet: its bell notice shows at launch (P1523). */
export function setup({ profileDir }) {
  mkdirSync(profileDir, { recursive: true })
  writeFileSync(
    join(profileDir, 'app-crashes.json'),
    JSON.stringify({
      schemaVersion: 1,
      records: [
        {
          at: new Date(Date.now() - 60_000).toISOString(),
          appVersion: '0.38.0',
          pid: 4242,
          thread: 'main',
          message: 'harness crash record (fake)',
          location: 'scripts/fixtures/linux-input/batch-1.mjs',
          backtrace: [],
          notified: false
        }
      ]
    })
  )
}

async function bellEntries(command) {
  const state = await command('notifications-state')
  return state?.entries ?? []
}

export const scenarios = [
  {
    id: 'p018-page-chords',
    rows: [{ row: 'P018', title: 'Page-key routing', verb: 'keyboard' }],
    act: async (h, { ui, sleep }) => {
      const seen = []
      // Each chord from the page the last one opened: the second used to
      // miss (the closed page kept the focus).
      for (const [digit, page] of [
        ['2', /^Sources /],
        ['1', /^Studio /],
        ['3', /^Scene /],
        ['5', /^Output /],
        ['0', /^Library /],
        ['1', /^Studio /]
      ]) {
        const answer = await h.chord(digit, ['control'])
        await sleep(400)
        const title = windowTitle(await ui.tree())
        seen.push({ chord: `Ctrl+${digit}`, handled: answer.handled, title, ok: page.test(title) })
      }
      return {
        checks: [
          check(
            'P018',
            seen.every((step) => step.ok),
            seen.map((step) => `${step.chord} -> "${step.title}"`).join('; ')
          )
        ]
      }
    }
  },
  {
    id: 'p282-scene-alt-arrows',
    rows: [{ row: 'P282', title: 'Alt+Left / Alt+Right move a scene card', verb: 'keyboard' }],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(600)
      const before = names(await sceneCards(ui))
      if (before.length < 2) {
        return { checks: [check('P282', false, `${before.length} scene cards`)] }
      }
      await ui.focus({ name: before[0], role: 'button' })
      await h.chord('ArrowRight', ['alt'])
      await sleep(400)
      const moved = names(await sceneCards(ui))
      await h.chord('ArrowLeft', ['alt'])
      await sleep(400)
      const back = names(await sceneCards(ui))
      return {
        checks: [
          check(
            'P282',
            moved[1] === before[0] && JSON.stringify(back) === JSON.stringify(before),
            `[${before.join(', ')}] Alt+Right [${moved.join(', ')}] Alt+Left [${back.join(', ')}]`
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
      if (before.length < 2) {
        return { checks: [check('P281', false, `${before.length} scene cards`)] }
      }
      const first = before[0].label
      await h.dragBetween(
        { name: first, role: 'button' },
        { name: before[1].label, role: 'button' },
        { steps: 16, offset: { x: 30, y: 0 } }
      )
      await sleep(500)
      const after = names(await sceneCards(ui))
      const pass = after[1] === first
      // Back by the keyboard, so the next states see the default order.
      if (pass) {
        await ui.focus({ name: first, role: 'button' })
        await h.chord('ArrowLeft', ['alt'])
        await sleep(300)
      }
      return {
        checks: [
          check('P281', pass, `drag "${first}" onto "${before[1].label}": [${after.join(', ')}]`)
        ]
      }
    }
  },
  {
    id: 'p037-health-tooltip',
    rows: [{ row: 'P037', title: 'Tooltip "Open Health"', verb: 'hover' }],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(300)
      // The status bar's state button (named by the state word).
      const tip = await h.hoverTooltip({ id: 'Shell::open-health' })
      return {
        checks: [
          check(
            'P037',
            tip.shown && /Open Health/.test(tip.text),
            tip.shown
              ? `a tooltip node shows; its words in the tree: "${tip.text}" (kit Tooltip draws them in a plain div)`
              : 'no tooltip node after the hover'
          )
        ]
      }
    },
    // A look change redraws the window: hover again so each shot has the tooltip.
    restore: (h) => h.hoverTooltip({ id: 'Shell::open-health' })
  },
  {
    id: 'p1510-text-context-menu',
    rows: [{ row: 'P1510', title: 'Text context menu', verb: 'right-click' }],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(800)
      const menu = await h.contextMenu({ name: 'Title', role: 'text-input' })
      const words = names(menu.items)
      const wanted = ['Cut', 'Copy', 'Paste', 'Select All']
      return {
        checks: [
          check(
            'P1510',
            wanted.every((word) => words.includes(word)) &&
              !words.some((word) => /spell|guess/i.test(word)),
            `right-click on the Title field: [${words.join(', ')}] (no spelling rows on Linux)`
          )
        ]
      }
    },
    restore: async (h) => {
      const tree = await h.readTree()
      if (!nodes(tree).some((n) => n.role === 'menu-item')) {
        await h.contextMenu({ name: 'Title', role: 'text-input' })
      }
    },
    cleanup: [{ command: 'ui-key', params: { key: 'Escape' } }]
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
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(800)
      const tree = await ui.tree()
      const alert = find(
        tree,
        (n) => n.role === 'alert' && /Couldn.t read your chat commands/.test(n.label)
      )
      const retry = find(tree, (n) => n.role === 'button' && n.label === 'Try again' && n.focus)
      return {
        checks: [
          check(
            'P803',
            alert && retry,
            `${alert ? `alert "${alert.label}"` : 'no alert'}; ${retry ? 'button "Try again" [focus]' : 'no Try again'}`
          )
        ]
      }
    }
  },
  {
    id: 'p803-try-again-recovers',
    rows: [{ row: 'P803', title: '"Try again" reads the list again', verb: 'force-state' }],
    act: async (_h, { ui, sleep }) => {
      // The launch override is gone by now: the read succeeds.
      await ui.click({ name: 'Try again', role: 'button' })
      await sleep(1000)
      const tree = await ui.tree()
      const gone = !find(tree, (n) => /Couldn.t read your chat commands/.test(n.label))
      const list = find(tree, (n) => n.id === 'chat-commands-list')
      return {
        checks: [
          check(
            'P803',
            gone && list,
            `after Try again: alert ${gone ? 'gone' : 'still shown'}, list ${list ? `"${list.label}" shown` : 'missing'}`
          )
        ]
      }
    }
  },
  {
    id: 'p1491-linux-device-groups',
    rows: [{ row: 'P1491', title: '"Videorc can\'t open {devices}"', verb: 'force-state' }],
    // Health reads the desktop check again when it opens.
    setup: [{ rpc: { 'diagnostics.linuxDesktop': { patch: { groups: BLOCKED_GROUPS } } } }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('diagnostics')
      await sleep(1200)
      const alert = find(await ui.tree(), (n) => /^Videorc can.t open your camera/.test(n.label))
      return {
        checks: [check('P1491', alert, alert ? `${alert.role} "${alert.label}"` : 'no node for it')]
      }
    }
  },
  {
    id: 'p863-schedule-tab',
    rows: [
      {
        row: 'P863',
        title: 'Schedule dialog: Title / Description / Privacy (YouTube)',
        verb: 'tab'
      }
    ],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(600)
      await ui.click({ name: 'Upcoming', role: 'tab' })
      await sleep(600)
      await ui.click({ id: 'schedule-on-youtube' })
      await sleep(800)
      await ui.focus({ name: 'Title', role: 'text-input' })
      const walk = await h.tabWalk({ maxTabs: 20, shiftTabSteps: 4 })
      const at = (pattern) => walk.walk.findIndex((stop) => pattern.test(stop))
      const order = [at(/^text-input Title$/), at(/Description$/), at(/^radio-button Private$/)]
      return {
        checks: [
          check(
            'P863',
            order.every((index) => index >= 0) &&
              order[0] < order[1] &&
              order[1] < order[2] &&
              walk.cycled &&
              walk.backIsReverse,
            `Tab: ${walk.walk.join(' > ')}; cycles inside the dialog: ${walk.cycled}; Shift+Tab retraces: ${walk.backIsReverse}`
          )
        ],
        walk
      }
    },
    cleanup: [{ command: 'ui-key', params: { key: 'Escape' } }]
  },
  {
    id: 'p1523-crash-notice',
    rows: [
      {
        row: 'P1523',
        title: 'The crash notice on the next launch ("Videorc quit unexpectedly")',
        verb: 'force-state'
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('studio')
      const crash = (await bellEntries(command)).find((entry) => entry.key === 'app-crash')
      await ui.click({ id: 'notification-bell' })
      await sleep(700)
      const row = find(
        await ui.tree(),
        (n) => n.role === 'list-item' && n.label === 'Videorc quit unexpectedly'
      )
      return {
        checks: [
          check(
            'P1523',
            crash && row,
            `bell entry ${crash ? `"${crash.title}" (${crash.tone}, action ${crash.actions?.map((a) => a.label).join(', ')})` : 'missing'}; list-item ${row ? 'in the tree' : 'missing'}`
          )
        ]
      }
    }
  },
  {
    id: 'p1034-notification-keys',
    rows: [{ row: 'P1034', title: 'Notification centre keys', verb: 'keyboard' }],
    act: async (h, { ui, sleep, command }) => {
      // Two more entries from fake backend events (no file is written).
      for (const id of ['h-1', 'h-2']) {
        await h.force({
          event: 'replay.saveFailed',
          payload: { saveId: id, reason: 'disk', message: `Harness failure ${id}` }
        })
      }
      await sleep(400)
      const open = find(await ui.tree(), (n) => n.id === 'notification-list')
      if (!open) {
        await ui.click({ id: 'notification-bell' })
        await sleep(700)
      }
      const rows = nodes(await ui.tree()).filter(
        (n) => n.role === 'list-item' && n.id.startsWith('entry:')
      )
      if (rows.length < 3) {
        return { checks: [check('P1034', false, `${rows.length} rows in the centre`)] }
      }
      const crashRow = rows.find((n) => n.id === 'entry:app-crash')
      const steps = []
      // The focus moves in the next frame: settle before reading it.
      const stop = async () => {
        await sleep(250)
        return focusedStop(await ui.tree())
      }
      await ui.focus({ id: rows[1].id })
      const start = await stop()
      await h.chord('ArrowDown')
      const down = await stop()
      await h.chord('ArrowUp')
      const up = await stop()
      steps.push(`focus ${start}`, `Down ${down}`, `Up ${up}`)
      const beforeDelete = (await bellEntries(command)).length
      await h.chord('Delete')
      await sleep(300)
      const afterDelete = (await bellEntries(command)).length
      steps.push(`Delete ${beforeDelete} -> ${afterDelete} entries, then ${await stop()}`)
      let opened = 'no crash row'
      if (crashRow) {
        await ui.focus({ id: crashRow.id })
        await h.chord('Enter')
        await sleep(700)
        opened = windowTitle(await ui.tree())
        steps.push(`Enter on "Videorc quit unexpectedly" -> "${opened}"`)
      }
      const moved = down !== start && up === start
      return {
        checks: [
          check(
            'P1034',
            moved && afterDelete === beforeDelete - 1 && /^Health /.test(opened),
            steps.join('; ')
          )
        ]
      }
    }
  }
]
