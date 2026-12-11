// Linux proof of the last Linux switch lines (plan 260): P365 the host's
// circle with a portrait guest drawn whole over its blurred fill, P1183
// Sidekick's save error (an alert with its words), and P993 the Stream
// Manager's card keys (1 to 3 choose, Esc declines) with nothing focused.
// Fake data only: the gallery's synthetic room, a fake signed-in Premium
// account, Sidekick's settings save refused and its command answers given by
// backend-mitm (each key's answer settles the command, so its card goes).
// Run with --mitm.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/linux-switch-last.mjs --out <dir>
//
// Every check reads the windows' accessibility trees.

import { collectNodes } from '../../lib/parity-proof.mjs'
import { labOnlyProblem } from '../../lib/linux-headless-lab-guard.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)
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

// The seeded command (`stream-manager-cards-composer-seed` cards: seed-cmd-1)
// answered: a newer copy of it, settled, so no card is built from it.
const settled = (status) => ({
  status: 'listening',
  sessionId: 'seed-session-1',
  tickSeq: 999999,
  command: {
    id: 'seed-cmd-1',
    heard: 'highlight the comment from coders',
    kind: 'highlight',
    status,
    message: status === 'done' ? 'Highlighted coders_y.' : 'Cancelled.',
    candidates: [],
    at: new Date(Date.now() + 10 * 60_000).toISOString()
  }
})
const CARDS_SEED = {
  command: 'stream-manager-cards-composer-seed',
  params: {
    clear: true,
    rightPane: 'sidekick',
    sidekick: { status: 'listening', live: true, cards: true }
  },
  settleMs: 1000
}

const SAVE_ERROR =
  "Couldn't save Sidekick settings. Try again. If it keeps happening, export a support bundle from Health."
const premium = {
  'account.get': { ok: true, payload: { status: 'signed-in' } },
  'entitlements.get': {
    patch: { tier: 'premium', capabilities: [{ featureId: 'live-cohost', state: 'enabled' }] }
  }
}

// A fake signed-in Premium account, read as the app starts and again by
// each page that asks.
export const launch = { initOverrides: premium }

export const scenarios = [
  {
    id: 'p365-host-circle',
    rows: [
      {
        row: 'P365',
        title:
          'Host circle (inscribed in the tile) and a portrait drawn whole over its blurred fill',
        verb: 'force-state'
      }
    ],
    setup: [
      { command: 'gallery-seed-show-stage', params: { kind: 'host-circle' }, settleMs: 2500 }
    ],
    act: async (_h, { ui, sleep }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      await ui.openTab('studio')
      await sleep(1500)
      const tree = await ui.tree()
      const stage = find(tree, (n) => n.role === 'heading' && n.label === 'Show stage')
      const portrait = find(tree, (n) => n.label === 'Ada: upright camera, drawn whole')
      return {
        checks: [
          check(
            'P365',
            stage && portrait,
            `host-circle room: ${said(stage)}; ${said(portrait)} (the circle and the blurred fill: the shots)`
          )
        ]
      }
    },
    cleanup: [{ command: 'gallery-seed-show-stage', params: { kind: 'none' }, settleMs: 600 }]
  },
  {
    id: 'p1183-sidekick-save-error',
    rows: [{ row: 'P1183', title: 'Sidekick save error (alert)', verb: 'click' }],
    setup: [
      {
        rpc: {
          ...premium,
          'cohost.settings.set': {
            ok: false,
            error: { code: 'internal', message: 'Lab refusal (no backend save).' }
          }
        }
      }
    ],
    act: async (_h, { ui, sleep, command, mitm }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      await ui.openTab('library')
      await sleep(400)
      await ui.openTab('ai')
      await sleep(1500)
      await command('ui-click', { label: 'Chat', role: 'tab' }).catch(() => {})
      // Sidekick reads the account as it starts (it can beat the backend's
      // first answer): the fake account's change has it read it again.
      await mitm.push('account.changed', {})
      await sleep(2000)
      const page = await ui.tree()
      const control = find(
        page,
        (n) => n.label === 'Write greetings with AI' && n.role === 'switch' && n.enabled
      )
      if (!control) {
        const seen = collectNodes(page)
          .filter((n) => /greet|tone|Sign in|Premium|Reply/i.test(n.label ?? ''))
          .map((n) => `${n.role} "${n.label}"${n.enabled ? '' : ' (disabled)'}`)
          .slice(0, 10)
        return {
          checks: [check('P1183', false, `no enabled Replies control; page: ${seen.join(', ')}`)]
        }
      }
      await command('ui-click', { label: control.label, role: control.role })
      let alert = null
      for (let i = 0; i < 10 && !alert; i += 1) {
        await sleep(400)
        alert = find(await ui.tree(), (n) => n.role === 'alert' && n.label === SAVE_ERROR)
      }
      return {
        checks: [
          check('P1183', alert, `${said(control)} switched, the save refused: ${said(alert)}`)
        ]
      }
    }
  },
  {
    id: 'p993-card-keys',
    window: 'stream-manager',
    rows: [{ row: 'P993', title: 'Card keys: 1 to 3 choose, Esc declines', verb: 'press' }],
    setup: [
      { command: 'comments-window-open', settleMs: 1500 },
      CARDS_SEED,
      {
        rpc: {
          // Sidekick's answers: the same command, later, settled.
          'cohost.command.choose': { ok: true, payload: settled('done') },
          'cohost.command.cancel': { ok: true, payload: settled('cancelled') }
        }
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      const CHOICE = "Which comment? Say 'the first one' or press 1 or 2."
      const before = find(await windowTree(ui, 'stream-manager'), (n) => n.label === CHOICE)
      const focusedBefore = collectNodes(await windowTree(ui, 'stream-manager')).find(
        (n) => n.focused
      )
      // The keys go to the Stream Manager window with nothing focused in it
      // (the in-app driver; a real key reaches it the same way).
      const press = (key) => command('ui-key', { window: 'stream-manager', key })
      await press('2')
      await sleep(1500)
      const choiceGone = !find(await windowTree(ui, 'stream-manager'), (n) => n.label === CHOICE)
      // Esc declines: the card again, then Esc.
      await command(CARDS_SEED.command, CARDS_SEED.params)
      await sleep(1000)
      const again = find(await windowTree(ui, 'stream-manager'), (n) => n.label === CHOICE)
      await press('Escape')
      await sleep(1500)
      const declined = !find(await windowTree(ui, 'stream-manager'), (n) => n.label === CHOICE)
      return {
        checks: [
          check(
            'P993',
            before && !focusedBefore && choiceGone && again && declined,
            `${said(before)} with nothing focused; "2": ${choiceGone ? 'chosen, the card gone' : 'the card stays'}; the card again (${said(again)}), Esc: ${declined ? 'declined, the card gone' : 'the card stays'}`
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
