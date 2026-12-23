import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  binaryPredatesCheckoutHead,
  cargoBinaryLayout,
  checkBudgets,
  cpuBetween,
  drawnSources,
  isCargoProfileBinary,
  parseCpuTime,
  parsePsRows,
  parseTimelineMarks,
  parseTopMem,
  processTree,
  pythonCommand,
  stopSpawnedChild,
  summarize,
  summarizeAll
} from './perf-gpui-bench.mjs'

test('only the sources the scene draws are reported, by kind and rate', () => {
  const screen = { kind: 'screen', state: 'live', sourceFps: 60, sourceId: 'display-1' }
  const camera = { kind: 'camera', state: 'starting', sourceId: 'cam-1' }
  const status = (screenVisible, cameraVisible) => ({
    sources: [screen, camera],
    sceneSources: [
      { kind: 'screen', visible: screenVisible },
      { kind: 'camera', visible: cameraVisible }
    ]
  })
  assert.deepEqual(drawnSources(status(true, true)), [
    { kind: 'screen', state: 'live', sourceFps: 60 },
    { kind: 'camera', state: 'starting', sourceFps: null }
  ])
  // A hidden capture stays in the backend's own list, still running.
  assert.deepEqual(drawnSources(status(false, true)), [
    { kind: 'camera', state: 'starting', sourceFps: null }
  ])
  assert.deepEqual(drawnSources(status(false, false)), [])
  // They move too, and are not in `sources`. A live background can be a still.
  const pattern = (visible, rendering) => ({
    sources: [],
    sceneSources: [{ kind: 'test-pattern', visible }],
    liveBackground: rendering && { rendering }
  })
  const kinds = (status) => drawnSources(status).map(({ kind }) => kind)
  assert.deepEqual(kinds(pattern(true)), ['test-pattern'])
  assert.deepEqual(kinds(pattern(false)), [])
  assert.deepEqual(kinds(pattern(false, 'shader')), ['live-background'])
  assert.deepEqual(kinds(pattern(false, 'still')), [])
  // No answer is unknown, never "nothing drawn".
  assert.equal(drawnSources(null), null)
  assert.equal(drawnSources({ sources: [screen] }), null)
})

test('the Library seed uses the py launcher on Windows and python3 elsewhere', () => {
  assert.deepEqual(pythonCommand({ platform: 'win32', env: {} }), {
    command: 'py',
    args: ['-3']
  })
  assert.deepEqual(pythonCommand({ platform: 'darwin', env: {} }), {
    command: 'python3',
    args: []
  })
  // VIDEORC_SMOKE_PYTHON_PATH names the interpreter on any platform.
  assert.deepEqual(
    pythonCommand({ platform: 'win32', env: { VIDEORC_SMOKE_PYTHON_PATH: 'C:/py/python.exe' } }),
    { command: 'C:/py/python.exe', args: [] }
  )
})

test('a binary older than its checkout HEAD is flagged; a missing time is unknown', () => {
  const head = '2026-12-20T10:00:00+00:00'
  assert.equal(
    binaryPredatesCheckoutHead({
      binaryModifiedAt: '2026-12-20T09:00:00.000Z',
      headCommittedAt: head
    }),
    true
  )
  assert.equal(
    binaryPredatesCheckoutHead({
      binaryModifiedAt: '2026-12-20T11:00:00.000Z',
      headCommittedAt: head
    }),
    false
  )
  assert.equal(
    binaryPredatesCheckoutHead({ binaryModifiedAt: '2026-12-20T09:00:00Z', headCommittedAt: null }),
    null
  )
  assert.equal(
    binaryPredatesCheckoutHead({ binaryModifiedAt: 'not a date', headCommittedAt: head }),
    null
  )
})

test('a pre-ready stop signals only a child that is still running', () => {
  const calls = []
  const signal = (...args) => calls.push(args)
  const running = { pid: 42, exitCode: null, signalCode: null }
  assert.equal(stopSpawnedChild(running, signal), true)
  assert.deepEqual(calls, [[42, running, 'SIGTERM']])

  const exited = { pid: 42, exitCode: 0, signalCode: null }
  assert.equal(stopSpawnedChild(exited, signal), false)
  const killed = { pid: 42, exitCode: null, signalCode: 'SIGKILL' }
  assert.equal(stopSpawnedChild(killed, signal), false)
  assert.equal(stopSpawnedChild(null, signal), false)
  assert.equal(calls.length, 1)
})

test('ps cputime parses the macOS and the POSIX forms', () => {
  assert.equal(parseCpuTime('0:01.25'), 1.25)
  assert.equal(parseCpuTime('123:04.50'), 123 * 60 + 4.5)
  assert.equal(parseCpuTime('01:02:03'), 3723)
  assert.equal(parseCpuTime('2-00:00:01'), 2 * 86400 + 1)
  assert.ok(Number.isNaN(parseCpuTime('')))
  assert.ok(Number.isNaN(parseCpuTime('abc')))
})

test('a process tree follows children and grandchildren only', () => {
  const rows = parsePsRows(
    [
      '  10     1   0:01.00  1000 /x/Videorc',
      '  11    10   0:02.00  2000 /x/videorc-backend',
      '  12    11   0:00.50   300 /x/ffmpeg',
      '  13     1   9:00.00   100 /usr/bin/unrelated tool'
    ].join('\n')
  )
  assert.equal(rows[3].comm, '/usr/bin/unrelated tool')
  assert.deepEqual([...processTree(rows, [10])].sort(), [10, 11, 12])
})

test('CPU over a window counts new processes from zero and splits by role', () => {
  const before = parsePsRows('10 1 0:01.00 1 Videorc\n11 1 0:02.00 1 videorc-backend')
  const after = parsePsRows(
    '10 1 0:01.50 1 Videorc\n11 1 0:03.00 1 videorc-backend\n12 11 0:00.25 1 ffmpeg'
  )
  const pids = { appPid: 10, backendPid: 11, tree: new Set([10, 11, 12]) }
  const cpu = cpuBetween(before, after, 10, pids)
  assert.equal(cpu.totalPct, 17.5)
  assert.deepEqual(cpu.byRolePct, { app: 5, backend: 10, ffmpeg: 2.5 })
})

test('top MEM text becomes MB', () => {
  assert.equal(parseTopMem('512M'), 512)
  assert.equal(parseTopMem('1.5G'), 1536)
  assert.equal(parseTopMem('2048K'), 2)
  assert.equal(parseTopMem('300M+'), 300)
  assert.ok(Number.isNaN(parseTopMem('n/a')))
})

test('summaries take the median (midpoint for an even count) and the nearest-rank p95', () => {
  const values = Array.from({ length: 20 }, (_, i) => i + 1)
  assert.deepEqual(summarize(values), { n: 20, median: 10.5, p95: 19, min: 1, max: 20 })
  assert.equal(summarize([5.81, 5.71]).median, 5.8)
  assert.equal(summarize([1, 2, 9]).median, 2)
  assert.deepEqual(summarize([null, 3]), { n: 1, median: 3, p95: 3, min: 3, max: 3 })
  assert.equal(summarize([]).median, null)
})

test('budgets name the metrics over their ceiling and the ones not measured', () => {
  const verdict = checkBudgets(
    { idleCpu: { median: 9, p95: 12 }, launch: { median: 400, p95: 500 } },
    {
      $comment: { stat: 'median', max: 0 },
      idleCpu: { stat: 'median', max: 5, unit: '%' },
      launch: { stat: 'p95', max: 800, unit: 'ms' },
      pageSwitch: { stat: 'p95', max: 50, unit: 'ms' }
    }
  )
  assert.deepEqual(
    verdict.failures.map((f) => f.name),
    ['idleCpu']
  )
  assert.deepEqual(verdict.missing, ['pageSwitch'])
  assert.deepEqual(
    verdict.passed.map((p) => p.name),
    ['launch']
  )
})

test('the backend log gives the stop path its phases', () => {
  const log =
    '2026-12-14T00:00:00Z  INFO videorc_backend::recording_timeline: recording timeline mark kind="stop" session="abc" phase="captions-drained" at_ms=120 delta_ms=20\n' +
    'noise\n' +
    'INFO recording timeline mark kind="start" session="abc" phase="bridge-first-frame" at_ms=300 delta_ms=300'
  assert.deepEqual(parseTimelineMarks(log), [
    { kind: 'stop', session: '"abc"', phase: 'captions-drained', atMs: 120, deltaMs: 20 },
    { kind: 'start', session: '"abc"', phase: 'bridge-first-frame', atMs: 300, deltaMs: 300 }
  ])
})

test('a recording that never started leaves its metrics empty, not a crash', () => {
  const window = (pct) => ({
    cpu: { totalPct: pct, byRolePct: { app: pct / 2, backend: pct / 2 } },
    redrawsPerSecond: 1,
    memoryMb: { app: 170, backend: 90 },
    events: { perSecond: 30, kbPerSecond: 30 },
    load1: { before: 5, after: 5 }
  })
  const summary = summarizeAll({
    quiet: [
      { launch: { backendReadyMs: 90 }, idle: window(5), record: { startMs: null }, live: {} },
      {
        launch: { backendReadyMs: 80 },
        idle: window(6),
        record: { startMs: 120, window: window(10) }
      }
    ],
    ui: [],
    library: [],
    errors: []
  })
  assert.equal(summary.recordCpuPct.n, 1)
  assert.equal(summary.recordCpuPct.median, 10)
  assert.equal(summary.recordRedrawsPerSecond.n, 1)
  assert.equal(summary.liveCpuPct.n, 0)
  assert.equal(summary.idleCpuPct.median, 5.5)
})

test('a cargo binary names the checkout and profile it was built in', () => {
  assert.deepEqual(cargoBinaryLayout('C:\\Users\\me\\vrc tester\\target\\release\\Videorc.exe'), {
    checkout: 'C:\\Users\\me\\vrc tester',
    profile: 'release'
  })
  assert.deepEqual(cargoBinaryLayout('/w/videorc/target/debug/Videorc'), {
    checkout: '/w/videorc',
    profile: 'debug'
  })
  assert.deepEqual(cargoBinaryLayout('/w/bins/base/Videorc'), { checkout: null, profile: null })
})

test('only a binary in a cargo profile folder runs as a dev build (never packaged)', () => {
  assert.equal(isCargoProfileBinary('/w/targets/s3/release/Videorc'), false)
  assert.equal(isCargoProfileBinary('/w/bins/base/Videorc'), false)
  assert.equal(isCargoProfileBinary('/w/targets/s3/target/release/Videorc'), true)
  assert.equal(isCargoProfileBinary('/w/target/debug/Videorc'), true)
  assert.equal(isCargoProfileBinary('C:\\w\\target\\release\\Videorc.exe'), true)
  assert.equal(isCargoProfileBinary('/w/target/profiling/Videorc'), false)
})

test('the page tour idle windows and the in-app switch time summarize', () => {
  const window = (pct) => ({
    cpu: { totalPct: pct, byRolePct: { app: pct / 2 } },
    redrawsPerSecond: 0
  })
  const summary = summarizeAll({
    quiet: [],
    ui: [
      {
        pages: { Sources: [20, 22] },
        pagesInApp: { Sources: [5, 7] },
        frameBuild: {},
        keystroke: [],
        sceneSwitch: [],
        idleBeforeTour: window(5),
        idleAfterTour: window(6)
      }
    ],
    library: [],
    errors: []
  })
  assert.equal(summary.tourIdleBeforeCpuPct.median, 5)
  assert.equal(summary.tourIdleAfterCpuPct.median, 6)
  assert.equal(summary.tourIdleAfterAppCpuPct.median, 3)
  assert.equal(summary.tourIdleAfterRedrawsPerSecond.median, 0)
  assert.equal(summary.pageSwitchMs.n, 2)
  assert.equal(summary.pageSwitchInAppMs.n, 2)
})
