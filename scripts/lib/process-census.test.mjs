import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import test from 'node:test'
import { join } from 'node:path'

import {
  classifyProcess,
  classifyProcessInTable,
  collectProcessCensus,
  collectProcessResourceDetails,
  collectStableProcessResourceCheckpoint,
  compareProcessResourceCheckpoints,
  isPreExecForkChild,
  ownedProcessLedgerPaths,
  parseProcessTable,
  parseWindowsProcessTable,
  persistentForkTransientFailures,
  persistentForkTransients,
  processAppKind,
  appProcessRoleContract,
  processGroupTreeRows,
  processTreeRows,
  pruneDeadOwnedProcessRecords,
  readOwnedProcessLedgers,
  summarizeRows,
  verifyCleanProcessStateBeforeRecovery
} from './process-census.mjs'

test('ownedProcessLedgerPaths mirrors the desktop owned-process ledger locations', () => {
  const workspaceRoot = '/repo/videorc'
  const workspaceKey = createHash('sha256').update(workspaceRoot).digest('hex').slice(0, 16)

  assert.deepEqual(
    ownedProcessLedgerPaths({
      appDataDir: '/tmp/app-data',
      userDataDir: '/tmp/user-data',
      workspaceRoot
    }),
    [
      join('/tmp/app-data', 'Videorc', 'owned-processes', 'global.json'),
      join('/tmp/user-data', 'owned-processes', `${workspaceKey}.json`),
      join('/tmp/user-data', 'owned-processes', `rust-${workspaceKey}.json`)
    ]
  )
})

test('readOwnedProcessLedgers filters invalid records and dedupes pids', () => {
  const files = new Map([
    [
      '/tmp/global.json',
      JSON.stringify([
        { pid: 111, label: 'cargo-run-videorc-backend', startedAt: '2026-06-20T10:00:00.000Z' },
        { pid: 111, label: 'duplicate', startedAt: '2026-06-20T10:00:01.000Z' },
        { pid: 1, label: 'invalid', startedAt: '2026-06-20T10:00:02.000Z' },
        { pid: 222, label: 42, startedAt: '2026-06-20T10:00:03.000Z' }
      ])
    ],
    [
      '/tmp/workspace.json',
      JSON.stringify([
        { pid: 333, label: 'native-preview-helper', startedAt: '2026-06-20T10:00:04.000Z' }
      ])
    ]
  ])

  assert.deepEqual(
    readOwnedProcessLedgers(['/tmp/global.json', '/tmp/workspace.json'], {
      readFile: (path) => files.get(path)
    }),
    [
      {
        pid: 111,
        label: 'cargo-run-videorc-backend',
        startedAt: '2026-06-20T10:00:00.000Z',
        ledgerPath: '/tmp/global.json'
      },
      {
        pid: 333,
        label: 'native-preview-helper',
        startedAt: '2026-06-20T10:00:04.000Z',
        ledgerPath: '/tmp/workspace.json'
      }
    ]
  )
})

test('parseProcessTable keeps command args with spaces and classifies Videorc roles', () => {
  const rows = parseProcessTable(`
  101   1 100 2048 /opt/homebrew/bin/pnpm pnpm dev
  102 101 100 4096 /Users/orc/.cargo/bin/cargo cargo run --quiet -p videorc-backend --bin videorc-backend
  103 102 100 8192 /repo/target/debug/videorc-backend /repo/target/debug/videorc-backend
  104 101 100 1024 /Applications/Electron.app/Contents/MacOS/Electron /Applications/Electron.app/Contents/MacOS/Electron --type=renderer --foo bar
  105 101 100 1024 /usr/local/bin/native_preview_host_helper native_preview_host_helper
`)

  assert.equal(rows.length, 5)
  assert.equal(
    rows[3].args,
    '/Applications/Electron.app/Contents/MacOS/Electron --type=renderer --foo bar'
  )
  assert.equal(classifyProcess(rows[0]), 'tooling')
  assert.equal(classifyProcess(rows[1]), 'cargo')
  assert.equal(classifyProcess(rows[2]), 'backend')
  assert.equal(classifyProcess(rows[3]), 'electron-renderer')
  assert.equal(classifyProcess(rows[4]), 'native-preview-helper')
})

test('classifyProcess does not count launcher wrappers as backend or preview helpers', () => {
  assert.equal(
    classifyProcess({
      command: '/bin/sh',
      args: 'sh -c /repo/target/debug/videorc-backend --port 1234'
    }),
    'other'
  )
  assert.equal(
    classifyProcess({
      command: '/opt/homebrew/bin/node',
      args: 'node scripts/launch.mjs /repo/target/debug/native_preview_host_helper'
    }),
    'other'
  )
})

test('classifyProcess identifies auxiliary Electron renderers independently', () => {
  for (const role of ['notes', 'comments', 'captions']) {
    assert.equal(
      classifyProcess({
        command: 'C:\\Program Files\\Videorc\\Videorc.exe',
        args: `--type=renderer --videorc-renderer-role=${role}`
      }),
      `electron-renderer-${role}`
    )
  }
  assert.equal(
    classifyProcess({
      command: 'C:\\Program Files\\Videorc\\Videorc.exe',
      args: '--type=renderer --videorc-renderer-role=main'
    }),
    'electron-renderer'
  )
})

test('classifyProcess uses the exact argv executable when macOS truncates comm', () => {
  assert.equal(
    classifyProcess({
      command: 'target/debug/vid',
      args: 'target/debug/videorc-backend --port 1234'
    }),
    'backend'
  )
  assert.equal(
    classifyProcess({
      command: '/Users/orcdev/pr',
      args: '"/repo/build/native_preview_host_helper" --stdio'
    }),
    'native-preview-helper'
  )
})

test('classifyProcess names the GPUI app gpui-app, never electron-main', () => {
  const gpuiRows = [
    { command: '/repo/target/debug/Videorc', args: '/repo/target/debug/Videorc' },
    { command: '/repo/target/debug/videorc-app', args: '/repo/target/debug/videorc-app' },
    {
      command: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      args: '/Applications/Videorc.app/Contents/MacOS/Videorc'
    }
  ]
  for (const row of gpuiRows) {
    assert.equal(classifyProcess(row, { app: 'gpui' }), 'gpui-app', row.command)
  }
  // Electron's packaged main keeps its role.
  assert.equal(classifyProcess(gpuiRows[2], { app: 'electron' }), 'electron-main')
  // The backend is the backend under either app.
  assert.equal(
    classifyProcess(
      { command: '/repo/target/debug/videorc-backend', args: '/repo/target/debug/videorc-backend' },
      { app: 'gpui' }
    ),
    'backend'
  )
  assert.equal(processAppKind({ VIDEORC_APP: 'gpui' }), 'gpui')
  assert.equal(processAppKind({}), 'electron')
})

test('appProcessRoleContract requires one GPUI app process and no Electron roles', () => {
  const gpui = appProcessRoleContract('gpui')
  assert.deepEqual(gpui.minRoleCount, { 'gpui-app': 1 })
  assert.deepEqual(gpui.maxRoleCount, { 'gpui-app': 1 })
  const electron = appProcessRoleContract('electron')
  assert.deepEqual(electron.minRoleCount, { 'electron-main': 1, 'electron-renderer': 1 })
  assert.equal(electron.maxRoleCount['electron-renderer'], 3)
})

test('classifyProcess counts electron-vite under the Videorc workspace as tooling', () => {
  assert.equal(
    classifyProcess({
      command: '/opt/homebrew/bin/node',
      args: '/Users/orcdev/projects/videorc/node_modules/electron-vite/bin/electron-vite.js dev'
    }),
    'tooling'
  )
})

test('classifyProcess counts an esbuild service under the Videorc workspace as tooling', () => {
  assert.equal(
    classifyProcess({
      command: '/Users/orcdev/projects/videorc/node_modules/@esbuild/darwin-arm64/bin/esbuild',
      args: '/Users/orcdev/projects/videorc/node_modules/@esbuild/darwin-arm64/bin/esbuild --service=0.25.6 --ping'
    }),
    'tooling'
  )
})

test('classifyProcess still counts the Electron app executable as electron-main', () => {
  assert.equal(
    classifyProcess({
      command:
        '/Users/orcdev/projects/videorc/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron',
      args: '/Users/orcdev/projects/videorc/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron .'
    }),
    'electron-main'
  )
  assert.equal(
    classifyProcess({
      command: 'C:\\repo\\node_modules\\electron\\dist\\electron.exe',
      args: '"C:\\repo\\node_modules\\electron\\dist\\electron.exe" .'
    }),
    'electron-main'
  )
})

test('classifyProcess does not count arbitrary Videorc workspace descendants as electron-main', () => {
  assert.equal(
    classifyProcess({
      command: '/opt/homebrew/bin/node',
      args: '/Users/orcdev/projects/videorc/scripts/preview-lifecycle-probe.mjs'
    }),
    'other'
  )
})

test('parseWindowsProcessTable normalizes CIM process JSON and classifies Videorc roles', () => {
  const rows = parseWindowsProcessTable(`[
    {
      "ProcessId": 301,
      "ParentProcessId": 300,
      "CreationDate": "2026-07-18T12:00:00.000000-04:00",
      "WorkingSetSize": 4194304,
      "KernelModeTime": 10000000,
      "UserModeTime": 20000000,
      "ExecutablePath": "C:\\\\repo\\\\target\\\\debug\\\\videorc-backend.exe",
      "CommandLine": "\\"C:\\\\repo\\\\target\\\\debug\\\\videorc-backend.exe\\" --port 1234"
    },
    {
      "ProcessId": 302,
      "ParentProcessId": 301,
      "CreationDate": "2026-07-18T12:00:01.000000-04:00",
      "WorkingSetSize": 2097152,
      "KernelModeTime": 3000000,
      "UserModeTime": 4000000,
      "ExecutablePath": null,
      "CommandLine": "\\"C:\\\\repo\\\\vendor\\\\ffmpeg\\\\bin\\\\ffmpeg.exe\\" -version"
    },
    {
      "ProcessId": 303,
      "ParentProcessId": 301,
      "CreationDate": "2026-07-18T12:00:02.000000-04:00",
      "WorkingSetSize": 1048576,
      "KernelModeTime": 5000000,
      "UserModeTime": 6000000,
      "ExecutablePath": "C:\\\\repo\\\\target\\\\debug\\\\native_preview_host_helper.exe",
      "CommandLine": null
    }
  ]`)

  assert.deepEqual(
    rows.map((row) => ({
      pid: row.pid,
      ppid: row.ppid,
      pgid: row.pgid,
      rssKb: row.rssKb,
      cpuTimeMs: row.cpuTimeMs,
      creationDate: row.creationDate,
      command: row.command,
      role: classifyProcess(row)
    })),
    [
      {
        pid: 301,
        ppid: 300,
        pgid: null,
        rssKb: 4096,
        cpuTimeMs: 3000,
        creationDate: '2026-07-18T12:00:00.000000-04:00',
        command: 'C:\\repo\\target\\debug\\videorc-backend.exe',
        role: 'backend'
      },
      {
        pid: 302,
        ppid: 301,
        pgid: null,
        rssKb: 2048,
        cpuTimeMs: 700,
        creationDate: '2026-07-18T12:00:01.000000-04:00',
        command: 'C:\\repo\\vendor\\ffmpeg\\bin\\ffmpeg.exe',
        role: 'ffmpeg'
      },
      {
        pid: 303,
        ppid: 301,
        pgid: null,
        rssKb: 1024,
        cpuTimeMs: 1100,
        creationDate: '2026-07-18T12:00:02.000000-04:00',
        command: 'C:\\repo\\target\\debug\\native_preview_host_helper.exe',
        role: 'native-preview-helper'
      }
    ]
  )
})

test('parseWindowsProcessTable accepts a single CIM process object', () => {
  const rows = parseWindowsProcessTable(`{
    "ProcessId": 404,
    "ParentProcessId": 12,
    "WorkingSetSize": 1024,
    "ExecutablePath": null,
    "CommandLine": "C:\\\\Windows\\\\System32\\\\cmd.exe /c echo ok"
  }`)

  assert.equal(rows.length, 1)
  assert.equal(rows[0].pid, 404)
  assert.equal(rows[0].command, 'C:\\Windows\\System32\\cmd.exe')
})

test('collectProcessCensus reports alive and dead ledger records without killing anything', async () => {
  const files = new Map([
    [
      '/tmp/global.json',
      JSON.stringify([
        { pid: 111, label: 'cargo-run-videorc-backend', startedAt: '2026-06-20T10:00:00.000Z' },
        { pid: 222, label: 'native-preview-helper', startedAt: '2026-06-20T10:00:01.000Z' }
      ])
    ]
  ])
  const table = parseProcessTable(`
  111   1 900 2048 /Users/orc/.cargo/bin/cargo cargo run --quiet -p videorc-backend --bin videorc-backend
  333   1 900 1024 /Applications/Electron.app/Contents/MacOS/Electron Electron
`)

  const census = await collectProcessCensus({
    ledgerPaths: ['/tmp/global.json'],
    pgid: 900,
    readFile: (path) => files.get(path),
    readProcessTable: async () => table
  })

  assert.deepEqual(
    census.aliveRecords.map((record) => record.pid),
    [111]
  )
  assert.deepEqual(
    census.deadRecords.map((record) => record.pid),
    [222]
  )
  assert.equal(census.processGroupRows.length, 2)
  assert.deepEqual(summarizeRows(census.processRows).cargo, { count: 1, rssKb: 2048 })
})

test('a pgid census follows pnpm 11 scripts into their own process groups', async () => {
  // `pnpm dev` on Linux with pnpm 11 (2026-11-03): the launched group 500 only
  // holds the outer pnpm; electron-vite, Electron and the backend sit in 520.
  const table = parseProcessTable(`
  500     1 500 20000 pnpm /usr/bin/pnpm dev
  510   500 510 30000 node-MainThread /home/u/.local/share/pnpm/exe/pnpm dev
  511   500 511  1000 sh sh -c trap '' INT TERM HUP
  520   510 520 40000 node-MainThread node /repo/apps/desktop/node_modules/.bin/../electron-vite/bin/electron-vite.js dev
  530   520 520 90000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron .
  531   530 520  5000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote --no-zygote-sandbox
  532   530 520  5000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote
  533   532 520  5000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote
  534   533 520 70000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote
  540   530 520 50000 videorc-backend target/debug/videorc-backend
  550   540 550  8000 ffprobe /repo/vendor/ffmpeg/linux-x64/bin/ffprobe -v error probe.mp4
  600     1 600  9999 electron /opt/other-app/electron .
`)

  // 550 is a bounded backend job in a group of its own (process_job.rs): the
  // app made that group, so it stays out exactly as with a plain pgid filter.
  assert.deepEqual(
    processGroupTreeRows(table, 500).map((row) => row.pid),
    [500, 510, 511, 520, 530, 531, 532, 533, 534, 540]
  )
  const census = await collectProcessCensus({
    ledgerPaths: [],
    pgid: 500,
    readProcessTable: async () => table
  })
  assert.equal(census.summary['electron-main']?.count, 1)
  assert.equal(census.summary['electron-renderer']?.count, 1)
  assert.equal(census.summary.backend?.count, 1)
  assert.ok(!census.processRows.some((row) => row.pid === 600))
})

test('a pgid census is unchanged when the app tree already shares the launched group', async () => {
  // macOS-shaped: Electron and the backend sit in the launched group; the
  // backend's bounded FFmpeg job made its own group and was never counted.
  const table = parseProcessTable(`
  700     1 700 20000 pnpm /opt/homebrew/bin/pnpm dev
  710   700 700 90000 Electron /repo/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron .
  711   710 700 70000 Electron Helper (Renderer) /repo/node_modules/electron/dist/Electron.app/Contents/Frameworks/Electron Helper (Renderer).app/Contents/MacOS/Electron Helper (Renderer) --type=renderer
  720   710 700 50000 videorc-backend target/debug/videorc-backend
  730   720 730 30000 ffmpeg /repo/vendor/ffmpeg/macos/bin/ffmpeg -i in.mov out.mp4
`)

  assert.deepEqual(
    processGroupTreeRows(table, 700).map((row) => row.pid),
    table.filter((row) => row.pgid === 700).map((row) => row.pid)
  )
})

test('processTreeRows and rootPid census include the complete Windows app tree', async () => {
  const table = parseWindowsProcessTable(`[
    {"ProcessId": 100, "ParentProcessId": 1, "WorkingSetSize": 1024, "ExecutablePath": "C:\\\\Videorc.exe"},
    {"ProcessId": 101, "ParentProcessId": 100, "WorkingSetSize": 2048, "ExecutablePath": "C:\\\\Videorc.exe", "CommandLine": "C:\\\\Videorc.exe --type=renderer"},
    {"ProcessId": 102, "ParentProcessId": 100, "WorkingSetSize": 4096, "ExecutablePath": "C:\\\\videorc-backend.exe"},
    {"ProcessId": 103, "ParentProcessId": 102, "WorkingSetSize": 8192, "ExecutablePath": "C:\\\\ffmpeg.exe"},
    {"ProcessId": 200, "ParentProcessId": 1, "WorkingSetSize": 16384, "ExecutablePath": "C:\\\\unrelated.exe"}
  ]`)

  assert.deepEqual(
    processTreeRows(table, 100).map((row) => row.pid),
    [100, 101, 102, 103]
  )
  const census = await collectProcessCensus({
    ledgerPaths: [],
    rootPid: 100,
    readProcessTable: async () => table
  })
  assert.deepEqual(
    census.processGroupRows.map((row) => row.pid),
    [100, 101, 102, 103]
  )
  assert.deepEqual(Object.keys(census.summary).sort(), [
    'backend',
    'electron-main',
    'electron-renderer',
    'ffmpeg'
  ])
})

test('collectProcessResourceDetails records macOS physical footprint and open files at checkpoints', async () => {
  const census = {
    processRows: [{ pid: 111, role: 'backend' }]
  }
  const details = await collectProcessResourceDetails(census, {
    platform: 'darwin',
    exec: async (command) =>
      command === 'footprint'
        ? { stdout: 'Auxiliary data:\n    phys_footprint: 123456 B\n' }
        : { stdout: 'p111\nfcwd\nftxt\nf0\nf1\n' }
  })

  assert.deepEqual(details.rows, [
    {
      pid: 111,
      role: 'backend',
      physicalFootprintBytes: 123456,
      openFileCount: 2
    }
  ])
  assert.deepEqual(details.totals, { physicalFootprintBytes: 123456, openFileCount: 2 })
  assert.deepEqual(details.coverage, {
    physicalFootprintBytes: {
      requested: 1,
      succeeded: 1,
      complete: true,
      byRole: { backend: { requested: 1, succeeded: 1, complete: true } }
    },
    openFileCount: {
      requested: 1,
      succeeded: 1,
      complete: true,
      byRole: { backend: { requested: 1, succeeded: 1, complete: true } }
    }
  })
})

test('stable resource checkpoints retry a transient process and retain complete persistent rows', async () => {
  const persistent = {
    processRows: [
      { pid: 111, role: 'electron-main' },
      { pid: 222, role: 'backend' }
    ]
  }
  const withTransientSampler = {
    processRows: [...persistent.processRows, { pid: 333, role: 'other' }]
  }
  const censuses = [persistent, withTransientSampler, persistent, persistent]
  let resourcesCollected = 0

  const result = await collectStableProcessResourceCheckpoint({
    collectCensus: async () => censuses.shift(),
    collectResources: async (census) => {
      resourcesCollected += 1
      const rows = census.processRows.map((row) => ({
        ...row,
        physicalFootprintBytes: row.pid * 1_000,
        openFileCount: row.pid
      }))
      return completeResourceCheckpoint(rows)
    },
    settleMs: 0
  })

  assert.equal(resourcesCollected, 1)
  assert.deepEqual(
    result.checkpoint.rows.map((row) => row.pid),
    [111, 222]
  )
  assert.deepEqual(result.checkpoint.stability, {
    attempts: 4,
    consecutiveIdentitySamples: 2,
    excludedObservers: []
  })
})

test('stable resource checkpoints exclude only the exact backend resource sampler observer', async () => {
  const persistent = [
    { pid: 111, ppid: 1, role: 'electron-main', command: '/app/Videorc', args: 'Videorc' },
    { pid: 222, ppid: 111, role: 'backend', command: '/app/videorc-backend', args: '' }
  ]
  const censuses = [333, 444].map((pid) => ({
    processRows: [
      ...persistent,
      {
        pid,
        ppid: 222,
        role: 'other',
        command: '/bin/ps',
        args: 'ps -axo pid=,ppid=,rss=,comm='
      }
    ]
  }))

  const result = await collectStableProcessResourceCheckpoint({
    collectCensus: async () => censuses.shift(),
    collectResources: async (census) =>
      completeResourceCheckpoint(
        census.processRows.map((row) => ({
          ...row,
          physicalFootprintBytes: row.pid * 1_000,
          openFileCount: row.pid
        }))
      ),
    settleMs: 0
  })

  assert.deepEqual(
    result.checkpoint.rows.map((row) => row.pid),
    [111, 222]
  )
  assert.deepEqual(result.checkpoint.stability, {
    attempts: 2,
    consecutiveIdentitySamples: 2,
    excludedObservers: [
      {
        pid: 333,
        role: 'other',
        command: '/bin/ps',
        args: 'ps -axo pid=,ppid=,rss=,comm='
      },
      {
        pid: 444,
        role: 'other',
        command: '/bin/ps',
        args: 'ps -axo pid=,ppid=,rss=,comm='
      }
    ]
  })
})

test('stable resource checkpoints retain unrelated other processes', async () => {
  const census = {
    processRows: [
      { pid: 222, ppid: 1, role: 'backend', command: '/app/videorc-backend', args: '' },
      { pid: 555, ppid: 222, role: 'other', command: '/bin/ps', args: 'ps aux' }
    ]
  }
  let collectedRows = []
  const result = await collectStableProcessResourceCheckpoint({
    collectCensus: async () => census,
    collectResources: async (stableCensus) => {
      collectedRows = stableCensus.processRows
      return completeResourceCheckpoint(
        stableCensus.processRows.map((row) => ({
          ...row,
          physicalFootprintBytes: row.pid * 1_000,
          openFileCount: row.pid
        }))
      )
    },
    settleMs: 0
  })

  assert.deepEqual(
    collectedRows.map((row) => row.pid),
    [222, 555]
  )
  assert.deepEqual(result.checkpoint.stability.excludedObservers, [])
})

test('stable resource checkpoints retry incomplete resource coverage', async () => {
  const census = { processRows: [{ pid: 111, role: 'backend' }] }
  let attempts = 0
  const result = await collectStableProcessResourceCheckpoint({
    collectCensus: async () => census,
    collectResources: async () => {
      attempts += 1
      return attempts === 1
        ? {
            rows: [
              {
                pid: 111,
                role: 'backend',
                physicalFootprintBytes: null,
                openFileCount: 1
              }
            ],
            coverage: {
              physicalFootprintBytes: { requested: 1, succeeded: 0, complete: false },
              openFileCount: { requested: 1, succeeded: 1, complete: true }
            },
            totals: { physicalFootprintBytes: null, openFileCount: 1 }
          }
        : completeResourceCheckpoint([
            {
              pid: 111,
              role: 'backend',
              physicalFootprintBytes: 111_000,
              openFileCount: 1
            }
          ])
    },
    settleMs: 0
  })

  assert.equal(attempts, 2)
  assert.equal(result.checkpoint.coverage.physicalFootprintBytes.complete, true)
})

test('resource checkpoint totals stay null when the last footprint sample is incomplete', async () => {
  const census = {
    processRows: [
      { pid: 111, role: 'backend' },
      { pid: 222, role: 'native-preview-helper' }
    ]
  }
  const collect = (failedFootprintPid = null) =>
    collectProcessResourceDetails(census, {
      platform: 'darwin',
      exec: async (command, args) => {
        const pid = Number(args[command === 'footprint' ? 1 : 2])
        if (command === 'footprint') {
          if (pid === failedFootprintPid) throw new Error('footprint failed')
          return { stdout: `phys_footprint: ${pid * 1000} B\n` }
        }
        return { stdout: `p${pid}\nfcwd\nftxt\nf0\nf1\n` }
      }
    })

  const first = await collect()
  const last = await collect(222)
  const comparison = compareProcessResourceCheckpoints(first, last)

  assert.equal(last.totals.physicalFootprintBytes, null)
  assert.deepEqual(last.coverage.physicalFootprintBytes, {
    requested: 2,
    succeeded: 1,
    complete: false,
    byRole: {
      backend: { requested: 1, succeeded: 1, complete: true },
      'native-preview-helper': { requested: 1, succeeded: 0, complete: false }
    }
  })
  assert.equal(comparison.metrics.physicalFootprintBytes.comparable, false)
  assert.equal(comparison.metrics.physicalFootprintBytes.delta, null)
  assert.deepEqual(comparison.metrics.physicalFootprintBytes.reasons, [
    'last coverage incomplete (1/2)'
  ])
  assert.equal(comparison.metrics.openFileCount.comparable, true)
  assert.equal(comparison.metrics.openFileCount.delta, 0)
})

test('resource checkpoint comparison reports helper PID replacement as non-comparable', async () => {
  const collect = (helperPid) =>
    collectProcessResourceDetails(
      {
        processRows: [
          { pid: 111, role: 'backend' },
          { pid: helperPid, role: 'native-preview-helper' }
        ]
      },
      {
        platform: 'darwin',
        exec: async (command, args) => {
          const pid = Number(args[command === 'footprint' ? 1 : 2])
          return command === 'footprint'
            ? { stdout: `phys_footprint: ${pid * 1000} B\n` }
            : { stdout: `p${pid}\nfcwd\nftxt\nf0\n` }
        }
      }
    )

  const first = await collect(222)
  const last = await collect(333)
  const comparison = compareProcessResourceCheckpoints(first, last)

  assert.deepEqual(comparison.processContinuity, {
    comparable: false,
    pidContinuity: false,
    roleContinuity: true,
    firstCount: 2,
    lastCount: 2,
    retainedPids: [111],
    removedPids: [222],
    addedPids: [333],
    roleChanges: [],
    replacements: [{ role: 'native-preview-helper', removedPids: [222], addedPids: [333] }],
    byRole: {
      backend: {
        firstPids: [111],
        lastPids: [111],
        retainedPids: [111],
        removedPids: [],
        addedPids: [],
        pidContinuity: true,
        countContinuity: true
      },
      'native-preview-helper': {
        firstPids: [222],
        lastPids: [333],
        retainedPids: [],
        removedPids: [222],
        addedPids: [333],
        pidContinuity: false,
        countContinuity: true
      }
    }
  })
  assert.equal(comparison.metrics.physicalFootprintBytes.comparable, false)
  assert.equal(comparison.metrics.physicalFootprintBytes.delta, null)
  assert.match(
    comparison.metrics.physicalFootprintBytes.reasons.join('\n'),
    /native-preview-helper 222 -> 333/
  )
})

test('pruneDeadOwnedProcessRecords removes only records whose pids are gone', async () => {
  const files = new Map([
    [
      '/tmp/global.json',
      JSON.stringify([
        { pid: 111, label: 'videorc-backend', startedAt: '2026-06-20T10:00:00.000Z' },
        { pid: 222, label: 'native-preview-helper', startedAt: '2026-06-20T10:00:01.000Z' }
      ])
    ]
  ])
  const table = parseProcessTable(`
  111   1 900 2048 /repo/target/debug/videorc-backend target/debug/videorc-backend
`)

  const pruned = await pruneDeadOwnedProcessRecords({
    ledgerPaths: ['/tmp/global.json'],
    readFile: (path) => files.get(path),
    writeFile: (path, contents) => files.set(path, contents),
    readProcessTable: async () => table
  })

  assert.equal(pruned.length, 1)
  assert.deepEqual(
    pruned[0].removed.map((record) => record.pid),
    [222]
  )
  assert.deepEqual(JSON.parse(files.get('/tmp/global.json')), [
    { pid: 111, label: 'videorc-backend', startedAt: '2026-06-20T10:00:00.000Z' }
  ])
})

test('verifyCleanProcessStateBeforeRecovery preserves the original failure before pruning', async () => {
  const expected = new Error('ledger was not empty')
  const calls = []

  await assert.rejects(
    verifyCleanProcessStateBeforeRecovery({
      verify: async () => {
        calls.push('verify')
        throw expected
      },
      recover: async () => {
        calls.push('recover')
      }
    }),
    (error) => error === expected
  )
  assert.deepEqual(calls, ['verify', 'recover'])
})

test('verifyCleanProcessStateBeforeRecovery reports recovery failure without replacing verification failure', async () => {
  const verificationFailure = new Error('ledger was not empty')
  const verificationStack = verificationFailure.stack
  const recoveryFailure = new Error('could not rewrite ledger')
  const calls = []

  await assert.rejects(
    verifyCleanProcessStateBeforeRecovery({
      verify: async () => {
        calls.push('verify')
        throw verificationFailure
      },
      recover: async () => {
        calls.push('recover')
        throw recoveryFailure
      }
    }),
    (error) => {
      assert.equal(error, verificationFailure)
      assert.equal(error.message, 'ledger was not empty')
      assert.equal(error.stack, verificationStack)
      assert.equal(error.recoveryError, recoveryFailure)
      return true
    }
  )
  assert.deepEqual(calls, ['verify', 'recover'])
})

function completeResourceCheckpoint(rows) {
  const byRole = Object.fromEntries(
    [...new Set(rows.map((row) => row.role))].map((role) => {
      const count = rows.filter((row) => row.role === role).length
      return [role, { requested: count, succeeded: count, complete: count > 0 }]
    })
  )
  return {
    rows,
    coverage: {
      physicalFootprintBytes: {
        requested: rows.length,
        succeeded: rows.length,
        complete: rows.length > 0,
        byRole
      },
      openFileCount: {
        requested: rows.length,
        succeeded: rows.length,
        complete: rows.length > 0,
        byRole
      }
    },
    totals: {
      physicalFootprintBytes: rows.reduce((total, row) => total + row.physicalFootprintBytes, 0),
      openFileCount: rows.reduce((total, row) => total + row.openFileCount, 0)
    }
  }
}

test('classifies a Linux dev Electron tree by ancestry (Linux plan 0020)', () => {
  const electron =
    '/home/u/videorc/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron'
  const rows = [
    { pid: 10, ppid: 1, command: 'electron', args: `${electron} .` },
    {
      pid: 11,
      ppid: 10,
      command: 'electron',
      args: `${electron} --type=zygote --no-zygote-sandbox`
    },
    { pid: 12, ppid: 10, command: 'electron', args: `${electron} --type=zygote` },
    { pid: 13, ppid: 12, command: 'electron', args: `${electron} --type=zygote` },
    {
      pid: 14,
      ppid: 11,
      command: 'electron',
      args: `${electron} --type=zygote --no-zygote-sandbox`
    },
    { pid: 15, ppid: 13, command: 'electron', args: `${electron} --type=zygote` },
    {
      pid: 16,
      ppid: 10,
      command: 'electron',
      args: '/proc/self/exe --type=utility --utility-sub-type=network.mojom.NetworkService'
    }
  ]
  const byPid = new Map(rows.map((row) => [row.pid, row]))
  assert.deepEqual(
    rows.map((row) => classifyProcessInTable(row, byPid)),
    [
      'electron-main',
      'electron-child',
      'electron-child',
      'electron-child',
      'electron-gpu',
      'electron-renderer',
      'electron-child'
    ]
  )
})

test('a renderer the zygote has not reaped yet is not a second Electron main (Linux)', async () => {
  // Sampled on Linux during the lifecycle gate (2026-11-06): the zygote's dead
  // renderers keep comm `electron` and lose their command line, so they read
  // as an `electron` without --type=. 834 is a zombie (ps cuts its comm column,
  // `electron <defunct>`, at 15 characters), 835 is still exiting.
  const table = parseProcessTable(`
  800     1 800 20000 node-MainThread node scripts/preview-lifecycle-probe.mjs --gate
  830   800 800 90000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron .
  832   830 800  5000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote
  833   832 800  5000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote
  834   833 800     0 electron <defun [electron] <defunct>
  835   833 800     0 electron [electron]
  836   833 800 70000 electron /repo/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron --type=zygote
    2     0   0     0 kthreadd [kthreadd]
`)

  const census = await collectProcessCensus({
    ledgerPaths: [],
    pgid: 800,
    readProcessTable: async () => table
  })
  assert.equal(census.summary['electron-main']?.count, 1)
  assert.equal(census.summary['electron-renderer']?.count, 1)
  assert.deepEqual(census.summary.exited, { count: 2, rssKb: 0 })
  // A kernel thread prints the same way but is never an exited app process.
  assert.equal(classifyProcess(table.at(-1)), 'other')
  // A live process keeps its command line, even with no resident memory yet.
  assert.equal(
    classifyProcess({ pid: 9, pgid: 800, rssKb: 0, command: 'electron', args: 'electron .' }),
    'electron-main'
  )
})

test('a checkout under a path that names FFmpeg is still the Electron app (Linux)', async () => {
  // The process-memory gate on Linux (2026-11-06) ran from a worktree named
  // `fix-ffmpeg-early-exit`: every Electron process carried that path in its
  // argv and the census read the app as nine FFmpeg processes and no main.
  const repo = '/home/u/worktrees/fix-ffmpeg-early-exit'
  const electron = `${repo}/node_modules/.pnpm/electron@39.8.10/node_modules/electron/dist/electron`
  const table = parseProcessTable(`
  900     1 900 20000 node-MainThread node scripts/smoke-process-memory.mjs
  930   900 900 90000 electron ${electron} .
  932   930 900  5000 electron ${electron} --type=zygote
  933   932 900  5000 electron ${electron} --type=zygote
  936   933 900 70000 electron ${electron} --type=zygote
  940   930 900 50000 videorc-backend ${repo}/target/debug/videorc-backend
  950   940 900 30000 ffmpeg ${repo}/vendor/ffmpeg/linux-x64/bin/ffmpeg -f rawvideo -i pipe:0 out.mp4
  951   940 900  8000 ffprobe ${repo}/vendor/ffmpeg/linux-x64/bin/ffprobe -v error out.mp4
`)

  const census = await collectProcessCensus({
    ledgerPaths: [],
    pgid: 900,
    readProcessTable: async () => table
  })
  assert.equal(census.summary['electron-main']?.count, 1)
  assert.equal(census.summary['electron-renderer']?.count, 1)
  assert.equal(census.summary.backend?.count, 1)
  assert.equal(census.summary.ffmpeg?.count, 1)
  assert.equal(census.summary.ffprobe?.count, 1)
})

test('ignores a pre-execve fork child carrying its backend parent image (Linux census race)', async () => {
  // Sampled during smoke:process-memory on Linux (2026-12-14): videorc-backend
  // forked a child to exec ps/ffprobe and ps snapshotted it before execve(),
  // producing a duplicate backend row with ppid === backend.pid and identical
  // command, args, and CoW RSS (2 * 143260 KB).
  const table = parseProcessTable(`
  1000     1 1000  20000 node-MainThread node scripts/smoke-process-memory.mjs --gate
  1010  1000 1000 141000 Videorc /repo/target/release/Videorc --backend /repo/target/release/videorc-backend
  1020  1010 1000 143260 videorc-backend /repo/target/release/videorc-backend --port 0
  1021  1020 1000 143260 videorc-backend /repo/target/release/videorc-backend --port 0
`)
  const byPid = new Map(table.map((row) => [row.pid, row]))
  assert.equal(isPreExecForkChild(table[2], byPid, { app: 'gpui' }), false)
  assert.equal(isPreExecForkChild(table[3], byPid, { app: 'gpui' }), true)
  assert.equal(classifyProcessInTable(table[3], byPid, { app: 'gpui' }), 'pre-exec-fork')

  const census = await collectProcessCensus({
    ledgerPaths: [],
    pgid: 1000,
    app: 'gpui',
    readProcessTable: async () => table
  })
  assert.deepEqual(census.summary['gpui-app'], { count: 1, rssKb: 141000 })
  assert.deepEqual(census.summary.backend, { count: 1, rssKb: 143260 })
  assert.equal(
    census.processRows.some((row) => row.pid === 1021),
    false
  )
  assert.equal(
    census.processGroupRows.some((row) => row.pid === 1021),
    false
  )
})

test('ignores a pre-execve fork child that took its forking thread name (Linux comm race)', async () => {
  // Plan 262 C7 night 2 (2026-12-15, X11): the backend's 1 s `ps` sampler runs
  // on a thread named `videorc-resource-sampler`; Linux copies the forking
  // thread's comm (truncated to 15 bytes), so the pre-exec child reads
  // `videorc-resourc` while its args are still the backend's.
  const table = parseProcessTable(`
  1000     1 1000  20000 node-MainThread node scripts/smoke-process-memory.mjs --gate
  1010  1000 1000 141000 Videorc /repo/target/release/Videorc --backend /repo/target/release/videorc-backend
  1020  1010 1000 146972 videorc-backend /repo/target/release/videorc-backend --port 0
  1021  1020 1000 146972 videorc-resourc /repo/target/release/videorc-backend --port 0
`)
  assert.equal(table[3].command, 'videorc-resourc')
  const byPid = new Map(table.map((row) => [row.pid, row]))
  assert.equal(classifyProcess(table[3], { app: 'gpui' }), 'backend')
  assert.equal(isPreExecForkChild(table[3], byPid, { app: 'gpui' }), true)
  assert.equal(classifyProcessInTable(table[3], byPid, { app: 'gpui' }), 'pre-exec-fork')

  const census = await collectProcessCensus({
    ledgerPaths: [],
    pgid: 1000,
    app: 'gpui',
    readProcessTable: async () => table
  })
  assert.deepEqual(census.summary.backend, { count: 1, rssKb: 146972 })
  assert.equal(
    census.processRows.some((row) => row.pid === 1021),
    false
  )
  assert.deepEqual(census.forkTransientRows, [
    { pid: 1021, ppid: 1020, command: 'videorc-resourc' }
  ])
})

test('a same-args child left out in two or more samples is reported, not hidden', async () => {
  // Neon review of #3123: the fork-child rule is per sample, so a child that
  // outlives the fork->execve window (stuck, or a real duplicate) would be
  // left out of every sample. Seen in 2+ samples it is a failure.
  const table = parseProcessTable(`
  1000     1 1000  20000 node-MainThread node scripts/smoke-process-memory.mjs --gate
  1010  1000 1000 141000 Videorc /repo/target/release/Videorc --backend /repo/target/release/videorc-backend
  1020  1010 1000 146972 videorc-backend /repo/target/release/videorc-backend --port 0
  1021  1020 1000 146972 videorc-resourc /repo/target/release/videorc-backend --port 0
`)
  const sample = () =>
    collectProcessCensus({
      ledgerPaths: [],
      pgid: 1000,
      app: 'gpui',
      readProcessTable: async () => table
    })
  const once = [await sample()]
  assert.deepEqual(persistentForkTransients(once), [])
  const twice = [await sample(), { forkTransientRows: [] }, await sample()]
  const persistent = persistentForkTransients(twice)
  assert.deepEqual(persistent, [{ pid: 1021, ppid: 1020, command: 'videorc-resourc', samples: 2 }])
  const failures = persistentForkTransientFailures(persistent)
  assert.equal(failures.length, 1)
  assert.match(failures[0], /pid 1021 .*child of 1020.* 2 samples: not a pre-exec fork child/)
  // Two different fork children, one sample each, are ordinary forks.
  assert.deepEqual(
    persistentForkTransients([
      { forkTransientRows: [{ pid: 2001, ppid: 1020, command: 'videorc-resourc' }] },
      { forkTransientRows: [{ pid: 2002, ppid: 1020, command: 'videorc-resourc' }] }
    ]),
    []
  )
  assert.deepEqual(persistentForkTransientFailures([]), [])
})

test('a child with empty args is never taken for a pre-exec fork child', () => {
  const byPid = new Map([
    [1020, { pid: 1020, ppid: 1010, command: 'videorc-backend', args: '' }],
    [1021, { pid: 1021, ppid: 1020, command: 'videorc-backend', args: '   ' }]
  ])
  assert.equal(isPreExecForkChild(byPid.get(1021), byPid, { app: 'gpui' }), false)
})

test('still counts a backend child running different args under a backend parent', async () => {
  const table = parseProcessTable(`
  1000     1 1000  20000 node-MainThread node scripts/smoke-process-memory.mjs --gate
  1010  1000 1000 141000 Videorc /repo/target/release/Videorc --backend /repo/target/release/videorc-backend
  1020  1010 1000 146972 videorc-backend /repo/target/release/videorc-backend --port 0
  1021  1020 1000  90000 videorc-resourc /repo/target/release/videorc-backend --port 1
`)
  const byPid = new Map(table.map((row) => [row.pid, row]))
  assert.equal(isPreExecForkChild(table[3], byPid, { app: 'gpui' }), false)
})

test('still counts a real second backend spawned by the app or orphaned under pid 1', async () => {
  const table = parseProcessTable(`
  1000     1 1000  20000 node-MainThread node scripts/smoke-process-memory.mjs --gate
  1010  1000 1000 141000 Videorc /repo/target/release/Videorc --backend /repo/target/release/videorc-backend
  1020  1010 1000 143260 videorc-backend /repo/target/release/videorc-backend --port 0
  1022  1010 1000 143260 videorc-backend /repo/target/release/videorc-backend --port 0
  1023     1 1000  80000 videorc-backend /repo/target/release/videorc-backend --port 0
`)
  const census = await collectProcessCensus({
    ledgerPaths: [],
    pgid: 1000,
    app: 'gpui',
    readProcessTable: async () => table
  })
  assert.equal(census.summary.backend?.count, 3)
  assert.equal(census.summary.backend?.rssKb, 143260 + 143260 + 80000)
})
