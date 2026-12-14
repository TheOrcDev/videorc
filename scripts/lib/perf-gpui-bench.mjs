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
