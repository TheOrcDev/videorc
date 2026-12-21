import assert from 'node:assert/strict'
import { test } from 'node:test'

import { cpuBetween, processTree } from './perf-gpui-bench.mjs'
import {
  parseProcStat,
  parseSmapsRollup,
  parseVoluntarySwitches,
  reapedPct,
  threadsBetween
} from './perf-gpui-linux.mjs'

const stat = (pid, comm, ppid, utime, stime, start = 500) =>
  `${pid} (${comm}) S ${ppid} 1 1 0 -1 4194560 10 0 0 0 ${utime} ${stime} 0 0 20 0 9 0 ${start} 1000 50 18446744073709551615`

test('a stat line gives the pid, the parent, the name and the CPU seconds', () => {
  const row = parseProcStat(stat(42, 'videorc-backend', 7, 150, 50))
  assert.deepEqual(row, {
    pid: 42,
    ppid: 7,
    comm: 'videorc-backend',
    cpuSeconds: 2,
    reapedSeconds: 0,
    startTicks: 500
  })
})

test('a name with spaces and parentheses does not shift the fields', () => {
  const row = parseProcStat(stat(9, 'gpu (1) work', 3, 10, 5))
  assert.equal(row.comm, 'gpu (1) work')
  assert.equal(row.ppid, 3)
  assert.equal(row.cpuSeconds, 0.15)
})

test('a missing or cut-off stat line is no row', () => {
  assert.equal(parseProcStat(null), null)
  assert.equal(parseProcStat('12 (x) S 1'), null)
})

test('the rows feed the bench arithmetic', () => {
  const rows = (app, backend) => [
    parseProcStat(stat(10, 'Videorc', 1, app, 0)),
    parseProcStat(stat(11, 'videorc-backend', 10, backend, 0)),
    parseProcStat(stat(12, 'ffmpeg', 11, 100, 0)),
    parseProcStat(stat(13, 'other', 1, 900, 0))
  ]
  const before = rows(0, 0)
  const after = rows(300, 600)
  const tree = processTree(after, [10, 11])
  const cpu = cpuBetween(before, after, 60, { appPid: 10, backendPid: 11, tree })
  assert.deepEqual(cpu, { totalPct: 15, byRolePct: { app: 5, backend: 10, ffmpeg: 0 } })
})

test('children that came and went are counted for their parent', () => {
  const rows = (reaped) => [{ pid: 5, reapedSeconds: reaped }]
  assert.equal(reapedPct(rows(1), rows(1.6), 5, 60), 1)
  assert.equal(reapedPct(rows(1), [], 5, 60), null)
})

test('voluntary switches and memory are read by name', () => {
  assert.equal(
    parseVoluntarySwitches(
      'Name:\tx\nvoluntary_ctxt_switches:\t77\nnonvoluntary_ctxt_switches:\t5\n'
    ),
    77
  )
  assert.equal(parseVoluntarySwitches('Name:\tx\n'), null)
  assert.deepEqual(
    parseSmapsRollup('Rss:   20480 kB\nPss:   10240 kB\nPss_Anon: 1 kB\nAnonymous:  5120 kB\n'),
    { pss: 10, rss: 20, anonymous: 5 }
  )
})

test('threads add up by name; a reused thread id counts from zero', () => {
  const thread = (tid, name, cpuSeconds, switches, startTicks = 1) => ({
    tid,
    name,
    cpuSeconds,
    switches,
    startTicks
  })
  const before = [thread(1, 'main', 1, 100), thread(2, 'worker', 5, 10), thread(3, 'old', 9, 900)]
  const after = [
    thread(1, 'main', 1.6, 160),
    thread(2, 'worker', 6, 40),
    thread(3, 'worker', 0.2, 30, 77)
  ]
  const seen = threadsBetween(before, after, 10)
  assert.equal(seen.wakeupsPerSecond, 12)
  assert.deepEqual(seen.threads, [
    { name: 'worker', count: 2, cpuPct: 12, wakeupsPerSecond: 6 },
    { name: 'main', count: 1, cpuPct: 6, wakeupsPerSecond: 6 }
  ])
})
