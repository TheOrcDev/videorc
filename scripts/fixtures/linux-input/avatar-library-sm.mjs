// Linux proof of Avatar, Library and Stream Manager lines (plan 260, Linux
// switch): P1104 the living avatar preview (activate to react, Escape
// re-centers), P1105 its error line, P1161 a greeting's warning notes, P1335
// the Library's keys and P944 Sidekick's private toasts. Fake recordings
// (`sessions.list` answered through backend-mitm) and the Stream Manager's
// debug seed only: run with --mitm, in a lab tall enough for the avatar
// preview to be on screen.
//
//   videorc-lab --size 1920x2800 -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/avatar-library-sm.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)
const named = (tree, label) => find(tree, (n) => n.label === label)

/** Every node of the raw tree (collectNodes keeps no `selected`). */
function rawNodes(tree) {
  const out = []
  const walk = (node) => {
    if (!node) return
    out.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return out
}

export const launch = {
  initOverrides: {
    // Three fake recordings, read as the Library starts.
    'sessions.list': { ok: true, payload: { items: [1, 2, 3].map((n) => recordingAt(4 - n)) } }
  }
}
function recordingAt(n) {
  return recording(n)
}

function recording(n) {
  return {
    id: `lab-rec-${n}`,
    title: `Lab recording ${n}`,
    startedAt: `2026-12-0${n}T10:00:00Z`,
    endedAt: `2026-12-0${n}T10:05:00Z`,
    status: 'completed',
    mode: 'record',
    outputPath: `/nonexistent/lab-rec-${n}.mp4`,
    container: 'mp4',
    durationMs: 300000,
    healthEventCount: 0,
    sessionLogCount: 0,
    aiArtifactCount: 0,
    commentCount: 0
  }
}
const RECORDINGS = {
  rpc: {
    'sessions.list': { ok: true, payload: { items: [recording(3), recording(2), recording(1)] } }
  }
}

const sleepMs = (ms) => new Promise((done) => setTimeout(done, ms))
/** A window's tree: a new window's first frame takes a few seconds to arrive. */
async function windowTree(ui, window) {
  for (let i = 0; ; i += 1) {
    try {
      return await ui.tree({ window })
    } catch (error) {
      if (i >= 12 || !/did not arrive/.test(String(error?.message))) throw error
      await sleepMs(800)
    }
  }
}
/** Labels on the page matching `pattern`, for a failure's record. */
const labels = (tree, pattern) =>
  collectNodes(tree)
    .filter((n) => pattern.test(n.label ?? ''))
    .map((n) => `${n.role} "${n.label}"`)
    .slice(0, 12)
    .join(', ')

async function openFresh(ui, sleep, tab, params = {}) {
  await ui.openTab('library')
  await sleep(400)
  await ui.openTab(tab, params)
  await sleep(1500)
}

export const scenarios = [
  {
    id: 'p1104-living-preview',
    rows: [
      {
        row: 'P1104',
        title: 'Living avatar preview (activate to react, Esc re-centers)',
        verb: 'click'
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await openFresh(ui, sleep, 'avatar', { subTab: 'profile' })
      const before = find(await ui.tree(), (n) => n.label === 'Avatar preview')
      await command('ui-click', { label: 'Avatar preview', role: 'button' })
      await sleep(500)
      const clicked = rawNodes(await ui.tree()).find((n) => n.label === 'Avatar preview')
      await ui.press('Escape')
      await sleep(400)
      const after = rawNodes(await ui.tree()).find((n) => n.label === 'Avatar preview')
      return {
        checks: [
          check(
            'P1104',
            before &&
              clicked?.focused &&
              clicked?.description === 'Activate to react. Press Escape to re-center.' &&
              after,
            `${said(before)}, description "${clicked?.description ?? ''}"; after the click it has the focus: ${Boolean(clicked?.focused)}; Escape keeps it: ${Boolean(after)}`
          )
        ]
      }
    }
  },
  {
    id: 'p1105-preview-error',
    rows: [{ row: 'P1105', title: 'Avatar preview error', verb: 'force-state' }],
    setup: [
      {
        rpc: {
          'cohost.settings.get': {
            patch: { persona: { avatar: { kind: 'alive', packId: 'lab-missing-pack' } } }
          }
        }
      }
    ],
    act: async (_h, { ui, sleep }) => {
      await openFresh(ui, sleep, 'avatar', { subTab: 'profile' })
      let error = null
      for (let i = 0; i < 6 && !error; i += 1) {
        await sleep(500)
        error =
          named(await ui.tree(), 'Couldn’t load the preview.') ??
          named(await ui.tree(), "Couldn't load the preview.")
      }
      return { checks: [check('P1105', error, `an avatar pack that isn't there: ${said(error)}`)] }
    }
  },
  {
    id: 'p1161-greeting-warning',
    rows: [{ row: 'P1161', title: 'Greeting warning notes', verb: 'type' }],
    act: async (_h, { ui, sleep, command }) => {
      await openFresh(ui, sleep, 'avatar', { subTab: 'greetings' })
      await command('ui-click', { label: 'Greetings', role: 'tab' }).catch(() => {})
      await sleep(900)
      await command('ui-click', { id: 'avatar-greeting-default-follow' }).catch(() => {})
      await sleep(700)
      const page = await ui.tree()
      const box =
        find(page, (n) => / greeting text$/.test(n.label ?? '')) ??
        find(page, (n) => n.role === 'text-input' && /greeting/i.test(`${n.label} ${n.id}`))
      if (!box) {
        return {
          checks: [
            check('P1161', false, `no greeting box; page: ${labels(page, /greet|Follow|follow/)}`)
          ]
        }
      }
      {
        await command('ui-click', { label: box.label, role: box.role })
        await ui.press('a', { modifiers: ['control'] })
        await command('ui-type', { text: 'Thanks {nope}!' })
      }
      await sleep(800)
      const note = find(await ui.tree(), (n) =>
        /\{nope\} isn.t a field and stays as written\./.test(n.label ?? '')
      )
      return {
        checks: [check('P1161', note, `typed "Thanks {nope}!" into ${said(box)}: ${said(note)}`)]
      }
    }
  },
  {
    id: 'p1335-library-keys',
    rows: [{ row: 'P1335', title: 'Library keys', verb: 'press' }],
    setup: [RECORDINGS, { event: 'sessions.changed', payload: {}, settleMs: 800 }],
    act: async (_h, { ui, sleep, command }) => {
      await openFresh(ui, sleep, 'library')
      if (!named(await ui.tree(), 'Lab recording 3')) {
        // The list is read when the page asks; Refresh-like nudge: the
        // Library's own change event.
        await sleep(1500)
      }
      const page = await ui.tree()
      if (!named(page, 'Lab recording 3')) {
        return {
          checks: [
            check(
              'P1335',
              false,
              `no recordings; page: ${labels(page, /recording|Recordings|Lab/i)}`
            )
          ]
        }
      }
      const selected = async () =>
        rawNodes(await ui.tree())
          .filter(
            (n) => /^Lab recording \d$/.test(n.label ?? '') && n.role === 'list-item' && n.selected
          )
          .map((n) => n.label)
      await command('ui-click', { label: 'Lab recording 3', role: 'list-item' })
      await sleep(400)
      const afterClick = await selected()
      await ui.press('ArrowDown', { modifiers: ['shift'] })
      await sleep(300)
      const shiftDown = await selected()
      await ui.press('a', { modifiers: ['control'] })
      await sleep(300)
      const all = await selected()
      await ui.press('Escape')
      await sleep(300)
      const cleared = await selected()
      await command('ui-click', { label: 'Lab recording 1', role: 'list-item' })
      await sleep(300)
      await ui.press('Enter')
      await sleep(600)
      const rename = find(await ui.tree(), (n) => n.label === 'Rename recording')
      await ui.press('Escape')
      await sleep(400)
      await command('ui-click', { label: 'Lab recording 1', role: 'list-item' })
      await sleep(300)
      await ui.press('Delete')
      await sleep(700)
      const del = find(await ui.tree(), (n) => n.role === 'dialog' || n.role === 'alert-dialog')
      return {
        checks: [
          check(
            'P1335',
            afterClick.length === 1 &&
              shiftDown.length === 2 &&
              all.length === 3 &&
              cleared.length === 0 &&
              rename &&
              del,
            `click: ${afterClick.join(', ')}; Shift+↓: ${shiftDown.join(', ')}; Ctrl+A: ${all.length}; Esc: ${cleared.length}; Enter: ${said(rename)}; Delete: ${said(del)}`
          )
        ]
      }
    },
    restore: async () => {}
  },
  {
    id: 'p944-sidekick-toasts',
    window: 'stream-manager',
    rows: [{ row: 'P944', title: 'Stream Manager Sidekick toasts', verb: 'force-state' }],
    setup: [
      { command: 'comments-window-open', settleMs: 1500 },
      {
        command: 'stream-manager-cards-composer-seed',
        params: { clear: true, pane: 'chat', rightPane: 'activity', sidekick: { toasts: true } },
        settleMs: 1000
      }
    ],
    act: async (_h, { ui }) => {
      const tree = await windowTree(ui, 'stream-manager')
      const nodes = collectNodes(tree)
      const toasts = nodes.filter(
        (n) => n.role === 'status' && /cohost-(question|promise|dead-air)$/.test(n.id)
      )
      const titles = nodes
        .filter((n) => /cohost-(question|promise|dead-air)-title$/.test(n.id))
        .map((n) => n.label)
      return {
        checks: [
          check(
            'P944',
            toasts.length === 3 &&
              titles.some((t) => t.startsWith('Sidekick: 2 people asking:')) &&
              titles.includes('You promised: show the keyboard after this round') &&
              titles.includes("Quiet for a minute. Read a comment, or ask chat what's next."),
            `${toasts.length} status toasts: ${titles.map((t) => `"${t}"`).join(', ')}`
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
