/**
 * The input harness (plan 260, Linux switch step 2): the inputs a parity line
 * needs beyond "open the page and read the tree", driven through the GPUI
 * app's own UI driver (`apps/videorc/src/smoke/driver.rs`), never synthetic
 * OS input. It works the same on a headless Sway, X11, macOS or Windows
 * session, and it never touches the desktop's real keyboard or pointer.
 *
 * - `chord`: a key with modifiers into the focused element (`ui-key`).
 * - `holding`: modifiers held on their own while a body runs (`ui-modifiers`),
 *   as holding Ctrl shows the sidebar's key chips.
 * - `tabWalk`: Tab from the focus until it cycles, then Shift-Tab back;
 *   answers the walk, the reverse walk and the stops it missed.
 * - `contextMenu`: a right click (`ui-click button: right`) and the menu's
 *   items read back from the tree.
 * - `dragBetween`: a pointer drag from one element's centre to another's
 *   (`ui-find` bounds, then `ui-drag`).
 * - `hoverTooltip`: the pointer left over an element (`ui-hover`) and the
 *   `tooltip` node's words read back.
 * - `force`: a state forced through a smoke command, a backend reply
 *   override or a pushed backend event (`scripts/backend-mitm.mjs`).
 *
 * Every result is read back from the window's accessibility tree, the
 * AccessKit tree the AT-SPI adapter publishes on Linux (`ui-tree`).
 */
import {
  collectNodes,
  focusedStop,
  nodeName,
  shiftTabExpectation,
  stopName
} from './parity-proof.mjs'
import { gpuiSelector } from './ui-driver.mjs'

export const DEFAULT_MAX_TABS = 80
export const DEFAULT_SHIFT_TAB_STEPS = 10
/** How long GPUI's hover delay may take to show a tooltip (it is 500 ms). */
export const TOOLTIP_WAIT_MS = 2500
/** The roles a menu's items have in the tree. */
export const MENU_ITEM_ROLES = Object.freeze([
  'menu-item',
  'menu-item-check-box',
  'menu-item-radio'
])

const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const isPoint = (target) =>
  Boolean(target) &&
  typeof target === 'object' &&
  Number.isFinite(target.x) &&
  Number.isFinite(target.y)

/** The centre of a `ui-find` element's bounds, or an error that names it. */
export function boundsCentre(element, what = 'the element') {
  const bounds = element?.bounds
  if (
    !bounds ||
    ![bounds.x, bounds.y, bounds.width, bounds.height].every((value) => Number.isFinite(value))
  ) {
    throw new Error(
      `${what} has no bounds in the accessibility tree, so the pointer has no target.`
    )
  }
  return { x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height / 2 }
}

/** Every node of a tree with one of `roles`, as `{ role, label, enabled }`. */
export function nodesWithRole(tree, roles) {
  const wanted = new Set([roles].flat())
  return collectNodes(tree)
    .filter((node) => wanted.has(node.role))
    .map(({ role, label, enabled }) => ({ role, label, enabled }))
}

/**
 * The words a tooltip node shows: its name, or its children's words (a kit
 * Label's words are its value, as `nodeName` reads them).
 */
export function tooltipText(element) {
  if (!element) return ''
  const own = nodeName(element).trim()
  if (own) return own
  return collectNodes(element)
    .map((node) => node.label.trim())
    .filter(Boolean)
    .join(' ')
}

/**
 * A Tab walk over `readTree`/`press`. From the focused stop (or `seed`'s,
 * focused first when nothing has the focus), Tab until the walk cycles or
 * `maxTabs`, then Shift-Tab back `shiftTabSteps` stops. Answers:
 * - `walk`: the stops Tab visited, in order (`role label`);
 * - `back`: the stops Shift-Tab visited;
 * - `backIsReverse`: whether Shift-Tab retraced the walk;
 * - `focusable`: the stops the tree says take the focus;
 * - `notReached`: focusable stops the walk never visited;
 * - `cycled`: whether the walk came back to where it started.
 */
export async function tabWalk({
  readTree,
  press,
  focus = null,
  seed = null,
  maxTabs = DEFAULT_MAX_TABS,
  shiftTabSteps = DEFAULT_SHIFT_TAB_STEPS,
  settleMs = 80
}) {
  const first = await readTree()
  const focusable = collectNodes(first).filter((node) => node.focus && node.role !== 'window')
  if (focusedStop(first) === '(none)' && focus) {
    const start = seed ?? focusable.find((node) => node.label)
    if (start?.label) {
      await focus({ label: start.label, role: start.role })
      await sleep(settleMs)
    }
  }
  const initial = focusedStop(await readTree())
  const walk = initial !== '(none)' ? [initial] : []
  let firstAfterTab = null
  let cycled = false
  for (let i = 0; i < maxTabs; i++) {
    await press('Tab', [])
    await sleep(settleMs)
    const here = focusedStop(await readTree())
    if (walk.length > 0 && here === walk[0]) {
      cycled = true
      break
    }
    if (firstAfterTab && here === firstAfterTab) {
      cycled = true
      break
    }
    if (i === 0 && here !== '(none)') firstAfterTab = here
    walk.push(here)
  }
  const steps = Math.min(Math.max(0, walk.length - 1), shiftTabSteps)
  const back = []
  for (let i = 0; i < steps; i++) {
    await press('Tab', ['shift'])
    await sleep(settleMs)
    back.push(focusedStop(await readTree()))
  }
  const names = focusable.map(stopName)
  return {
    walk,
    back,
    backIsReverse:
      JSON.stringify(back) === JSON.stringify(shiftTabExpectation(walk, steps, maxTabs)),
    focusable: names,
    notReached: names.filter((name) => !walk.includes(name)),
    cycled
  }
}

/**
 * The harness over one app's UI driver (`createUiDriver(smoke, { app: 'gpui' })`).
 * `mitm` is a `createMitmControl` client when the app runs behind
 * `scripts/backend-mitm.mjs`; `command(name, params)` sends any other smoke
 * command (a `studio-*` state seed).
 */
export function createInputHarness({ ui, command = null, mitm = null, window = null }) {
  const win = window ? { window } : {}
  // `ui-find` takes the window beside the selector (the driver's escape hatch).
  const inWindow = (selector) =>
    window ? { gpui: { ...gpuiSelector(selector), window } } : selector
  const readTree = () => ui.tree({ ...win })

  /** A key with modifiers into whatever has the focus; answers whether the app handled it. */
  async function chord(key, modifiers = []) {
    const answer = await ui.press(key, { modifiers, ...win })
    return { pressed: answer?.pressed ?? key, handled: answer?.handled ?? null }
  }

  /**
   * Holds `modifiers` (no key) while `body` runs, then lets go: what a
   * window sees while Ctrl is held on its own. Answers `body`'s answer.
   */
  async function holding(modifiers, body, { settleMs = 200 } = {}) {
    await ui.holdModifiers(modifiers, { ...win })
    try {
      await sleep(settleMs)
      return await body()
    } finally {
      await ui.holdModifiers([], { ...win })
    }
  }

  async function walkTabs(options = {}) {
    return tabWalk({
      readTree,
      press: (key, modifiers) => ui.press(key, { modifiers, ...win }),
      focus: (selector) => ui.focus(inWindow({ name: selector.label, role: selector.role })),
      ...options
    })
  }

  /** Right-clicks `selector`, then answers the menu items the tree shows. */
  async function contextMenu(selector, { settleMs = 250 } = {}) {
    await ui.click(inWindow(selector), { button: 'right' })
    await sleep(settleMs)
    const tree = await readTree()
    return { items: nodesWithRole(tree, MENU_ITEM_ROLES), menus: nodesWithRole(tree, 'menu') }
  }

  /** Drags from `from`'s centre to `to`'s (an element or `{ x, y }`), `offset` added at the end. */
  async function dragBetween(from, to, { steps = 12, offset = { x: 0, y: 0 }, modifiers } = {}) {
    const at = async (selector, what) =>
      isPoint(selector) ? selector : boundsCentre(await ui.waitFor(inWindow(selector)), what)
    const start = await at(from, 'the drag source')
    const end = await at(to, 'the drop target')
    const options = { steps, ...win }
    if (modifiers) options.modifiers = modifiers
    await ui.drag(start.x, start.y, end.x + offset.x, end.y + offset.y, options)
    return { from: start, to: { x: end.x + offset.x, y: end.y + offset.y } }
  }

  /** Hovers `selector` and answers the tooltip's words (or null when none showed). */
  async function hoverTooltip(selector, { timeoutMs = TOOLTIP_WAIT_MS } = {}) {
    await ui.hover(selector, { ...win })
    try {
      const tip = await ui.waitFor(inWindow({ role: 'tooltip' }), { timeoutMs })
      return { shown: true, text: tooltipText(tip), element: tip }
    } catch (error) {
      if (/Timed out waiting/.test(String(error?.message ?? error))) {
        return { shown: false, text: null, element: null }
      }
      throw error
    }
  }

  /**
   * Forces a state, one step at a time: `{ command, params }` (a smoke
   * command), `{ rpc: { method: reply } }` (backend reply overrides, see
   * `backend-mitm.mjs`), `{ event, payload }` (a pushed backend event) or
   * `{ clear: true }` (drop every override).
   */
  async function force(steps) {
    const answers = []
    for (const step of [steps].flat()) {
      if (step.command) {
        if (!command) throw new Error(`force: no smoke command sender for ${step.command}`)
        answers.push(await command(step.command, step.params ?? {}))
      } else if (step.rpc || step.event || step.clear) {
        if (!mitm) {
          throw new Error(
            'force: backend overrides need the app behind scripts/backend-mitm.mjs (mitm client).'
          )
        }
        if (step.clear) answers.push(await mitm.clear())
        if (step.rpc) answers.push(await mitm.set(step.rpc, { clear: step.replace === true }))
        if (step.event) answers.push(await mitm.push(step.event, step.payload ?? null))
      } else {
        throw new Error(`force: a step is a command, rpc, event or clear: ${JSON.stringify(step)}`)
      }
      if (step.settleMs) await sleep(step.settleMs)
    }
    return answers
  }

  return {
    readTree,
    chord,
    holding,
    tabWalk: walkTabs,
    contextMenu,
    dragBetween,
    hoverTooltip,
    force
  }
}
