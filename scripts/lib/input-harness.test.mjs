import assert from 'node:assert/strict'
import test from 'node:test'

import {
  MENU_ITEM_ROLES,
  boundsCentre,
  createInputHarness,
  nodesWithRole,
  tabWalk,
  tooltipText
} from './input-harness.mjs'

const control = (role, label, focused = false) => ({
  role,
  label,
  focused,
  actions: ['focus'],
  children: []
})
const windowOf = (children) => ({ role: 'window', label: 'Videorc', children })

/** A window whose focus Tab moves through `stops` (cycling) and Shift-Tab moves back. */
function fakeFocusRing(stops, { start = 0 } = {}) {
  let at = start
  return {
    readTree: async () =>
      windowOf(stops.map(([role, label], index) => control(role, label, index === at))),
    press: async (key, modifiers) => {
      assert.equal(key, 'Tab')
      at = (at + (modifiers.includes('shift') ? stops.length - 1 : 1)) % stops.length
    },
    at: () => at
  }
}

test('a Tab walk cycles the focus ring, and Shift-Tab retraces it', async () => {
  const ring = fakeFocusRing([
    ['button', 'Record'],
    ['button', 'Go live'],
    ['switch', 'Mute']
  ])
  const result = await tabWalk({ ...ring, settleMs: 0 })
  assert.deepEqual(result.walk, ['button Record', 'button Go live', 'switch Mute'])
  assert.equal(result.cycled, true)
  assert.deepEqual(result.back, ['switch Mute', 'button Go live'])
  assert.equal(result.backIsReverse, true)
  assert.deepEqual(result.notReached, [])
})

test('a Tab walk names the stops it never reached', async () => {
  // Tab skips "Hidden" (a focus action in the tree, never focused by Tab).
  const visible = [
    ['button', 'One'],
    ['button', 'Two']
  ]
  const ring = fakeFocusRing(visible)
  const readTree = async () => {
    const tree = await ring.readTree()
    tree.children.push(control('button', 'Hidden'))
    return tree
  }
  const result = await tabWalk({ readTree, press: ring.press, settleMs: 0 })
  assert.deepEqual(result.notReached, ['button Hidden'])
})

test('a Tab walk with nothing focused focuses the seed (or the first named stop) first', async () => {
  let focused = null
  const stops = ['A', 'B']
  const readTree = async () =>
    windowOf(stops.map((label) => control('button', label, focused === label)))
  const press = async () => {
    focused = stops[(stops.indexOf(focused) + 1) % stops.length]
  }
  const focus = async (selector) => {
    focused = selector.label
  }
  const result = await tabWalk({ readTree, press, focus, settleMs: 0 })
  assert.deepEqual(result.walk, ['button A', 'button B'])
  focused = null
  const seeded = await tabWalk({
    readTree,
    press,
    focus,
    seed: { label: 'B', role: 'button' },
    settleMs: 0
  })
  assert.equal(seeded.walk[0], 'button B')
})

test('a Tab walk stops at maxTabs when the focus never cycles', async () => {
  let n = 0
  const readTree = async () => windowOf([control('button', `Row ${n}`, true)])
  const result = await tabWalk({
    readTree,
    press: async () => {
      n += 1
    },
    maxTabs: 5,
    shiftTabSteps: 0,
    settleMs: 0
  })
  assert.equal(result.cycled, false)
  assert.equal(result.walk.length, 6)
})

test('bounds give a pointer target, or an error that says why not', () => {
  assert.deepEqual(boundsCentre({ bounds: { x: 10, y: 20, width: 100, height: 40 } }), {
    x: 60,
    y: 40
  })
  assert.throws(
    () => boundsCentre({ label: 'x' }, 'the drag source'),
    /the drag source has no bounds/
  )
})

test('menu items and tooltips are read back from the tree', () => {
  const tree = windowOf([
    {
      role: 'menu',
      label: '',
      children: [
        { role: 'menu-item', label: 'Cut', children: [] },
        { role: 'menu-item', label: 'Copy', enabled: false, children: [] },
        { role: 'menu-item-check-box', label: 'Spelling', children: [] }
      ]
    }
  ])
  assert.deepEqual(nodesWithRole(tree, MENU_ITEM_ROLES), [
    { role: 'menu-item', label: 'Cut', enabled: true },
    { role: 'menu-item', label: 'Copy', enabled: false },
    { role: 'menu-item-check-box', label: 'Spelling', enabled: true }
  ])
  assert.equal(tooltipText({ role: 'tooltip', label: 'Open Health' }), 'Open Health')
  assert.equal(
    tooltipText({
      role: 'tooltip',
      label: '',
      children: [
        { role: 'label', label: '', value: 'Mute', children: [] },
        { role: 'label', label: '', value: 'M', children: [] }
      ]
    }),
    'Mute M'
  )
})

/** A fake UI driver that records calls and answers from `answers`. */
function fakeUi(answers = {}) {
  const calls = []
  const record =
    (name) =>
    async (...args) => {
      calls.push([name, ...args])
      const answer = answers[name]
      return typeof answer === 'function' ? answer(...args) : answer
    }
  return {
    calls,
    ui: Object.fromEntries(
      ['press', 'tree', 'focus', 'click', 'waitFor', 'drag', 'hover', 'holdModifiers'].map(
        (name) => [name, record(name)]
      )
    )
  }
}

test('the harness sends chords, right clicks, drags and hovers through the UI driver', async () => {
  const { ui, calls } = fakeUi({
    press: (key, options) => ({ pressed: `${options.modifiers.join('+')}+${key}`, handled: true }),
    tree: () =>
      windowOf([{ role: 'menu', label: '', children: [{ role: 'menu-item', label: 'Rename' }] }]),
    waitFor: (selector) =>
      selector.role === 'tooltip'
        ? { role: 'tooltip', label: 'Open Health' }
        : {
            bounds:
              selector.name === 'Scene 1'
                ? { x: 0, y: 0, width: 100, height: 20 }
                : { x: 0, y: 100, width: 100, height: 20 }
          }
  })
  const harness = createInputHarness({ ui })

  assert.deepEqual(await harness.chord('k', ['meta']), { pressed: 'meta+k', handled: true })
  assert.deepEqual(calls.at(-1), ['press', 'k', { modifiers: ['meta'] }])

  const menu = await harness.contextMenu({ name: 'Scene 1', role: 'list-item' }, { settleMs: 0 })
  assert.deepEqual(calls.at(-2), [
    'click',
    { name: 'Scene 1', role: 'list-item' },
    { button: 'right' }
  ])
  assert.deepEqual(menu.items, [{ role: 'menu-item', label: 'Rename', enabled: true }])

  const dragged = await harness.dragBetween(
    { name: 'Scene 1' },
    { name: 'Scene 2' },
    { offset: { x: 0, y: 5 } }
  )
  assert.deepEqual(dragged, { from: { x: 50, y: 10 }, to: { x: 50, y: 115 } })
  assert.deepEqual(calls.at(-1), ['drag', 50, 10, 50, 115, { steps: 12 }])

  const tip = await harness.hoverTooltip({ name: 'Health', role: 'button' })
  assert.equal(tip.shown, true)
  assert.equal(tip.text, 'Open Health')
})

test('holding lets the modifiers go even when the body throws', async () => {
  const { ui, calls } = fakeUi()
  const harness = createInputHarness({ ui })
  assert.equal(await harness.holding(['control'], async () => 'chips', { settleMs: 0 }), 'chips')
  await assert.rejects(
    harness.holding(
      ['shift'],
      async () => {
        throw new Error('boom')
      },
      { settleMs: 0 }
    ),
    /boom/
  )
  assert.deepEqual(
    calls.map((call) => call.slice(0, 2)),
    [
      ['holdModifiers', ['control']],
      ['holdModifiers', []],
      ['holdModifiers', ['shift']],
      ['holdModifiers', []]
    ]
  )
})

test('a tooltip that never shows answers shown: false, not an error', async () => {
  const { ui } = fakeUi({
    waitFor: () => {
      throw new Error('Timed out waiting for role "tooltip" in the main window.')
    }
  })
  const tip = await createInputHarness({ ui }).hoverTooltip({ name: 'x' }, { timeoutMs: 1 })
  assert.deepEqual(tip, { shown: false, text: null, element: null })
})

test('a harness on another window names it on every lookup', async () => {
  const { ui, calls } = fakeUi({ waitFor: () => ({ role: 'tooltip', label: 'Pin' }) })
  const harness = createInputHarness({ ui, window: 'stream-manager' })
  await harness.hoverTooltip({ name: 'Pin', role: 'button' })
  assert.deepEqual(calls[0], [
    'hover',
    { name: 'Pin', role: 'button' },
    { window: 'stream-manager' }
  ])
  assert.deepEqual(calls[1][1], { gpui: { role: 'tooltip', window: 'stream-manager' } })
  await harness.chord('Escape')
  assert.deepEqual(calls.at(-1), ['press', 'Escape', { modifiers: [], window: 'stream-manager' }])
})

test('force sends smoke commands and backend overrides, and refuses what it cannot send', async () => {
  const sent = []
  const mitm = {
    set: async (set, options) => sent.push(['set', set, options]),
    clear: async () => sent.push(['clear']),
    push: async (event, payload) => sent.push(['push', event, payload])
  }
  const command = async (name, params) => sent.push(['command', name, params])
  const harness = createInputHarness({ ui: fakeUi().ui, command, mitm })
  await harness.force([
    { command: 'studio-go-live', params: { action: 'open' } },
    { rpc: { 'scheduled.list': { ok: true, payload: [] } } },
    { event: 'studio.notice', payload: { title: 'x' } },
    { clear: true }
  ])
  assert.deepEqual(sent, [
    ['command', 'studio-go-live', { action: 'open' }],
    ['set', { 'scheduled.list': { ok: true, payload: [] } }, { clear: false }],
    ['push', 'studio.notice', { title: 'x' }],
    ['clear']
  ])
  const bare = createInputHarness({ ui: fakeUi().ui })
  await assert.rejects(bare.force({ rpc: {} }), /backend-mitm/)
  await assert.rejects(bare.force({ command: 'x' }), /no smoke command sender/)
  await assert.rejects(bare.force({ what: 1 }), /a step is/)
})
