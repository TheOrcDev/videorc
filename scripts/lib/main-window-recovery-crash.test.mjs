import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'

import {
  FORCE_PID_FALLBACK_ENV,
  countCrashDumpFiles,
  crashMainRenderer,
  isRecordedProcessPresent,
  parseWindowsChildProcesses,
  selectMainRendererProcess,
  shouldForcePidFallback,
  summarizeChildProcesses,
  windowsChildProcessesScript
} from './main-window-recovery-crash.mjs'
import { evaluateCrashRecovery } from './main-window-recovery-gates.mjs'

function makeClock() {
  let timeMs = 1_000
  return {
    now: () => timeMs,
    sleep: async (ms) => {
      timeMs += ms
    },
    advance: (ms) => {
      timeMs += ms
    }
  }
}

function sampleChildren(browserPid = 1000, mainPid = 2001, createdAtMs = 1766390000000) {
  return [
    {
      pid: 2000,
      ppid: browserPid,
      name: 'Videorc.exe',
      createdAtMs,
      commandLine: '"C:\\Videorc\\Videorc.exe" --type=gpu-process --gpu-preferences=foo'
    },
    {
      pid: mainPid,
      ppid: browserPid,
      name: 'Videorc.exe',
      createdAtMs,
      commandLine:
        '"C:\\Videorc\\Videorc.exe" --type=renderer --videorc-renderer-role=main --videorc-window-ground=solid'
    },
    {
      pid: 2002,
      ppid: browserPid,
      name: 'Videorc.exe',
      createdAtMs,
      commandLine: '"C:\\Videorc\\Videorc.exe" --type=renderer --videorc-renderer-role=comments'
    },
    {
      pid: 2003,
      ppid: browserPid,
      name: 'videorc-backend.exe',
      createdAtMs,
      commandLine: '"C:\\Videorc\\resources\\videorc-backend.exe"'
    },
    {
      pid: 9999,
      ppid: 8888,
      name: 'Videorc.exe',
      createdAtMs,
      commandLine: '"C:\\Other\\Videorc.exe" --type=renderer --videorc-renderer-role=main'
    }
  ]
}

test('windowsChildProcessesScript fails fast on CIM errors and validates browser PID', () => {
  const script = windowsChildProcessesScript(8788)
  const lines = script.split('\n')
  assert.equal(lines[0], "$ErrorActionPreference = 'Stop'")
  assert.match(script, /ParentProcessId = 8788/)
  assert.match(script, /ConvertTo-Json -InputObject \$rows -Compress/)
  for (const bad of [0, -1, 1.5, Number.NaN, '8788', null, undefined]) {
    assert.throws(() => windowsChildProcessesScript(bad), /Invalid browser PID/)
  }
})

test('shouldForcePidFallback is strictly off by default and requires exact 1', () => {
  assert.equal(shouldForcePidFallback({}), false)
  assert.equal(shouldForcePidFallback({ [FORCE_PID_FALLBACK_ENV]: '' }), false)
  assert.equal(shouldForcePidFallback({ [FORCE_PID_FALLBACK_ENV]: '0' }), false)
  assert.equal(shouldForcePidFallback({ [FORCE_PID_FALLBACK_ENV]: 'true' }), false)
  assert.equal(shouldForcePidFallback({ [FORCE_PID_FALLBACK_ENV]: '1' }), true)
})

test('countCrashDumpFiles counts nested .dmp files and ignores other files', () => {
  assert.deepEqual(countCrashDumpFiles(join(tmpdir(), 'nonexistent-crashpad-dir-xyz')), {
    count: 0,
    files: []
  })
  const dir = mkdtempSync(join(tmpdir(), 'videorc-crashpad-count-'))
  try {
    assert.deepEqual(countCrashDumpFiles(dir), { count: 0, files: [] })
    mkdirSync(join(dir, 'reports'), { recursive: true })
    writeFileSync(join(dir, 'settings.dat'), 'x')
    writeFileSync(join(dir, 'reports', 'b.dmp'), 'x')
    writeFileSync(join(dir, 'reports', 'a.DMP'), 'x')
    writeFileSync(join(dir, 'reports', 'notes.txt'), 'x')
    assert.deepEqual(countCrashDumpFiles(dir), { count: 2, files: ['a.DMP', 'b.dmp'] })
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('parseWindowsChildProcesses handles empty, single object, and array JSON', () => {
  assert.deepEqual(parseWindowsChildProcesses(''), [])
  assert.deepEqual(parseWindowsChildProcesses('null'), [])
  assert.deepEqual(parseWindowsChildProcesses('[]'), [])
  assert.deepEqual(
    parseWindowsChildProcesses(
      JSON.stringify({
        pid: 42,
        ppid: 10,
        name: 'Videorc.exe',
        createdAtMs: 12345,
        commandLine: '--type=renderer --videorc-renderer-role=main'
      })
    ),
    [
      {
        pid: 42,
        ppid: 10,
        name: 'Videorc.exe',
        createdAtMs: 12345,
        commandLine: '--type=renderer --videorc-renderer-role=main'
      }
    ]
  )
  const sorted = parseWindowsChildProcesses(
    JSON.stringify([
      { pid: 50, ppid: 10, name: 'b', createdAtMs: null, commandLine: '' },
      { pid: 20, ppid: 10, name: 'a', createdAtMs: 100, commandLine: '--type=renderer' },
      { pid: 0, ppid: 10, name: 'bad', createdAtMs: null, commandLine: '' }
    ])
  )
  assert.deepEqual(
    sorted.map((r) => r.pid),
    [20, 50]
  )
})

test('selectMainRendererProcess requires --videorc-renderer-role=main and refuses untagged or duplicate renderers', () => {
  const children = sampleChildren(1000, 2001)
  const picked = selectMainRendererProcess(children, 1000)
  assert.equal(picked.error, null)
  assert.equal(picked.matchedBy, 'role-flag')
  assert.equal(picked.process?.pid, 2001)
  assert.equal(picked.rendererCount, 2)

  assert.deepEqual(summarizeChildProcesses(children, 1000), [
    {
      pid: 2000,
      name: 'Videorc.exe',
      type: 'gpu-process',
      role: null,
      createdAtMs: 1766390000000
    },
    {
      pid: 2001,
      name: 'Videorc.exe',
      type: 'renderer',
      role: 'main',
      createdAtMs: 1766390000000
    },
    {
      pid: 2002,
      name: 'Videorc.exe',
      type: 'renderer',
      role: 'comments',
      createdAtMs: 1766390000000
    },
    {
      pid: 2003,
      name: 'videorc-backend.exe',
      type: null,
      role: null,
      createdAtMs: 1766390000000
    }
  ])
  assert.deepEqual(
    summarizeChildProcesses(
      [{ pid: 2004, ppid: 1000, name: 'Videorc.exe', commandLine: '--type=utility' }],
      1000
    ),
    [{ pid: 2004, name: 'Videorc.exe', type: 'utility', role: null, createdAtMs: null }]
  )

  const duplicateMain = [
    ...children,
    {
      pid: 2099,
      ppid: 1000,
      name: 'Videorc.exe',
      createdAtMs: 1766390000100,
      commandLine: '"C:\\Videorc\\Videorc.exe" --type=renderer --videorc-renderer-role=main'
    }
  ]
  const ambiguous = selectMainRendererProcess(duplicateMain, 1000)
  assert.equal(ambiguous.process, null)
  assert.match(ambiguous.error ?? '', /multiple main-role renderers/)

  // An untagged renderer (e.g. spare renderer) must never be selected.
  const soleUnlabeled = selectMainRendererProcess(
    [
      {
        pid: 3001,
        ppid: 1000,
        name: 'Videorc.exe',
        createdAtMs: 1,
        commandLine: '"C:\\Videorc\\Videorc.exe" --type=renderer'
      }
    ],
    1000
  )
  assert.equal(soleUnlabeled.process, null)
  assert.match(soleUnlabeled.error ?? '', /no --videorc-renderer-role=main/)

  // Refuses when the only renderer is an aux window (comments).
  const auxOnly = selectMainRendererProcess(
    [
      {
        pid: 3002,
        ppid: 1000,
        name: 'Videorc.exe',
        createdAtMs: 1,
        commandLine: '"C:\\Videorc\\Videorc.exe" --type=renderer --videorc-renderer-role=comments'
      }
    ],
    1000
  )
  assert.equal(auxOnly.process, null)
  assert.match(auxOnly.error ?? '', /no --videorc-renderer-role=main/)
})

test('isRecordedProcessPresent rejects PID reuse with different creation time or parent', () => {
  const recorded = { pid: 2001, ppid: 1000, createdAtMs: 5000 }
  assert.equal(
    isRecordedProcessPresent([{ pid: 2001, ppid: 1000, createdAtMs: 5000 }], recorded, 1000),
    true
  )
  assert.equal(
    isRecordedProcessPresent([{ pid: 2001, ppid: 1000, createdAtMs: 9999 }], recorded, 1000),
    false
  )
  assert.equal(
    isRecordedProcessPresent([{ pid: 2001, ppid: 7777, createdAtMs: 5000 }], recorded, 1000),
    false
  )
})

test('crashMainRenderer succeeds via CDP Page.crash without calling killProcess or emitting warning', async () => {
  const clock = makeClock()
  let logText = ''
  let children = sampleChildren(1000, 2001)
  const killedPids = []
  const logs = []
  let closed = false

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => logText,
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') {
          logText = 'Renderer process gone (crashed, exit -2147483645) for index.html.\n'
          children = children.filter((row) => row.pid !== 2001)
          return new Promise(() => {})
        }
        return { id: 1, result: {} }
      },
      close() {
        closed = true
      }
    }),
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      killedPids.push(pid)
      return { ok: true, status: 0, stdout: 'SUCCESS', stderr: '', error: null }
    },
    log: (line) => logs.push(line),
    ...clock
  })

  assert.equal(result.crashed, true)
  assert.equal(result.method, 'cdp-page-crash')
  assert.equal(result.rendererPid, 2001)
  assert.equal(result.pidExited, true)
  assert.equal(closed, true)
  assert.deepEqual(killedPids, [])
  assert.equal(result.diagnostics.fallback, null)
  assert.ok(!logs.some((line) => line.startsWith('::warning::')))
})

test('crashMainRenderer falls back to killing exact recorded PID and emits warning when Page.crash hangs renderer', async () => {
  const clock = makeClock()
  let logText = ''
  let children = sampleChildren(1000, 2001)
  const killedPids = []
  const logs = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => logText,
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') {
          // Simulates Windows hang: renderer stops answering and never exits.
          return new Promise(() => {})
        }
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      killedPids.push(pid)
      children = children.filter((row) => row.pid !== pid)
      logText = [
        'Renderer process gone (killed, exit 1) for index.html.',
        'Reloading the main window: its renderer process is gone (killed, exit 1) (capture state: idle).'
      ].join('\n')
      return {
        ok: true,
        status: 0,
        stdout: `SUCCESS: The process with PID ${pid} has been terminated.`,
        stderr: '',
        error: null
      }
    },
    log: (line) => logs.push(line),
    ...clock
  })

  assert.equal(result.crashed, true)
  assert.equal(result.method, 'pid-kill-fallback')
  assert.equal(result.rendererPid, 2001)
  assert.equal(result.pidExited, true)
  assert.equal(result.sawCrashLog, true)
  assert.deepEqual(killedPids, [2001])
  assert.equal(result.diagnostics.cdp.pageEnable, 'ok')
  assert.equal(result.diagnostics.cdp.pageCrash, 'no-reply')
  assert.equal(result.diagnostics.fallback?.reason, 'page-crash-did-not-terminate-renderer')
  assert.equal(result.diagnostics.fallback?.aliveBeforeKill, true)
  assert.deepEqual(
    evaluateCrashRecovery({ crashed: result.crashed, remounted: true, log: logText }),
    []
  )
  assert.ok(logs.some((line) => line.includes('pageCrash=no-reply')))
  assert.ok(
    logs.some(
      (line) => line.startsWith('::warning::') && line.includes('CDP Page.crash did not terminate')
    )
  )
})

test('crashMainRenderer forcePidFallback skips Page.crash and kills the recorded main renderer PID', async () => {
  const clock = makeClock()
  let logText = ''
  let children = sampleChildren(1000, 2001)
  let cdpTouched = false
  const killedPids = []
  const logs = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    forcePidFallback: true,
    readLog: () => logText,
    getMainTarget: async () => {
      cdpTouched = true
      return { webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }
    },
    openSession: async () => {
      cdpTouched = true
      throw new Error('openSession must not be called when forcePidFallback is true')
    },
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      killedPids.push(pid)
      children = children.filter((row) => row.pid !== pid)
      logText = [
        'Renderer process gone (killed, exit 1) for index.html.',
        'Reloading the main window: its renderer process is gone (killed, exit 1) (capture state: idle).'
      ].join('\n')
      return { ok: true, status: 0, stdout: 'SUCCESS', stderr: '', error: null }
    },
    log: (line) => logs.push(line),
    ...clock
  })

  assert.equal(cdpTouched, false)
  assert.equal(result.crashed, true)
  assert.equal(result.method, 'pid-kill-fallback')
  assert.equal(result.rendererPid, 2001)
  assert.equal(result.pidExited, true)
  assert.deepEqual(killedPids, [2001])
  assert.equal(result.diagnostics.forcePidFallback, true)
  assert.equal(result.diagnostics.cdp.pageCrash, 'skipped (forced pid fallback)')
  assert.equal(result.diagnostics.fallback?.reason, 'forced-pid-fallback')
  assert.ok(logs.some((line) => line.startsWith('::warning::') && line.includes('forced via')))
})

test('crashMainRenderer labels self-exit right before taskkill as renderer-exited-before-kill', async () => {
  const clock = makeClock()
  let logText = ''
  let children = sampleChildren(1000, 2001)
  const logs = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => logText,
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      // Renderer exited by itself in the instant between aliveBeforeKill and taskkill.
      children = children.filter((row) => row.pid !== pid)
      logText = 'Renderer process gone (crashed, exit -2147483645) for index.html.\n'
      return {
        ok: false,
        status: 128,
        stdout: '',
        stderr: `ERROR: The process "${pid}" not found.`,
        error: null
      }
    },
    log: (line) => logs.push(line),
    ...clock
  })

  assert.equal(result.crashed, true)
  assert.equal(result.method, 'renderer-exited-before-kill')
  assert.equal(result.pidExited, true)
  assert.ok(!logs.some((line) => line.startsWith('::warning::')))
})

test('crashMainRenderer logs CDP error from Page.crash, breaks early, and falls back to PID kill', async () => {
  const clock = makeClock()
  let logText = ''
  let children = sampleChildren(1000, 2001)
  const killedPids = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => logText,
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') {
          return { id: 3, error: { code: -32000, message: 'Crash not allowed' } }
        }
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      killedPids.push(pid)
      children = children.filter((row) => row.pid !== pid)
      logText = 'Renderer process gone (killed, exit 1) for index.html.\n'
      return { ok: true, status: 0, stdout: 'SUCCESS', stderr: '', error: null }
    },
    log: () => {},
    pageCrashWaitMs: 6_000,
    pollMs: 200,
    ...clock
  })

  assert.equal(result.crashed, true)
  assert.equal(result.method, 'pid-kill-fallback')
  assert.equal(result.diagnostics.cdp.pageCrash, 'cdp-error(-32000): Crash not allowed')
  assert.equal(result.diagnostics.fallback?.reason, 'page-crash-cdp-error')
  assert.ok(result.diagnostics.cdp.waitedMs < 1_000)
  assert.deepEqual(killedPids, [2001])
})

test('crashMainRenderer never kills a reloaded replacement renderer on a late Page.crash exit', async () => {
  const clock = makeClock()
  let logText = ''
  let listCalls = 0
  const killedPids = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => logText,
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => {
      listCalls += 1
      if (listCalls === 1) {
        return sampleChildren(1000, 2001, 1_000)
      }
      // Original 2001 exited; replacement main renderer 2055 is already running!
      logText = 'Renderer process gone (crashed, exit -2147483645) for index.html.\n'
      return sampleChildren(1000, 2055, 9_000)
    },
    killProcess: async (pid) => {
      killedPids.push(pid)
      return { ok: true, status: 0, stdout: '', stderr: '', error: null }
    },
    log: () => {},
    ...clock
  })

  assert.equal(result.crashed, true)
  assert.equal(result.method, 'cdp-page-crash')
  assert.equal(result.rendererPid, 2001)
  assert.equal(result.pidExited, true)
  assert.deepEqual(killedPids, [])
  assert.equal(result.diagnostics.fallback?.aliveBeforeKill, false)
})

test('crashMainRenderer fails honestly if the pre-kill process query errors instead of assuming renderer exited', async () => {
  const clock = makeClock()
  let calls = 0
  const killedPids = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => '',
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => {
      calls += 1
      if (calls === 1) return sampleChildren(1000, 2001)
      throw new Error('Win32_Process query failed (exit=1): CIM error')
    },
    killProcess: async (pid) => {
      killedPids.push(pid)
      return { ok: true, status: 0, stdout: '', stderr: '', error: null }
    },
    log: () => {},
    ...clock
  })

  assert.equal(result.crashed, false)
  assert.equal(result.pidExited, false)
  assert.equal(result.diagnostics.fallback?.aliveBeforeKill, null)
  assert.deepEqual(killedPids, [])
})

test('crashMainRenderer fails honestly if the renderer survives taskkill', async () => {
  const clock = makeClock()
  const children = sampleChildren(1000, 2001)
  const killedPids = []

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => '',
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      killedPids.push(pid)
      return { ok: false, status: 1, stdout: '', stderr: 'ERROR: Access is denied.', error: null }
    },
    log: () => {},
    ...clock
  })

  assert.equal(result.crashed, false)
  assert.equal(result.method, 'failed')
  assert.equal(result.pidExited, false)
  assert.equal(result.sawCrashLog, false)
  assert.deepEqual(killedPids, [2001])
  assert.equal(
    evaluateCrashRecovery({ crashed: result.crashed, remounted: false, log: '' }).length,
    4
  )
})

test('crashMainRenderer fails honestly if renderer exits after kill but backend.log never logs it', async () => {
  const clock = makeClock()
  let children = sampleChildren(1000, 2001)

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => '',
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => children,
    killProcess: async (pid) => {
      children = children.filter((row) => row.pid !== pid)
      return { ok: true, status: 0, stdout: 'SUCCESS', stderr: '', error: null }
    },
    log: () => {},
    ...clock
  })

  assert.equal(result.crashed, false)
  assert.equal(result.method, 'failed')
  assert.equal(result.pidExited, true)
  assert.equal(result.sawCrashLog, false)
})

test('crashMainRenderer fails honestly without killing anything when main renderer PID is ambiguous', async () => {
  const clock = makeClock()
  const killedPids = []
  const ambiguousChildren = [
    ...sampleChildren(1000, 2001),
    {
      pid: 2009,
      ppid: 1000,
      name: 'Videorc.exe',
      createdAtMs: 1766390000050,
      commandLine: '"C:\\Videorc\\Videorc.exe" --type=renderer --videorc-renderer-role=main'
    }
  ]

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => '',
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => ambiguousChildren,
    killProcess: async (pid) => {
      killedPids.push(pid)
      return { ok: true, status: 0, stdout: '', stderr: '', error: null }
    },
    log: () => {},
    ...clock
  })

  assert.equal(result.crashed, false)
  assert.equal(result.method, 'failed')
  assert.equal(result.rendererPid, null)
  assert.deepEqual(killedPids, [])
})

test('crashMainRenderer never treats a failed process-exit query as proof the renderer died', async () => {
  const clock = makeClock()
  let calls = 0

  const result = await crashMainRenderer({
    browserPid: 1000,
    readLog: () => '',
    getMainTarget: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9999/page/1' }),
    openSession: async () => ({
      onEvent() {},
      waitClosed: () => new Promise(() => {}),
      async send(method) {
        if (method === 'Page.crash') return new Promise(() => {})
        return { id: 1, result: {} }
      },
      close() {}
    }),
    listChildProcesses: async () => {
      calls += 1
      if (calls <= 2) return sampleChildren(1000, 2001)
      throw new Error('CIM query timed out')
    },
    killProcess: async () => ({ ok: true, status: 0, stdout: 'SUCCESS', stderr: '', error: null }),
    log: () => {},
    ...clock
  })

  assert.equal(result.crashed, false)
  assert.equal(result.pidExited, false)
})

test('windows.yml keeps force_recovery_pid_fallback off by default and gated to non-main workflow_dispatch', () => {
  const workflow = readFileSync(
    new URL('../../.github/workflows/windows.yml', import.meta.url),
    'utf8'
  )
  assert.match(
    workflow,
    /force_recovery_pid_fallback:\s*\n[\s\S]*?default:\s*false\s*\n\s*type:\s*boolean/
  )
  assert.match(
    workflow,
    /VIDEORC_SMOKE_RECOVERY_FORCE_PID_FALLBACK:\s*\$\{\{\s*github\.event_name == 'workflow_dispatch' && github\.ref != 'refs\/heads\/main'/
  )
})
