// The pure parts of the parity proof sweep (`pnpm proof:parity`, scripts/parity-proof.mjs): the quiet-Mac guard,
// the accessibility-tree helpers, the verdict per parity line and the summary a PR can cite. Nothing here launches
// an app or touches the disk beyond path checks, so it is all unit-tested (parity-proof.test.mjs).

import { relative, resolve, isAbsolute } from 'node:path'

/** The looks every state is shot in: the gallery's two plus dark with Increase Contrast forced in the app. */
export const PROOF_LOOKS = Object.freeze(['dark', 'light', 'contrast'])

/** `ui-appearance` params for a look. 'contrast' is dark with Increase Contrast forced, never the OS setting. */
// Runs `body`, then ALWAYS `cleanup` (a scenario's `finally` steps). A throwing body is returned as
// `error`; a throwing cleanup is returned as `cleanupError` and never hides the body's error.
export async function runWithCleanup(body, cleanup) {
  const outcome = {}
  try {
    await body()
  } catch (error) {
    outcome.error = error
  }
  try {
    await cleanup()
  } catch (error) {
    outcome.cleanupError = error
  }
  return outcome
}

// A click step that changes the app for its state can name how to put it back (`restore`), for a look that throws
// after the click landed: its `close` never runs, so the change would stay for every later state (P607: "Bring to
// front" left the banner in front for `sc-src-banner`). The tracker arms a step's restore once its click landed and
// drops it once the scenario's `close` ran; the scenario's cleanup runs only what is still armed (`take`), so a restore
// never runs after `close` already did it, and a step that landed twice is restored once.
export function createRestoreTracker() {
  const armed = new Map()
  return {
    landed(step) {
      if (step?.restore?.length) armed.set(step, step.restore)
    },
    closed() {
      armed.clear()
    },
    take() {
      const steps = [...armed.values()].flat()
      armed.clear()
      return steps
    }
  }
}

// One `cmd` step. `optional` (a restore step in a scenario's `finally`) skips a failure: finding
// nothing to restore, such as a window already closed, is not a failure. Any other step still throws.
// `detach` sends the command and goes on without its answer (a press whose work is held on purpose,
// so the state can show it in progress); its answer, or failure, is dropped.
export async function runCommandStep(step, run) {
  if (step.detach) {
    Promise.resolve()
      .then(() => run(step.cmd[0], step.cmd[1] ?? {}))
      .catch(() => {})
    return
  }
  try {
    await run(step.cmd[0], step.cmd[1] ?? {})
  } catch (error) {
    if (!step.optional) throw error
  }
}

/** Max scroll retries before `withScrollIntoView` gives up on an off-screen control. */
export const SCROLL_INTO_VIEW_MAX_ATTEMPTS = 12
/** Wait after `ui-scroll` so GPUI paints the scrolled frame into its accessibility tree. */
export const SCROLL_INTO_VIEW_SETTLE_MS = 200
const SCROLL_INTO_VIEW_MAX_STEP = 4000

/**
 * Parses the GPUI UI driver's viewport refusal (`<label> is outside the window (<x>, <y> in <w>×<h>);
 * scroll it into view first.`). Returns `{ x, y, width, height }`, or `null` for any other error.
 */
export function parseOutsideWindowError(message) {
  const match =
    /outside the window \((-?[\d.]+),\s*(-?[\d.]+) in ([\d.]+)[×x]([\d.]+)\); scroll it into view first/i.exec(
      String(message ?? '')
    )
  if (!match) return null
  const x = Number(match[1])
  const y = Number(match[2])
  const width = Number(match[3])
  const height = Number(match[4])
  if (![x, y, width, height].every(Number.isFinite) || width <= 0 || height <= 0) return null
  return { x, y, width, height }
}

/**
 * Scroll delta (`{ dx, dy }`, DOM wheel sign: positive reveals what is below/right) that moves an
 * off-screen target toward the centre of the viewport, so it clears any top header or bottom bar.
 */
export function scrollDeltaForOutsideWindow(outside, maxStep = SCROLL_INTO_VIEW_MAX_STEP) {
  if (!outside) return null
  const { x, y, width, height } = outside
  const clamp = (value) => Math.max(-maxStep, Math.min(maxStep, value))
  const dx = x < 0 || x >= width ? clamp(Math.round(x - width / 2)) : 0
  const dy = y < 0 || y >= height ? clamp(Math.round(y - height / 2)) : 0
  if (dx === 0 && dy === 0) return null
  return { dx, dy }
}

/**
 * Runs a pointer action (`ui-click` / `ui-type`). When GPUI refuses before dispatch because the
 * target sits outside the window, scrolls the viewport toward it and retries. Any other error (not
 * found, disabled, timeout) is rethrown without scrolling. Bounded by `maxAttempts` and bails early
 * if two consecutive scrolls leave the target at the exact same coordinates.
 */
export async function withScrollIntoView(
  action,
  {
    scroll,
    sleep = () => Promise.resolve(),
    maxAttempts = SCROLL_INTO_VIEW_MAX_ATTEMPTS,
    settleMs = SCROLL_INTO_VIEW_SETTLE_MS
  }
) {
  let previous = null
  let unchanged = 0
  for (let attempt = 0; ; attempt++) {
    try {
      return await action()
    } catch (error) {
      const outside = parseOutsideWindowError(error?.message)
      if (!outside || attempt >= maxAttempts) throw error
      const delta = scrollDeltaForOutsideWindow(outside)
      if (!delta) throw error
      if (previous && previous.x === outside.x && previous.y === outside.y) {
        unchanged += 1
        if (unchanged >= 2) throw error
      } else {
        unchanged = 0
      }
      previous = outside
      await scroll(delta)
      if (settleMs > 0) await sleep(settleMs)
    }
  }
}

// Saves the system clipboard before a scenario that presses Copy (`c`), and restores it in `finally`
// even if the scenario throws. When `read` returns null (unavailable or unsupported OS), leaves the
// clipboard untouched.
export async function withPreservedClipboard({ enabled, read, write, body }) {
  const saved = enabled ? read() : null
  try {
    return await body()
  } finally {
    if (enabled && saved !== null) {
      write(saved)
    }
  }
}

// -- reaping the apps a sweep launched (W198) ------------------------------------------------------------------------
//
// The sweep stops every app it launched by recorded pid and the pids below it. A pid-and-parent table alone is not
// enough on Windows: a process keeps its parent's pid after the parent dies, and Windows reuses pids at once. So a
// bare "parent == root" walk from a dead (or even a live) app's pid can reach processes that were never its
// children: whatever got the dead app's number, and old processes whose long-dead parent once had it. On the hosted
// runner that is the runner's own processes or the services under them. The walk below therefore takes a child only
// when it was created inside the window in which its parent held that pid.

/** How long the pid table may take. A WMI query on a loaded Windows runner can hang; cleanup must not hang with it. */
export const PROCESS_TABLE_TIMEOUT_MS = 30_000

/** The Windows table command: `<pid> <parent pid> <creation ms since epoch>` per line. */
export const WINDOWS_PROCESS_TABLE_COMMAND =
  'Get-CimInstance Win32_Process | ForEach-Object { $t = if ($_.CreationDate) { ([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds() } else { \'\' }; "$($_.ProcessId) $($_.ParentProcessId) $t" }'

/** Rows of `{ pid, ppid, created }` from `ps -axo pid=,ppid=` (created null) or the Windows command above. */
export function parseProcessTable(text) {
  const rows = []
  for (const line of String(text ?? '').split(/\r?\n/)) {
    const [pid, ppid, created] = line.trim().split(/\s+/)
    if (!/^\d+$/.test(pid ?? '') || !/^\d+$/.test(ppid ?? '')) continue
    rows.push({
      pid: Number(pid),
      ppid: Number(ppid),
      created: /^\d+$/.test(created ?? '') ? Number(created) : null
    })
  }
  return rows
}

/**
 * The pids that are this run's to stop for one launched app: the app itself while Node still holds it, and the
 * processes it (and they) started. Pure.
 *
 * - `rootAlive`: Node has not seen the app exit, so the pid is still the app's (Node holds its handle).
 * - `notBefore`: a time taken before the app was spawned; nothing created earlier was started by it.
 * - `exitedAt`: when Node saw the app exit (only when `rootAlive` is false).
 * - `requireTimes` (Windows): a child counts only with a creation time inside its parent's window. A row without a
 *   time is never taken there.
 *
 * Off Windows an exited app's orphans were handed to init (their parent is no longer its pid), so nothing can be named
 * by its pid any more and the walk returns nothing rather than reach whatever reused the number.
 */
export function ownedProcessTree(
  table,
  root,
  { rootAlive, notBefore, exitedAt = null, requireTimes }
) {
  if (!Number.isInteger(root) || root <= 0) return []
  if (!rootAlive && !requireTimes) return []
  if (requireTimes && !rootAlive && !(Number.isFinite(notBefore) && Number.isFinite(exitedAt)))
    return []
  const rootRow = table.find((row) => row.pid === root)
  const rootWindow = rootAlive
    ? { from: requireTimes ? (rootRow?.created ?? notBefore) : null, to: null }
    : { from: notBefore, to: exitedAt }
  if (requireTimes && !Number.isFinite(rootWindow.from)) return []
  const out = []
  const seen = new Set([root])
  const walk = (pid, window) => {
    for (const row of table) {
      if (row.ppid !== pid || seen.has(row.pid)) continue
      if (requireTimes) {
        if (row.created == null || row.created < window.from) continue
        if (window.to != null && row.created > window.to) continue
      }
      seen.add(row.pid)
      out.push(row.pid)
      // A child in the table is alive, so its pid is still its own: its children are the ones created after it.
      walk(row.pid, { from: row.created, to: null })
    }
  }
  walk(root, rootWindow)
  return rootAlive ? [root, ...out] : out
}

/**
 * A scenario's modifiers on this platform: the scenarios are written with macOS's ⌘ (`Meta`), which is
 * Ctrl on Windows and Linux (GPUI's `secondary`, as the app binds ⌘K/Ctrl+K). Anything else stays.
 */
export function platformModifiers(mods = [], platform = process.platform) {
  if (platform === 'darwin') return mods
  return mods.map((mod) => (/^(meta|cmd|command)$/i.test(mod) ? 'Control' : mod))
}

export function lookParams(look) {
  if (look === 'contrast') return { theme: 'dark', increaseContrast: true, reduceMotion: null }
  if (look === 'dark' || look === 'light') {
    return { theme: look, increaseContrast: false, reduceMotion: null }
  }
  throw new Error(`Unknown look: ${look}`)
}

/** Records belong outside the repo: they hold shots of a real window and may hold personal window titles. */
export function isInside(child, parent) {
  const path = relative(resolve(parent), resolve(child))
  return path === '' || (!path.startsWith('..') && !isAbsolute(path))
}

const SWAY_WINDOW_TITLE = Object.freeze({
  notes: /\bnotes\b/i,
  comments: /stream manager|comments/i,
  'stream-manager': /stream manager|comments/i,
  captions: /\bcaptions\b/i,
  preview: /\bpreview\b/i
})

export const SWAY_BOUNDS_COMMAND_ROLES = Object.freeze({
  'comments-window-set-bounds': 'comments',
  'notes-window-set-bounds': 'notes',
  'captions-window-set-bounds': 'captions',
  'preview-window-set-bounds': 'preview'
})

/**
 * Picks the Sway window belonging to `pid` for `role` (`null`/`'main'` for the main window, or a secondary window
 * role like `'notes'`, `'comments'`, `'captions'`, `'preview'`). Returns `{ id, name, focused, rect }` or `null`.
 */
export function selectSwayWindow(tree, { pid, role = null } = {}) {
  if (!tree || typeof tree !== 'object' || !Number.isFinite(pid)) return null
  const windows = []
  const walk = (node) => {
    if (!node || typeof node !== 'object') return
    if (node.pid === pid && node.rect && node.rect.width > 0 && node.rect.height > 0) {
      windows.push({
        id: node.id ?? null,
        name: String(node.name ?? ''),
        focused: node.focused === true,
        rect: {
          x: node.rect.x,
          y: node.rect.y,
          width: node.rect.width,
          height: node.rect.height
        }
      })
    }
    for (const child of node.nodes ?? []) walk(child)
    for (const child of node.floating_nodes ?? []) walk(child)
  }
  walk(tree)
  if (windows.length === 0) return null
  const byAreaDesc = (a, b) => b.rect.width * b.rect.height - a.rect.width * a.rect.height
  if (role && role !== 'main') {
    const pattern = SWAY_WINDOW_TITLE[role]
    if (pattern) {
      const titled = windows.filter((win) => pattern.test(win.name))
      if (titled.length > 0) return titled.sort(byAreaDesc)[0]
    }
    const nonMain = windows.filter((win) => !/^videorc\b/i.test(win.name))
    if (nonMain.length > 0) return nonMain.sort(byAreaDesc)[0]
  }
  const mainNamed = windows.filter((win) => /\bvideorc\b/i.test(win.name))
  if (mainNamed.length > 0) return mainNamed.sort(byAreaDesc)[0]
  return windows.sort(byAreaDesc)[0]
}

/**
 * Formats a Sway command that floats, resizes, and positions `conId` to match `bounds` inside `output`
 * (used on Wayland where clients cannot place their own windows via GPUI smoke `*-window-set-bounds`).
 */
export function buildSwayBoundsCommand(conId, bounds, output = { width: 1920, height: 1080 }) {
  if (!Number.isFinite(conId) || !bounds || typeof bounds !== 'object') return null
  if (!Number.isFinite(bounds.width) || !Number.isFinite(bounds.height)) return null
  const maxW = Math.max(200, Math.round(output?.width ?? 1920))
  const maxH = Math.max(200, Math.round(output?.height ?? 1080))
  const w = Math.max(200, Math.min(maxW, Math.round(bounds.width)))
  const h = Math.max(200, Math.min(maxH, Math.round(bounds.height)))
  const rawX = Number.isFinite(bounds.x) ? Math.round(bounds.x) : 80
  const rawY = Number.isFinite(bounds.y) ? Math.round(bounds.y) : 60
  const x = Math.max(0, Math.min(maxW - w, rawX))
  const y = Math.max(0, Math.min(maxH - h, rawY))
  return `[con_id=${Math.trunc(conId)}] floating enable, resize set width ${w} px height ${h} px, move position ${x} px ${y} px`
}

/** Formats a Sway focus command for `conId` (Wayland fallback for smoke `raise-window`). */
export function buildSwayFocusCommand(conId) {
  if (!Number.isFinite(conId)) return null
  return `[con_id=${Math.trunc(conId)}] focus`
}

// -- The quiet-Mac guard ---------------------------------------------------------------------------------------

/** Seconds since the last keyboard or mouse event from `ioreg -c IOHIDSystem` output, or null when unreadable. */
export function parseHidIdleTime(text) {
  const match = /"HIDIdleTime"\s*=\s*(\d+)/.exec(String(text ?? ''))
  return match ? Number(match[1]) / 1e9 : null
}

/** An unreadable idle time counts as a person being there. */
export function personIsPresent(idleSeconds, minIdleSeconds = 120) {
  return !(Number.isFinite(idleSeconds) && idleSeconds >= minIdleSeconds)
}

/**
 * Waits until nobody is at the machine (idle at least `minIdleSeconds`), polling `read`. Resolves true when it is
 * quiet, false when `maxMs` of waiting ran out. It never takes focus itself: the caller acts only on true.
 */
export async function waitForQuiet({
  read,
  sleep,
  log = () => {},
  label = 'walk',
  minIdleSeconds = 120,
  maxMs = 30 * 60 * 1000,
  pollMs = 15_000
}) {
  for (let waited = 0; waited <= maxMs; waited += pollMs) {
    const idle = read()
    if (!personIsPresent(idle, minIdleSeconds)) return true
    if (waited % 60_000 === 0) {
      const shown = Number.isFinite(idle) ? `${idle.toFixed(0)} s` : 'unknown'
      log(
        `${label}: a person may be at the machine (idle ${shown} < ${minIdleSeconds} s); not taking focus, waiting`
      )
    }
    await sleep(pollMs)
  }
  return false
}

// -- Accessibility tree helpers ----------------------------------------------------------------------------------

/** A node's accessible name: its label, or for static text (role `label`) its words in `value`. */
export function nodeName(node) {
  return String(
    node?.label || (node?.role === 'label' ? node.value : '') || node?.name || node?.text || ''
  )
}

/** Every node of a `ui-tree` answer, depth first, as { role, label, focus, focused, depth }. */
export function collectNodes(tree) {
  const out = []
  const walk = (node, depth) => {
    if (!node || typeof node !== 'object') return
    out.push({
      id: typeof node.id === 'string' ? node.id : '',
      role: node.role ?? '?',
      label: nodeName(node),
      focus: (node.actions ?? []).includes('focus'),
      focused: node.focused === true,
      // The tree reports `enabled: false` for a disabled control (a dump from before 2026-11-29 said enabled for all).
      enabled: node.enabled !== false,
      // What a screen reader reads after the name (a disabled button's reason, for one).
      description: node.description ?? '',
      depth
    })
    for (const child of node.children ?? []) walk(child, depth + 1)
  }
  walk(tree?.tree ?? tree, 0)
  return out
}

/** The tree as indented text lines (the `<state>-tree.txt` record). */
export function flatTree(tree) {
  return collectNodes(tree).map(
    (node) =>
      `${'  '.repeat(node.depth)}${node.role}${node.label ? ` "${node.label}"` : ''}` +
      `${node.focused ? ' [FOCUSED]' : ''}${node.focus ? ' [focus]' : ''}${node.enabled === false ? ' [disabled]' : ''}`
  )
}

// Roles whose siblings make one Tab stop with arrows inside: a radio group, and a tab list (WAI-ARIA tabs: Tab reaches
// the selected tab, arrows move between tabs).
const ROVING_ROLES = new Set(['radio-button', 'tab'])

/**
 * The labels of the radio buttons (or tabs) in the same group as `nodes[index]` (a run of sibling radio-buttons, or of
 * sibling tabs). A radio group, like a tab list, is one Tab stop (the selected one; arrow keys move inside it), so a walk
 * that reached any of them reached the group.
 */
export function radioGroupLabels(nodes, index) {
  const me = nodes[index]
  if (!ROVING_ROLES.has(me?.role)) return [me?.label]
  const sibling = (node) => node.role === me.role && node.depth === me.depth
  let start = index
  while (start > 0 && sibling(nodes[start - 1])) start--
  let end = index
  while (end + 1 < nodes.length && sibling(nodes[end + 1])) end++
  return nodes.slice(start, end + 1).map((node) => node.label)
}

/** What a Tab walk calls a stop: `role label`. */
export function stopName(node) {
  return `${node.role} ${node.label}`.trim()
}

/** The focused non-window control of a tree, as a stop name, or '(none)'. */
export function focusedStop(tree) {
  const focused = collectNodes(tree).filter((node) => node.focused && node.role !== 'window')
  return focused.map(stopName).join(' / ') || '(none)'
}

/**
 * Which node has the focus, by its place in the tree (the child index at each level) as well as its stop name. Two
 * stops can share a name (the Destinations page's "Upcoming" tab and the Upcoming/Past switch's), so a Tab walk that
 * compared names alone would take the second for the first and stop early.
 */
export function focusedKey(tree) {
  const keys = []
  const walk = (node, path) => {
    if (!node || typeof node !== 'object') return
    if (node.focused === true && node.role !== 'window') {
      keys.push(`${path.join('.')}:${node.role ?? '?'} ${nodeName(node)}`)
    }
    ;(node.children ?? []).forEach((child, index) => walk(child, [...path, index]))
  }
  walk(tree?.tree ?? tree, [])
  return keys.join(' / ') || '(none)'
}

/**
 * What Shift-Tab from the last stop must visit if it retraces the walk. A walk that cycled (shorter than the cap)
 * ends back on its first stop, so the first step back is its last stop; one that did not cycle ends on its last.
 */
export function shiftTabExpectation(walk, steps, maxTabs) {
  const cycled = walk.length < maxTabs
  return cycled ? walk.toReversed().slice(0, steps) : walk.slice(-1 - steps, -1).toReversed()
}

// -- Verdicts ------------------------------------------------------------------------------------------------------

const RECORD_SHOTS = Object.freeze(['dark', 'light', 'contrast'])

/**
 * A menu item follows the WAI-ARIA menu pattern: Tab reaches the menu's trigger, then arrows move between the items and
 * Enter or Space activate one, so the item needs no focus action of its own. A menu-item line passes with the item's name,
 * a Tab stop on its trigger (spec.trigger: { state, label }) and an arrow walk (the state's `menuWalk`, the highlighted
 * item after each ArrowDown) that visited the item.
 */
export function menuItemTab({ walk, label, triggerWalk, triggerLabel }) {
  if (!Array.isArray(walk)) return 'not run'
  // No item was ever the focused node (nothing focused, or only the menu container): the tree carries no per-item
  // highlight, so the walk proves nothing about the items. Left to a proof that can see the highlight.
  if (!walk.some((stop) => stop.startsWith('menu-item'))) return 'UNPROVEN'
  if (!walk.some((stop) => stop.includes(label))) return 'not reached'
  if (Array.isArray(triggerWalk) && !triggerWalk.some((stop) => stop.includes(triggerLabel))) {
    return 'trigger not reached'
  }
  return 'reached'
}

/**
 * Why a command's answer does not hold the `expected` fields, or null. Nested objects match field by field (extra fields
 * are fine), a RegExp tests the field as text, `{ min, max }` bounds a number, anything else is compared with `===`.
 * A `check` step throws this, so a state whose key did nothing is not reached and none of its rows pass.
 */
export function fieldsProblem(actual, expected, path = '') {
  for (const [key, want] of Object.entries(expected ?? {})) {
    const at = path ? `${path}.${key}` : key
    const got = actual?.[key]
    if (want instanceof RegExp) {
      if (!want.test(String(got ?? ''))) return `${at} is ${JSON.stringify(got)}, wanted ${want}`
    } else if (
      want &&
      typeof want === 'object' &&
      Object.keys(want).every((name) => name === 'min' || name === 'max')
    ) {
      const number = Number(got)
      if (
        typeof got !== 'number' ||
        (want.min !== undefined && number < want.min) ||
        (want.max !== undefined && number > want.max)
      )
        return `${at} is ${JSON.stringify(got)}, wanted ${JSON.stringify(want)}`
    } else if (want && typeof want === 'object') {
      const problem = fieldsProblem(got, want, at)
      if (problem) return problem
    } else if (got !== want)
      return `${at} is ${JSON.stringify(got)}, wanted ${JSON.stringify(want)}`
  }
  return null
}

/**
 * Why a tree does not show what a `check` step asks, or null: `has` names that must be in it, `lacks` names that must
 * not (a name, or `{ role, label }`), `focused` the focused stop (`role label`, as a Tab walk names it).
 */
export function treeProblem(
  tree,
  { has = [], lacks = [], enabled = [], disabled = [], focused } = {}
) {
  const nodes = collectNodes(tree)
  // A name, a RegExp for words that move a little (a playhead's "0:05" read a frame early as "0:04"), `{ role, label }`
  // when the name alone is not enough (the sidebar's Search button and Search's dialog), or `{ id }` for a node the app
  // names by id (a control whose words change with the state).
  const matches = (want) =>
    nodes.filter((node) =>
      typeof want === 'string'
        ? node.label === want
        : want instanceof RegExp
          ? want.test(node.label ?? '')
          : want.id !== undefined
            ? node.id === want.id
            : node.label === want.label && node.role === want.role
    )
  const shows = (want) => matches(want).length > 0
  const named = (want) =>
    typeof want === 'string' || want instanceof RegExp
      ? String(want)
      : want.id !== undefined
        ? `#${want.id}`
        : `${want.role} ${want.label}`
  const missing = has.find((want) => !shows(want))
  if (missing !== undefined) return `"${named(missing)}" is not in the tree`
  const present = lacks.find((want) => shows(want))
  if (present !== undefined) return `"${named(present)}" is still in the tree`
  // `enabled` / `disabled`: the node is in the tree and takes (or refuses) a press, such as the soundboard's "Stop all",
  // enabled exactly while a sound plays.
  for (const [wants, on] of [
    [enabled, true],
    [disabled, false]
  ]) {
    const wrong = wants.find((want) => {
      const found = matches(want)
      return found.length === 0 || found.some((node) => node.enabled !== on)
    })
    if (wrong !== undefined)
      return matches(wrong).length === 0
        ? `"${named(wrong)}" is not in the tree`
        : `"${named(wrong)}" is ${on ? 'disabled' : 'enabled'}`
  }
  if (focused !== undefined && focusedStop(tree) !== focused)
    return `the focus is on ${focusedStop(tree)}, wanted ${focused}`
  return null
}

/**
 * Why a row spec cannot be judged, or null. A row names what it checks with `label` (a regex source) or `words` (plain
 * strings the tree must carry); a row with neither would match every node, so it never passes.
 */
export function rowSpecProblem(spec) {
  const hasLabel = typeof spec?.label === 'string' && spec.label !== ''
  const hasWords =
    Array.isArray(spec?.words) &&
    spec.words.length > 0 &&
    spec.words.every((word) => typeof word === 'string' && word !== '')
  if (spec?.label !== undefined && !hasLabel) return 'row label must be a non-empty string'
  if (spec?.words !== undefined && !hasWords) return 'row words must be non-empty strings'
  if (!hasLabel && !hasWords) return 'row has no label or words: it checks nothing'
  if (!Array.isArray(spec?.states) || spec.states.length === 0) return 'row has no states'
  return null
}

/** At least this share of the player's slot must be lit (`session-player-sample`'s `litFraction`): black is not. */
export const PICTURE_MIN_LIT = 0.2
/** At least one grid cell's mean luma (0-255) must change this much between the first and the last read. */
export const PICTURE_MIN_CHANGE = 2

/**
 * Gap B5: why the player's slot shows no moving picture, or null when it does. `picture` is what a scenario's
 * `picture` step recorded: `{ samples: [session-player-sample answers, oldest first] }`. Every read must be lit (a
 * black slot, or one showing only the video ground, fails) and the grid must change between the first and the last
 * read (a picture that froze fails). Pure.
 */
export function playerPictureProblem(
  picture,
  { minLit = PICTURE_MIN_LIT, minChange = PICTURE_MIN_CHANGE } = {}
) {
  const samples = Array.isArray(picture?.samples) ? picture.samples : []
  if (picture?.error) return `no picture read: ${String(picture.error).slice(0, 100)}`
  if (samples.length < 2) return `no moving picture proven: ${samples.length} read(s), 2 needed`
  for (const [index, sample] of samples.entries()) {
    if (sample?.error) return `read ${index + 1}: ${String(sample.error).slice(0, 100)}`
    const lit = Number(sample?.litFraction)
    if (!Number.isFinite(lit)) return `read ${index + 1} has no litFraction`
    if (lit < minLit) {
      return `the slot is black in read ${index + 1} (${(lit * 100).toFixed(1)}% lit, ${minLit * 100}% needed)`
    }
  }
  const first = samples[0].grid
  const last = samples.at(-1).grid
  if (
    !Array.isArray(first) ||
    !Array.isArray(last) ||
    first.length === 0 ||
    first.length !== last.length
  ) {
    return 'the reads have no grids to compare'
  }
  const change = Math.max(
    ...first.map((value, cell) => Math.abs(Number(last[cell]) - Number(value)))
  )
  if (!(change >= minChange)) {
    return `the picture did not move between reads (largest cell change ${change.toFixed(2)}, ${minChange} needed)`
  }
  return null
}

/**
 * One verdict per parity line. `rows` are specs { row, title, kind: 'control'|'text', states: [ids], label: regex
 * source, words: [plain strings], role: string|null }. A `words` row passes only when the state's node names carry
 * every word (as plain text, in any nodes); a row with neither `label` nor `words` fails. `readState(id)` returns
 * { nodes, result, shots, private } for a swept state (nodes from collectNodes, result the state's `-result.json`,
 * shots { dark, light, contrast } booleans, private whether the state shows personal window titles). A control line
 * passes with its name, the `focus` action and the three shots; a text line with a node carrying its words. The Tab
 * column is separate: 'reached', 'not reached', 'skipped', 'UNPROVEN' (a walk ran and focus never moved) or 'not run';
 * only 'not reached' fails a line.
 */
export function buildVerdicts({ rows, readState }) {
  return rows.map((spec) => {
    const problem = rowSpecProblem(spec)
    // `new RegExp(undefined)` matches every node, so a row with no label is never turned into a regex.
    const rx = typeof spec.label === 'string' && spec.label !== '' ? new RegExp(spec.label) : null
    const words = Array.isArray(spec.words) ? spec.words : []
    const fits = (candidate) =>
      (!spec.role || candidate.role === spec.role) && (!spec.id || candidate.id === spec.id)
    const carries = (candidate, word) =>
      fits(candidate) && String(candidate.label ?? '').includes(word)
    // One state judged: the node the row names (by its label, else by its first word) and the words no node carries,
    // matched as plain text (they hold `·`, `+`, `/`). Label and words are always judged on the same state.
    const judge = (state) => {
      const nodes = state?.nodes ?? []
      const named = (candidate) =>
        rx ? rx.test(candidate.label) && fits(candidate) : carries(candidate, words[0])
      // Several controls may share a name (each takeover's "Move earlier", the first one disabled): a control row
      // judges the first that can take focus and is enabled, else the first by name.
      const usable = (candidate) => candidate.focus && candidate.enabled !== false
      const first = nodes.findIndex(named)
      const firstUsable =
        spec.kind === 'control'
          ? nodes.findIndex((candidate) => named(candidate) && usable(candidate))
          : -1
      return {
        at: firstUsable >= 0 ? firstUsable : first,
        missing: words.filter((word) => !nodes.some((candidate) => carries(candidate, word)))
      }
    }
    let found = null
    for (const id of problem ? [] : spec.states) {
      const state = readState(id)
      const { at, missing } = judge(state)
      if (at >= 0 && missing.length === 0) {
        found = { id, node: state.nodes[at], index: at, state }
        break
      }
    }
    const id = found?.id ?? spec.states?.[0]
    const state = found?.state ?? (id === undefined ? null : readState(id)) ?? {}
    const result = state.result ?? {}
    const reasons = []
    if (problem) reasons.push(problem)
    const missingShots = RECORD_SHOTS.filter((look) => !state.shots?.[look])
    if (missingShots.length > 0) {
      reasons.push(
        `missing shot: ${missingShots.join(', ')}${result.shotsUnavailable ? ' (the window could not be captured)' : ''}`
      )
    }
    if (result.error) {
      reasons.push(
        `state not reached${state.private ? '' : `: ${String(result.error).slice(0, 80)}`}`
      )
    }
    if (!found && !problem) {
      // Judged on the state the verdict cites (its first), so the reasons match `verdict.state`.
      const { at, missing } = judge(state)
      if (rx && at < 0) reasons.push('no node with this name in the tree')
      if (missing.length > 0) {
        reasons.push(`words not in the tree: ${missing.map((word) => `"${word}"`).join(', ')}`)
      }
      // A row that found no node never passes, even if its first state alone looks complete.
      if (reasons.length === 0) reasons.push('no node matched this row in any of its states')
    } else if (found && spec.kind === 'control' && !found.node.focus) {
      reasons.push('node has no focus action')
    }
    // A row may also name the description the node must carry and whether it must be disabled (P607: a disabled
    // button says why, to a screen reader, not only on hover).
    if (
      found &&
      spec.description &&
      !new RegExp(spec.description).test(found.node.description ?? '')
    ) {
      reasons.push('node has no matching description')
    }
    if (found && spec.disabled === true && found.node.enabled !== false) {
      reasons.push('node is not disabled')
    }
    // `picture: true` (P1353, gap B5): the node alone proves nothing about the video; the state's `picture` step must
    // have read a lit slot whose picture moved.
    if (spec.picture) {
      const pictureProblem = playerPictureProblem(result.picture)
      if (pictureProblem) reasons.push(pictureProblem)
    }

    let tab = 'n/a'
    if (spec.kind === 'menu-item') {
      const trigger = spec.trigger ? readState(spec.trigger.state) : null
      tab = menuItemTab({
        walk: result.menuWalk,
        label: found?.node.label ?? '',
        triggerWalk: trigger?.result?.tabWalk,
        triggerLabel: spec.trigger?.label ?? ''
      })
      if (found && (tab === 'not reached' || tab === 'trigger not reached')) {
        reasons.push(
          tab === 'not reached'
            ? 'the arrow walk never highlighted it'
            : 'its menu trigger was not reached by Tab'
        )
      }
    } else if (spec.kind === 'control') {
      const walk = result.tabWalk
      if (result.tabWalkSkipped) tab = 'skipped'
      else if (!Array.isArray(walk)) tab = 'not run'
      else if (walk.length < 2 || (walk.length === 1 && walk[0] === '(none)')) tab = 'UNPROVEN'
      else if (
        found &&
        radioGroupLabels(found.state.nodes, found.index).some((label) =>
          walk.some((stop) => stop.includes(label))
        )
      )
        tab = 'reached'
      else tab = 'not reached'
      if (tab === 'not reached' && found) reasons.push('Tab walk never reached it')
    }
    // A control that is disabled in the swept state proves nothing about the enabled control (it is not a Tab stop and may
    // have no focus action), and it is not a regression either: its own verdict, 'DISABLED', so a person looks. Sweep a
    // state where it is enabled before ticking the line.
    const disabled = Boolean(found && found.node.enabled === false && spec.kind !== 'text')
    if (disabled) {
      const keep = reasons.filter(
        (reason) => !/focus action|never reached it|never highlighted/.test(reason)
      )
      reasons.length = 0
      reasons.push(...keep, 'disabled in this state: sweep a state where it is enabled')
      tab = 'disabled'
    }
    const pass = reasons.length === 0
    const tabNote =
      tab === 'reached' || tab === 'n/a'
        ? ''
        : ` (${spec.kind === 'menu-item' ? 'arrows' : 'Tab'} ${tab})`
    return {
      row: spec.row,
      title: spec.title,
      kind: spec.kind,
      state: id,
      tab,
      node: found
        ? state.private
          ? `${found.node.role} (name checked, not quoted: private state)`
          : `${found.node.role} "${found.node.label}"`
        : '(none)',
      shots: missingShots.length === 0,
      verdict: pass ? `PASS${tabNote}` : disabled && reasons.length === 1 ? 'DISABLED' : 'FAIL',
      pass,
      why: reasons.join('; ') || 'ok'
    }
  })
}

/** The summary a PR can cite: the header says what a pass means, then one table row per line. */
export function renderSummary({ title, verdicts, runName, build }) {
  const pass = verdicts.filter((verdict) => verdict.pass)
  const lines = [
    `# ${title}`,
    '',
    `Run \`${runName}\`${build ? ` on build \`${build}\`` : ''}. Per line: dark, light and Increase Contrast window shots of the`,
    'state, the accessible name, the `focus` action and, where a walk ran, the Tab column.',
    '**"Accessible name" is the label the app puts in its accessibility tree (`ui-tree`), the data a screen reader reads;',
    'it is not a listening test.** A control line passes with name, `focus` action and the three shots; a text line with a',
    'node carrying its words. The Tab column is only claimed when a real walk reached the control; "UNPROVEN" means a walk',
    'ran and focus never moved, "not run" means no walk was asked for. States that show personal window titles are cited by',
    'name only: their records live in a private folder and are deleted once this summary is written.',
    '',
    `PASS ${pass.length} / FAIL ${verdicts.length - pass.length} of ${verdicts.length}.`,
    '',
    '| Row | Control | Kind | State | Tab | Tree node | 3 shots | Verdict | Why |',
    '| --- | --- | --- | --- | --- | --- | --- | --- | --- |',
    ...verdicts.map(
      (v) =>
        `| ${v.row} | ${v.title} | ${v.kind} | ${v.state} | ${v.tab} | ${v.node} | ${v.shots ? 'yes' : 'no'} | ${v.verdict} | ${v.why} |`
    )
  ]
  return `${lines.join('\n')}\n`
}
