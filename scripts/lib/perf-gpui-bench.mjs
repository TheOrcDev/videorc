// Plan 261: pure helpers for the GPUI performance bench
// (`scripts/perf-gpui-bench.mjs`, `pnpm perf:gpui`). No I/O here, so the
// arithmetic that turns `ps` rows into CPU percentages and samples into
// percentiles is unit-tested (`perf-gpui-bench.test.mjs`).

/**
 * `ps -o time=` to seconds. macOS prints `M:SS.cc` with minutes past 59
 * (`123:04.56`); other systems print `[[dd-]hh:]mm:ss`. Answers NaN for
 * anything else.
 */
export function parseCpuTime(text) {
  const raw = String(text ?? '').trim()
  if (!raw) return Number.NaN
  let days = 0
  let rest = raw
  const dash = raw.indexOf('-')
  if (dash > 0) {
    days = Number(raw.slice(0, dash))
    rest = raw.slice(dash + 1)
  }
  const parts = rest.split(':')
  if (parts.length < 2 || parts.length > 3) return Number.NaN
  const numbers = parts.map(Number)
  if (numbers.some((n) => !Number.isFinite(n) || n < 0)) return Number.NaN
  const [a, b, c] = numbers
  const seconds = parts.length === 3 ? a * 3600 + b * 60 + c : a * 60 + b
  return days * 86400 + seconds
}

/** `ps -A -o pid=,ppid=,time=,rss=,comm=` rows to objects (comm may hold spaces). */
export function parsePsRows(text) {
  const rows = []
  for (const line of String(text ?? '').split('\n')) {
    const match = line.trim().match(/^(\d+)\s+(\d+)\s+(\S+)\s+(\d+)\s+(.*)$/)
    if (!match) continue
    rows.push({
      pid: Number(match[1]),
      ppid: Number(match[2]),
      cpuSeconds: parseCpuTime(match[3]),
      rssKb: Number(match[4]),
      comm: match[5]
    })
  }
  return rows
}

/** The roots and every descendant of them, by pid. */
export function processTree(rows, roots) {
  const children = new Map()
  for (const row of rows) {
    if (!children.has(row.ppid)) children.set(row.ppid, [])
    children.get(row.ppid).push(row.pid)
  }
  const seen = new Set()
  const stack = roots.filter((pid) => Number.isInteger(pid) && pid > 0)
  while (stack.length > 0) {
    const pid = stack.pop()
    if (seen.has(pid)) continue
    seen.add(pid)
    for (const child of children.get(pid) ?? []) stack.push(child)
  }
  return seen
}

/**
 * Which role a process plays: `app` (the GPUI app), `backend`, `ffmpeg`
 * (and other children of the backend), or `other`.
 */
export function processRole(row, { appPid, backendPid }) {
  if (row.pid === appPid) return 'app'
  if (row.pid === backendPid) return 'backend'
  if (/ffmpeg/i.test(row.comm)) return 'ffmpeg'
  return 'other'
}

/**
 * CPU over a window from two `ps` snapshots of the same tree, as % of one
 * core, by role and in total. A process that started inside the window
 * counts from zero; one that ended inside it is lost (its time with it), so
 * windows are taken with the tree steady.
 */
export function cpuBetween(before, after, wallSeconds, pids) {
  const start = new Map(before.map((row) => [row.pid, row]))
  const byRole = {}
  let total = 0
  for (const row of after) {
    if (!pids.tree.has(row.pid)) continue
    const was = start.get(row.pid)
    const used = Math.max(0, row.cpuSeconds - (was?.cpuSeconds ?? 0))
    if (!Number.isFinite(used)) continue
    const role = processRole(row, pids)
    byRole[role] = (byRole[role] ?? 0) + used
    total += used
  }
  const pct = (seconds) => round((seconds / wallSeconds) * 100, 2)
  return {
    totalPct: pct(total),
    byRolePct: Object.fromEntries(Object.entries(byRole).map(([role, s]) => [role, pct(s)]))
  }
}

/** `top -l 1 -stats pid,mem` MEM text (`123M`, `1.2G`, `456K`, `789B`) to MB. */
export function parseTopMem(text) {
  const match = String(text ?? '')
    .trim()
    .match(/^([\d.]+)([BKMG])\+?-?$/)
  if (!match) return Number.NaN
  const value = Number(match[1])
  const scale = { B: 1 / (1024 * 1024), K: 1 / 1024, M: 1, G: 1024 }[match[2]]
  return round(value * scale, 1)
}

/** Nearest-rank percentile of an already sorted array. */
function percentile(sorted, q) {
  if (sorted.length === 0) return null
  const rank = Math.ceil(q * sorted.length)
  return sorted[Math.min(sorted.length - 1, Math.max(0, rank - 1))]
}

/** The median: the middle value, or the mean of the two middle ones for an even count. */
function median(sorted) {
  if (sorted.length === 0) return null
  const mid = Math.floor(sorted.length / 2)
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2
}

/** Median, p95 (nearest rank), min, max and count of a list of numbers (nulls dropped). */
export function summarize(values, digits = 1) {
  const sorted = values.filter((v) => typeof v === 'number' && Number.isFinite(v))
  sorted.sort((a, b) => a - b)
  if (sorted.length === 0) return { n: 0, median: null, p95: null, min: null, max: null }
  return {
    n: sorted.length,
    median: round(median(sorted), digits),
    p95: round(percentile(sorted, 0.95), digits),
    min: round(sorted[0], digits),
    max: round(sorted[sorted.length - 1], digits)
  }
}

export function round(value, digits = 1) {
  if (value === null || value === undefined || !Number.isFinite(value)) return null
  const scale = 10 ** digits
  return Math.round(value * scale) / scale
}

/**
 * Budgets (`scripts/perf-gpui-budgets.json`) against a bench summary: every
 * metric over its ceiling, by name. A metric the run did not measure is
 * listed in `missing`, never passed silently.
 *
 * @param {Record<string, {median?: number|null, p95?: number|null}>} metrics
 * @param {Record<string, {stat: 'median'|'p95', max: number, unit?: string}>} budgets
 */
export function checkBudgets(metrics, budgets) {
  const failures = []
  const missing = []
  const passed = []
  for (const [name, budget] of Object.entries(budgets)) {
    if (name.startsWith('$')) continue
    const value = metrics[name]?.[budget.stat]
    if (typeof value !== 'number') {
      missing.push(name)
      continue
    }
    const entry = { name, stat: budget.stat, value, max: budget.max, unit: budget.unit ?? '' }
    if (value > budget.max) failures.push(entry)
    else passed.push(entry)
  }
  return { failures, missing, passed }
}

/**
 * Backend log `recording timeline mark` lines to `{kind, phase, atMs, deltaMs}`
 * (the stop path's phases, e.g. `captions-drained`).
 */
export function parseTimelineMarks(log) {
  const marks = []
  const pattern =
    /recording timeline mark kind="?(\w+)"?\s+session=(\S+)\s+phase="?([\w.-]+)"?\s+at_ms=(\d+)\s+delta_ms=(\d+)/g
  for (const match of String(log ?? '').matchAll(pattern)) {
    marks.push({
      kind: match[1],
      session: match[2],
      phase: match[3],
      atMs: Number(match[4]),
      deltaMs: Number(match[5])
    })
  }
  return marks
}

/**
 * The bench's summary: every metric's median, p95, min, max and count over
 * the runs. A phase that failed part-way (a recording that never started, a
 * stream that never came up) leaves its metrics with n = 0, never a throw.
 */
export function summarizeAll(results) {
  const q = results.quiet
  const u = results.ui
  const l = results.library
  const pick = (list, fn) => list.map(fn).filter((v) => typeof v === 'number')
  const pageAll = u.flatMap((run) => Object.values(run.pages).flat())
  const frameP95 = u.flatMap((run) =>
    Object.values(run.frameBuild).map((f) => (typeof f?.p95 === 'number' ? f.p95 : null))
  )
  const frameMedian = u.flatMap((run) =>
    Object.values(run.frameBuild).map((f) => (typeof f?.p50 === 'number' ? f.p50 : null))
  )
  return {
    launchBackendReadyMs: summarize([
      ...pick(q, (r) => r.launch?.backendReadyMs),
      ...pick(u, (r) => r.launch?.backendReadyMs)
    ]),
    launchBackendConnectedMs: summarize([
      ...pick(q, (r) => r.launch?.backendConnectedMs),
      ...pick(u, (r) => r.launch?.backendConnectedMs)
    ]),
    launchWindowMs: summarize([
      ...pick(q, (r) => r.launch?.smokeServerMs),
      ...pick(u, (r) => r.launch?.smokeServerMs)
    ]),
    launchFirstFrameMs: summarize(pick(q, (r) => r.launch?.firstPresentMs)),
    launchInteractiveMs: summarize(pick(u, (r) => r.launch?.interactiveMs)),
    idleCpuPct: summarize(
      pick(q, (r) => r.idle?.cpu.totalPct),
      2
    ),
    idleAppCpuPct: summarize(
      pick(q, (r) => r.idle?.cpu.byRolePct.app),
      2
    ),
    idleBackendCpuPct: summarize(
      pick(q, (r) => r.idle?.cpu.byRolePct.backend),
      2
    ),
    idleRedrawsPerSecond: summarize(
      pick(q, (r) => r.idle?.redrawsPerSecond),
      2
    ),
    idleEventsPerSecond: summarize(
      pick(q, (r) => r.idle?.events?.perSecond),
      2
    ),
    idleEventKbPerSecond: summarize(
      pick(q, (r) => r.idle?.events?.kbPerSecond),
      2
    ),
    idleStaticCpuPct: summarize(
      pick(q, (r) => r.idleStatic?.cpu.totalPct),
      2
    ),
    idlePatternCpuPct: summarize(
      pick(q, (r) => r.idlePattern?.cpu.totalPct),
      2
    ),
    idlePatternRedrawsPerSecond: summarize(
      pick(q, (r) => r.idlePattern?.redrawsPerSecond),
      2
    ),
    idleClipsCpuPct: summarize(
      pick(q, (r) => r.idleClips?.cpu.totalPct),
      2
    ),
    idleClipsFfmpegCpuPct: summarize(
      pick(q, (r) => r.idleClips?.cpu.byRolePct.ffmpeg),
      2
    ),
    // Linux only (`perf-gpui-linux.mjs`).
    idleAppWakeupsPerSecond: summarize(pick(q, (r) => r.idle?.wakeupsPerSecond?.app)),
    idleBackendWakeupsPerSecond: summarize(pick(q, (r) => r.idle?.wakeupsPerSecond?.backend)),
    idleBackendReapedCpuPct: summarize(
      pick(q, (r) => r.idle?.reapedChildrenPct?.backend),
      2
    ),
    memoryAppAfterTourMb: summarize(pick(u, (r) => r.idleAfterTour?.memoryMb?.app)),
    memoryAppMb: summarize(pick(q, (r) => r.idle?.memoryMb.app)),
    memoryBackendMb: summarize(pick(q, (r) => r.idle?.memoryMb.backend)),
    privateAppMb: summarize(pick(q, (r) => r.idle?.privateMb?.app)),
    privateBackendMb: summarize(pick(q, (r) => r.idle?.privateMb?.backend)),
    idlePreviewCommitsPerSecond: summarize(pick(q, (r) => r.idle?.preview?.commitsPerSecond)),
    recordPreviewCommitsPerSecond: summarize(
      pick(q, (r) => r.record?.window?.preview?.commitsPerSecond)
    ),
    recordCpuPct: summarize(
      pick(q, (r) => r.record?.window?.cpu.totalPct),
      2
    ),
    recordAppCpuPct: summarize(
      pick(q, (r) => r.record?.window?.cpu.byRolePct.app),
      2
    ),
    recordRedrawsPerSecond: summarize(
      pick(q, (r) => r.record?.window?.redrawsPerSecond),
      2
    ),
    recordStartMs: summarize(pick(q, (r) => r.record?.startMs)),
    stopToFileMs: summarize(pick(q, (r) => r.record?.stopToFileMs)),
    liveCpuPct: summarize(
      pick(q, (r) => r.live?.window?.cpu.totalPct),
      2
    ),
    liveAppCpuPct: summarize(
      pick(q, (r) => r.live?.window?.cpu.byRolePct.app),
      2
    ),
    liveRedrawsPerSecond: summarize(
      pick(q, (r) => r.live?.window?.redrawsPerSecond),
      2
    ),
    pageSwitchMs: summarize(pageAll),
    // navigate → the new page's frame painted, on the app's clock (S3).
    pageSwitchInAppMs: summarize(
      u.flatMap((run) => Object.values(run.pagesInApp ?? {}).flat()),
      2
    ),
    // Plan 261 S3: the Studio idle before the page tour and after it, in
    // the same launch (leaving a page stops its work at once).
    tourIdleBeforeCpuPct: summarize(
      pick(u, (r) => r.idleBeforeTour?.cpu.totalPct),
      2
    ),
    tourIdleAfterCpuPct: summarize(
      pick(u, (r) => r.idleAfterTour?.cpu.totalPct),
      2
    ),
    tourIdleAfterAppCpuPct: summarize(
      pick(u, (r) => r.idleAfterTour?.cpu.byRolePct.app),
      2
    ),
    tourIdleAfterRedrawsPerSecond: summarize(
      pick(u, (r) => r.idleAfterTour?.redrawsPerSecond),
      2
    ),
    frameBuildMedianMs: summarize(frameMedian, 2),
    frameBuildP95Ms: summarize(frameP95, 2),
    keystrokeMs: summarize(u.flatMap((r) => r.keystroke)),
    sceneSwitchPresentedMs: summarize(u.flatMap((r) => r.sceneSwitch.map((s) => s.presentedMs))),
    smokeRttMs: summarize(
      u.map((r) => r.smokeRttMs?.median),
      2
    ),
    libraryOpenMs: summarize(l.flatMap((r) => r.open)),
    libraryFirstOpenMs: summarize(l.map((r) => r.open[0])),
    libraryScrollFrameP95Ms: summarize(
      pick(l, (r) => r.scrollFrameMs?.p95),
      2
    )
  }
}

/**
 * Whether `binary` sits in a cargo profile folder (`…/target/debug/` or
 * `…/target/release/`), the layout the app reads as a dev build
 * (`apps/videorc/src/smoke/shell.rs` `packaged()`): anywhere else a release
 * binary runs as packaged, with its smoke server off.
 */
export function isCargoProfileBinary(binary) {
  const parts = String(binary).split(/[\\/]+/)
  const profile = parts.at(-2)
  const target = parts.at(-3)
  return target === 'target' && (profile === 'debug' || profile === 'release')
}

/**
 * The checkout and cargo profile a `target/<profile>/` binary was built in.
 * The bench may time another worktree's build, so its own `git rev-parse`
 * does not name the code under test.
 */
export function cargoBinaryLayout(binary) {
  if (!isCargoProfileBinary(binary)) return { checkout: null, profile: null }
  const parts = String(binary).split(/([\\/]+)/)
  // Drop `target`, the profile and the file name with their separators.
  const checkout = parts.slice(0, -6).join('') || null
  return { checkout, profile: parts.at(-3) }
}

/**
 * The Python used for the Library seed (`cloneSessions`). Windows has no
 * `python3` on a stock install (often a Store stub), so it uses the python.org
 * launcher; `VIDEORC_SMOKE_PYTHON_PATH` names any interpreter instead.
 */
export function pythonCommand({ platform = process.platform, env = process.env } = {}) {
  const override = env.VIDEORC_SMOKE_PYTHON_PATH
  if (override) return { command: override, args: [] }
  if (platform === 'win32') return { command: 'py', args: ['-3'] }
  return { command: 'python3', args: [] }
}

/**
 * Whether the binary is older than the checkout's HEAD commit: true means the
 * binary may not be built from that HEAD. Null when either time is missing.
 */
export function binaryPredatesCheckoutHead({ binaryModifiedAt, headCommittedAt }) {
  const modified = Date.parse(binaryModifiedAt)
  const committed = Date.parse(headCommittedAt)
  if (!Number.isFinite(modified) || !Number.isFinite(committed)) return null
  return modified < committed
}

/**
 * Stops a spawned app before its handshake, only while the child itself is
 * still running: Windows reuses PIDs, so a saved PID of an exited child may
 * name a stranger (the launcher's `treeExists` refuses the same way).
 * `signal` is app-launcher's `signalProcessGroup`. Returns whether it signalled.
 */
export function stopSpawnedChild(child, signal) {
  if (!child?.pid || child.exitCode != null || child.signalCode != null) return false
  signal(child.pid, child, 'SIGTERM')
  return true
}

/**
 * What the scene draws that moves, from `compositor.status` (kinds and rates,
 * no ids). `sources` also lists a capture the layout hides, so `sceneSources`
 * says which are visible; only there is a test pattern named. A live background
 * drawn as a still does not count. `null` when the status cannot say.
 */
export function drawnSources(status) {
  if (!status?.sources || !status.sceneSources) return null
  const visible = new Set(status.sceneSources.filter((s) => s.visible).map((s) => s.kind))
  const drawn = status.sources
    .filter(({ kind }) => visible.has(kind))
    .map(({ kind, state, sourceFps }) => ({ kind, state, sourceFps: sourceFps ?? null }))
  const add = (kind) => drawn.push({ kind, state: 'live', sourceFps: null })
  if (visible.has('test-pattern')) add('test-pattern')
  if (status.liveBackground && status.liveBackground.rendering !== 'still') add('live-background')
  return drawn
}
