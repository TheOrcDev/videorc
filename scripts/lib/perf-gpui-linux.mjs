// Plan 280: the Linux sampler of the GPUI performance bench
// (`scripts/perf-gpui-bench.mjs`, `pnpm perf:gpui`). `ps` rounds CPU time to
// whole seconds on Linux and has no footprint, so this reads `/proc`:
//
// - CPU: `/proc/<pid>/stat` utime + stime (10 ms ticks), in the row shape
//   `processTree` and `cpuBetween` take.
// - Wakeups: voluntary context switches summed over a process's threads. An
//   idle app that polls shows here before it shows in CPU.
// - Reaped children: the CPU of children that started and ended in between
//   (cutime + cstime), which no pair of process lists can see. FFmpeg's whole
//   run lands here in the window it ends in, so read it on steady windows.
// - Threads: CPU by thread name, so a window names what it spent its time on.
// - Memory: PSS (shared pages split between their users) and anonymous
//   memory from `smaps_rollup`.
//
// The parsers are pure and tested (`perf-gpui-linux.test.mjs`).

import { readFileSync, readdirSync } from 'node:fs'

import { cpuBetween, processTree, round } from './perf-gpui-bench.mjs'

/** USER_HZ: fixed at 100 for every Linux ABI userspace sees. */
const TICKS_PER_SECOND = 100

/** One `/proc/<pid>/stat` line; the name is in parentheses and may hold any character. */
export function parseProcStat(text) {
  const raw = String(text ?? '')
  const open = raw.indexOf('(')
  const close = raw.lastIndexOf(')')
  if (open < 0 || close < open) return null
  const pid = Number(raw.slice(0, open).trim())
  const fields = raw
    .slice(close + 1)
    .trim()
    .split(/\s+/)
  // After the name: state, ppid, … utime is field 14 and stime 15 of the
  // line, cutime 16, cstime 17, starttime 22 (proc_pid_stat(5)), so 11, 12,
  // 13, 14 and 19 here.
  const ppid = Number(fields[1])
  const ticks = Number(fields[11]) + Number(fields[12])
  const reapedTicks = Number(fields[13]) + Number(fields[14])
  const startTicks = Number(fields[19])
  if (![pid, ppid, ticks, reapedTicks, startTicks].every(Number.isFinite)) return null
  return {
    pid,
    ppid,
    comm: raw.slice(open + 1, close),
    cpuSeconds: ticks / TICKS_PER_SECOND,
    reapedSeconds: reapedTicks / TICKS_PER_SECOND,
    startTicks
  }
}

/** `voluntary_ctxt_switches` of a `/proc/<pid>/task/<tid>/status`. */
export function parseVoluntarySwitches(text) {
  const match = String(text ?? '').match(/^voluntary_ctxt_switches:\s+(\d+)/m)
  return match ? Number(match[1]) : null
}

/** PSS, RSS and anonymous memory of a `smaps_rollup`, in MB. */
export function parseSmapsRollup(text) {
  const mb = (field) => {
    const match = String(text ?? '').match(new RegExp(`^${field}:\\s+(\\d+) kB`, 'm'))
    return match ? round(Number(match[1]) / 1024, 1) : null
  }
  return { pss: mb('Pss'), rss: mb('Rss'), anonymous: mb('Anonymous') }
}

function read(path) {
  try {
    return readFileSync(path, 'utf8')
  } catch {
    // The process or thread ended between the listing and the read.
    return null
  }
}

function numericEntries(path) {
  try {
    return readdirSync(path).filter((name) => /^\d+$/.test(name))
  } catch {
    return []
  }
}

/** Every process, plus the threads of `detailed` pids. */
export function linuxSnapshot(detailed = []) {
  const rows = []
  for (const name of numericEntries('/proc')) {
    const row = parseProcStat(read(`/proc/${name}/stat`))
    if (row) rows.push(row)
  }
  const threads = {}
  for (const pid of detailed) {
    threads[pid] = []
    for (const tid of numericEntries(`/proc/${pid}/task`)) {
      const stat = parseProcStat(read(`/proc/${pid}/task/${tid}/stat`))
      const switches = parseVoluntarySwitches(read(`/proc/${pid}/task/${tid}/status`))
      if (stat && switches !== null) {
        threads[pid].push({
          tid: stat.pid,
          name: stat.comm,
          startTicks: stat.startTicks,
          cpuSeconds: stat.cpuSeconds,
          switches
        })
      }
    }
  }
  return { rows, threads }
}

/**
 * Wakeups a second and CPU by thread name between two samples of one
 * process's threads. A thread that started inside the window counts from
 * zero; one that ended inside it is lost, so windows are taken steady.
 */
export function threadsBetween(before, after, seconds, top = 12) {
  const key = (thread) => `${thread.tid}:${thread.startTicks}`
  const start = new Map(before.map((thread) => [key(thread), thread]))
  const byName = new Map()
  let switches = 0
  for (const thread of after) {
    const was = start.get(key(thread))
    const used = thread.cpuSeconds - (was?.cpuSeconds ?? 0)
    const woke = thread.switches - (was?.switches ?? 0)
    switches += woke
    const entry = byName.get(thread.name) ?? { name: thread.name, count: 0, cpu: 0, woke: 0 }
    entry.count += 1
    entry.cpu += used
    entry.woke += woke
    byName.set(thread.name, entry)
  }
  const threads = [...byName.values()]
    .map((entry) => ({
      name: entry.name,
      count: entry.count,
      cpuPct: round((entry.cpu / seconds) * 100, 2),
      wakeupsPerSecond: round(entry.woke / seconds, 1)
    }))
    .sort((a, b) => b.cpuPct - a.cpuPct || b.wakeupsPerSecond - a.wakeupsPerSecond)
    .slice(0, top)
  return { wakeupsPerSecond: round(switches / seconds, 1), threads }
}

/** One process's PSS, RSS and anonymous memory now, in MB. */
export const appMemoryMb = (pid) => parseSmapsRollup(read(`/proc/${pid}/smaps_rollup`))

/** CPU of the children `pid` reaped between two row lists, as % of one core. */
export function reapedPct(before, after, pid, seconds) {
  const reaped = (rows) => rows.find((row) => row.pid === pid)?.reapedSeconds
  const used = reaped(after) - reaped(before)
  return Number.isFinite(used) ? round((used / seconds) * 100, 2) : null
}

/** One window's measurement, in the bench's shape. */
export function linuxMeasurement(before, after, seconds, { appPid, backendPid }) {
  const tree = processTree(after.rows, [appPid, backendPid])
  const roles = { app: appPid, backend: backendPid }
  const memoryMb = {}
  const anonymousMb = {}
  const wakeupsPerSecond = {}
  const reapedChildrenPct = {}
  const threads = {}
  for (const [role, pid] of Object.entries(roles)) {
    const memory = appMemoryMb(pid)
    memoryMb[role] = memory.pss
    anonymousMb[role] = memory.anonymous
    const seen = threadsBetween(before.threads[pid] ?? [], after.threads[pid] ?? [], seconds)
    wakeupsPerSecond[role] = seen.wakeupsPerSecond
    threads[role] = seen.threads
    reapedChildrenPct[role] = reapedPct(before.rows, after.rows, pid, seconds)
  }
  return {
    seconds,
    cpu: cpuBetween(before.rows, after.rows, seconds, { appPid, backendPid, tree }),
    memoryMb,
    anonymousMb,
    wakeupsPerSecond,
    reapedChildrenPct,
    threads
  }
}
