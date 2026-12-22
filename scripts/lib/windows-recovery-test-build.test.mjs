import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { createServer } from 'node:net'
import { join, resolve } from 'node:path'
import { describe, it } from 'node:test'

import {
  DEFAULT_PACK_TIMEOUT_MS,
  RecoveryPackTimeoutError,
  isRecoveryPackTimeoutError,
  killChildProcessTree,
  runNodeCommand,
  runWindowsRecoveryTestBuild
} from './windows-recovery-test-build.mjs'

function fixture() {
  const productionExecutable = resolve('fixture/production/Videorc.exe')
  const testDirectory = resolve('fixture/separate-test')
  const calls = []
  const warnings = []
  const preparedDirs = []
  const options = {
    repoRoot: resolve('.'),
    productionExecutable,
    testDirectory,
    viteCli: 'vite-cli',
    builderCli: 'builder-cli',
    env: { PATH: 'tools' },
    preparePackDirectory: (dir, attempt) => preparedDirs.push({ dir, attempt }),
    logWarn: (message) => warnings.push(message),
    run: async (args, config) => {
      calls.push({ args, ...config })
    },
    readIdentity: (path) => ({ [path]: path === productionExecutable ? 'original' : 'test' }),
    readFlags: (path) => ({ packagedTestHooks: path !== productionExecutable })
  }
  return { options, calls, warnings, preparedDirs }
}

function isPidAlive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return error?.code === 'EPERM'
  }
}

async function waitUntilDead(pid, deadlineMs = 3_000) {
  const deadline = Date.now() + deadlineMs
  while (Date.now() < deadline) {
    if (!isPidAlive(pid)) return true
    await new Promise((done) => setTimeout(done, 25))
  }
  return !isPidAlive(pid)
}

function startReadyServer() {
  return new Promise((resolveServer, rejectServer) => {
    let resolveMessage
    const messagePromise = new Promise((done) => {
      resolveMessage = done
    })
    const server = createServer((socket) => {
      let data = ''
      socket.setEncoding('utf8')
      socket.on('data', (chunk) => {
        data += chunk
        const newline = data.indexOf('\n')
        if (newline !== -1) {
          resolveMessage(JSON.parse(data.slice(0, newline)))
          socket.end()
        }
      })
    })
    server.once('error', rejectServer)
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      resolveServer({
        port,
        waitForMessage: () => messagePromise,
        close: () =>
          new Promise((done) => {
            server.closeAllConnections?.()
            server.close(() => done())
          })
      })
    })
  })
}

// Inline Node script that spawns a real grandchild process directly (no shell)
// and reports both PIDs over TCP once the grandchild is live, then hangs until killed.
function hangWithGrandchildArgs(port) {
  const grandchildScript = [
    `const net = require('node:net');`,
    `setTimeout(() => process.exit(0), 30000);`,
    `const sock = net.connect(${port}, '127.0.0.1', () => {`,
    `  sock.write(JSON.stringify({ childPid: Number(process.env.PARENT_PID), grandchildPid: process.pid }) + '\\n', () => sock.end());`,
    `});`,
    `setInterval(() => {}, 60000);`
  ].join(' ')
  const childScript = [
    `const { spawn } = require('node:child_process');`,
    `setTimeout(() => process.exit(0), 30000);`,
    `spawn(process.execPath, ['-e', ${JSON.stringify(grandchildScript)}], {`,
    `  stdio: 'ignore',`,
    `  windowsHide: true,`,
    `  env: { ...process.env, PARENT_PID: String(process.pid) }`,
    `});`,
    `setInterval(() => {}, 60000);`
  ].join(' ')
  return ['-e', childScript]
}

describe('Windows recovery test package isolation', () => {
  it('checks production hardening, builds only a separate test directory and probes that executable', async () => {
    const { options, calls, preparedDirs } = fixture()
    const result = await runWindowsRecoveryTestBuild(options)
    const attempt1 = join(options.testDirectory, 'attempt-1')
    assert.equal(result.evidenceKind, 'packaged-test-build')
    assert.equal(result.packAttempts, 1)
    assert.deepEqual(preparedDirs, [{ dir: attempt1, attempt: 1 }])
    assert.deepEqual(calls[0].args.slice(1), ['--app', options.productionExecutable])
    assert.equal(calls[0].timeoutMs, undefined)
    assert.equal(calls[1].env.VIDEORC_PACKAGED_TEST_HOOKS, '1')
    assert.equal(calls[1].timeoutMs, undefined)
    assert.equal(calls[2].env.CSC_IDENTITY_AUTO_DISCOVERY, 'false')
    assert.equal(calls[2].timeoutMs, DEFAULT_PACK_TIMEOUT_MS)
    assert.ok(calls[2].args.includes(`--config.directories.output=${attempt1}`))
    assert.ok(calls[2].args.includes('dir'))
    assert.ok(!calls[2].args.includes('nsis'))
    assert.ok(calls[3].args.includes('--allow-test-hooks'))
    assert.equal(calls[3].timeoutMs, undefined)
    assert.equal(
      calls[4].env.VIDEORC_PERF_APP_EXECUTABLE,
      join(attempt1, 'win-unpacked', 'Videorc.exe')
    )
    assert.equal(calls[4].timeoutMs, undefined)
    assert.deepEqual(options.env, { PATH: 'tools' })
  })

  for (const output of ['fixture/production', 'fixture/production/nested', 'fixture']) {
    it(`rejects an overlapping output ${output} before any command`, async () => {
      const { options, calls } = fixture()
      await assert.rejects(
        () => runWindowsRecoveryTestBuild({ ...options, testDirectory: resolve(output) }),
        /outside the production/
      )
      assert.equal(calls.length, 0)
    })
  }

  it('does not run a smoke or build when the production hardening check fails', async () => {
    const { options } = fixture()
    let count = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          run() {
            count++
            throw new Error('bad fuse')
          }
        }),
      /bad fuse/
    )
    assert.equal(count, 1)
  })

  it('refuses a test-enabled original installer', async () => {
    const { options, calls } = fixture()
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({ ...options, readFlags: () => ({ packagedTestHooks: true }) }),
      /installer under test/
    )
    assert.equal(calls.length, 1)
  })

  it('refuses a second package with missing test hooks before running the smoke', async () => {
    const { options, calls } = fixture()
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          readFlags: () => ({ packagedTestHooks: false })
        }),
      /separate packaged test build/
    )
    assert.equal(calls.length, 4)
  })

  it('fails when the test build changes the original even if the probe would pass', async () => {
    const { options } = fixture()
    let originalReads = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          readIdentity(path) {
            return {
              hash: path === options.productionExecutable ? String(++originalReads) : 'test'
            }
          }
        }),
      /production package changed/
    )
  })

  it('preserves a failed smoke result without retrying while still checking the original bytes', async () => {
    const { options } = fixture()
    let originalReads = 0
    let smokeCalls = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          readIdentity(path) {
            if (path === options.productionExecutable) originalReads++
            return { hash: path }
          },
          run(args) {
            if (args[0].endsWith('smoke-windows-main-window-recovery.mjs')) {
              smokeCalls++
              throw new Error('recovery failed')
            }
          }
        }),
      /recovery failed/
    )
    assert.equal(smokeCalls, 1)
    assert.equal(originalReads, 2)
  })
})

describe('Windows recovery test package pack timeout and retry', () => {
  it('retries packing exactly once in a fresh folder when attempt 1 times out, without re-running vite', async () => {
    const { options, calls, warnings, preparedDirs } = fixture()
    let packCalls = 0
    const result = await runWindowsRecoveryTestBuild({
      ...options,
      packTimeoutMs: 5_000,
      async run(args, config) {
        calls.push({ args, ...config })
        if (args[0] === options.builderCli) {
          packCalls++
          if (packCalls === 1) {
            throw new RecoveryPackTimeoutError('builder-cli timed out after 5s', {
              timeoutMs: 5_000,
              pid: 4242,
              treeKilled: true,
              exited: true
            })
          }
        }
      }
    })
    const attempt1 = join(options.testDirectory, 'attempt-1')
    const attempt2 = join(options.testDirectory, 'attempt-2')
    assert.equal(result.packAttempts, 2)
    assert.equal(packCalls, 2)
    assert.deepEqual(preparedDirs, [
      { dir: attempt1, attempt: 1 },
      { dir: attempt2, attempt: 2 }
    ])
    assert.equal(calls.filter((c) => c.args[0] === options.viteCli).length, 1)
    const builderCalls = calls.filter((c) => c.args[0] === options.builderCli)
    assert.ok(builderCalls[0].args.includes(`--config.directories.output=${attempt1}`))
    assert.ok(builderCalls[1].args.includes(`--config.directories.output=${attempt2}`))
    assert.equal(warnings.length, 1)
    assert.match(warnings[0], /::warning::.*attempt 1\/2.*fresh output folder/)
    const smokeCall = calls.find((c) =>
      c.args[0].endsWith('smoke-windows-main-window-recovery.mjs')
    )
    assert.equal(
      smokeCall.env.VIDEORC_PERF_APP_EXECUTABLE,
      join(attempt2, 'win-unpacked', 'Videorc.exe')
    )
  })

  it('fails clearly after a second pack hang without a third attempt or running the smoke', async () => {
    const { options, calls, warnings } = fixture()
    let packCalls = 0
    let originalReads = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          packTimeoutMs: 5_000,
          readIdentity(path) {
            if (path === options.productionExecutable) originalReads++
            return { [path]: 'original' }
          },
          async run(args, config) {
            calls.push({ args, ...config })
            if (args[0] === options.builderCli) {
              packCalls++
              throw new RecoveryPackTimeoutError(`hung on attempt ${packCalls}`, {
                timeoutMs: 5_000,
                pid: 1000 + packCalls,
                treeKilled: true,
                exited: true
              })
            }
          }
        }),
      (error) => {
        assert.ok(isRecoveryPackTimeoutError(error))
        assert.match(error.message, /timed out on attempt 2\/2 after 5s per attempt/)
        assert.match(error.message, /aborting without further retries/)
        return true
      }
    )
    assert.equal(packCalls, 2)
    assert.equal(warnings.length, 1)
    assert.equal(
      calls.some((c) => c.args[0].endsWith('smoke-windows-main-window-recovery.mjs')),
      false
    )
    assert.equal(originalReads, 2)
  })

  it('never retries or hides a real npm or electron-builder failure on attempt 1', async () => {
    const { options, calls, warnings } = fixture()
    let packCalls = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          async run(args, config) {
            calls.push({ args, ...config })
            if (args[0] === options.builderCli) {
              packCalls++
              throw new Error('builder-cli failed: exit=1, signal=null (npm error ENOENT)')
            }
          }
        }),
      /builder-cli failed: exit=1, signal=null \(npm error ENOENT\)/
    )
    assert.equal(packCalls, 1)
    assert.equal(warnings.length, 0)
    assert.equal(
      calls.some((c) => c.args[0].endsWith('smoke-windows-main-window-recovery.mjs')),
      false
    )
  })

  it('aborts without retrying if the hung pack process did not exit after kill', async () => {
    const { options, calls, warnings } = fixture()
    let packCalls = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          packTimeoutMs: 5_000,
          async run(args, config) {
            calls.push({ args, ...config })
            if (args[0] === options.builderCli) {
              packCalls++
              throw new RecoveryPackTimeoutError('still alive after kill', {
                timeoutMs: 5_000,
                pid: 7777,
                treeKilled: false,
                exited: false
              })
            }
          }
        }),
      /did not exit after kill.*aborting without retrying/
    )
    assert.equal(packCalls, 1)
    assert.equal(warnings.length, 0)
  })

  it('never hides a real error on attempt 2 after attempt 1 timed out', async () => {
    const { options, calls } = fixture()
    let packCalls = 0
    await assert.rejects(
      () =>
        runWindowsRecoveryTestBuild({
          ...options,
          packTimeoutMs: 5_000,
          async run(args, config) {
            calls.push({ args, ...config })
            if (args[0] === options.builderCli) {
              packCalls++
              if (packCalls === 1) {
                throw new RecoveryPackTimeoutError('hung once', { timeoutMs: 5_000 })
              }
              throw new Error('builder-cli failed: exit=1, signal=null (broken package.json)')
            }
          }
        }),
      /builder-cli failed: exit=1, signal=null \(broken package\.json\)/
    )
    assert.equal(packCalls, 2)
  })
})

describe('Windows process-tree kill contract', () => {
  it('kills only the recorded child PID tree with taskkill /PID <pid> /T /F on Windows', async () => {
    const execCalls = []
    const child = { exitCode: null, signalCode: null, kill: () => {} }
    const result = await killChildProcessTree(4321, child, {
      platform: 'win32',
      taskkillTimeoutMs: 7_500,
      execFileAsync: async (file, args, opts) => {
        execCalls.push({ file, args, opts })
        return { stdout: '', stderr: '' }
      }
    })
    assert.deepEqual(result, { killed: true, method: 'taskkill' })
    assert.deepEqual(execCalls, [
      {
        file: 'taskkill',
        args: ['/PID', '4321', '/T', '/F'],
        opts: { windowsHide: true, timeout: 7_500 }
      }
    ])
  })

  it('never runs taskkill on Windows if the child already exited (PID reuse guard)', async () => {
    let taskkillCalled = false
    const child = { exitCode: 0, signalCode: null, kill: () => {} }
    const result = await killChildProcessTree(4321, child, {
      platform: 'win32',
      execFileAsync: async () => {
        taskkillCalled = true
        throw new Error('taskkill must never run on an already-exited Windows PID')
      }
    })
    assert.equal(taskkillCalled, false)
    assert.deepEqual(result, { killed: false, method: 'none', reason: 'already-exited' })
  })

  it('falls back to child.kill(SIGKILL) when taskkill fails while the child is still live', async () => {
    const signals = []
    const child = {
      exitCode: null,
      signalCode: null,
      kill: (sig) => signals.push(sig)
    }
    const result = await killChildProcessTree(4321, child, {
      platform: 'win32',
      execFileAsync: async () => {
        throw new Error('taskkill unavailable')
      }
    })
    assert.equal(result.killed, false)
    assert.equal(result.method, 'taskkill')
    assert.deepEqual(signals, ['SIGKILL'])
  })

  it('spawns without detached on win32 and triggers Windows tree kill on timeout', async () => {
    const spawnCalls = []
    const killCalls = []
    const fakeChild = new EventEmitter()
    fakeChild.pid = 9876
    fakeChild.exitCode = null
    fakeChild.signalCode = null
    fakeChild.kill = () => {}

    let scheduledCallback = null
    await assert.rejects(
      () =>
        runNodeCommand(['builder-cli'], {
          cwd: '.',
          env: {},
          timeoutMs: 5_000,
          platform: 'win32',
          spawnProcess: (cmd, args, opts) => {
            spawnCalls.push({ cmd, args, opts })
            return fakeChild
          },
          killTree: async (pid, child, opts) => {
            killCalls.push({ pid, opts })
            fakeChild.exitCode = 1
            fakeChild.emit('exit', 1, null)
            return { killed: true, method: 'taskkill' }
          },
          setTimer: (fn) => {
            scheduledCallback = fn
            queueMicrotask(() => scheduledCallback())
            return 1
          },
          clearTimer: () => {}
        }),
      (error) => {
        assert.ok(isRecoveryPackTimeoutError(error))
        assert.equal(error.pid, 9876)
        assert.equal(error.treeKilled, true)
        assert.equal(error.exited, true)
        assert.equal(error.killMethod, 'taskkill')
        return true
      }
    )
    assert.equal(spawnCalls[0].opts.detached, false)
    assert.equal(spawnCalls[0].opts.windowsHide, true)
    assert.deepEqual(killCalls, [
      { pid: 9876, opts: { platform: 'win32', taskkillTimeoutMs: 10_000 } }
    ])
  })
})

describe('runNodeCommand real subprocess behavior', () => {
  it('kills a real hung child and its grandchild process tree on timeout', async () => {
    const server = await startReadyServer()
    let pids = null
    let fallbackTimer = null
    try {
      await assert.rejects(
        () =>
          runNodeCommand(hangWithGrandchildArgs(server.port), {
            timeoutMs: 5_000,
            stdio: 'ignore',
            setTimer: (fn) => {
              // Fire timeout as soon as the grandchild proves it is alive over TCP
              // (zero fixed sleeps; 15s fallback prevents any hang if startup fails).
              fallbackTimer = setTimeout(fn, 15_000)
              server.waitForMessage().then((msg) => {
                pids = msg
                clearTimeout(fallbackTimer)
                fn()
              })
              return fallbackTimer
            },
            clearTimer: (id) => clearTimeout(id)
          }),
        (error) => {
          assert.ok(isRecoveryPackTimeoutError(error))
          assert.equal(error.treeKilled, true)
          assert.equal(error.exited, true)
          return true
        }
      )
      assert.ok(pids?.childPid > 0, 'expected child PID over readiness channel')
      assert.ok(pids?.grandchildPid > 0, 'expected grandchild PID over readiness channel')
      assert.equal(
        await waitUntilDead(pids.childPid),
        true,
        `hung child pid=${pids.childPid} must be dead after timeout`
      )
      assert.equal(
        await waitUntilDead(pids.grandchildPid),
        true,
        `hung grandchild pid=${pids.grandchildPid} must be dead after tree kill`
      )
    } finally {
      clearTimeout(fallbackTimer)
      if (pids?.grandchildPid && isPidAlive(pids.grandchildPid)) {
        try {
          process.kill(pids.grandchildPid, 'SIGKILL')
        } catch {
          // Already exited.
        }
      }
      if (pids?.childPid && isPidAlive(pids.childPid)) {
        try {
          process.kill(pids.childPid, 'SIGKILL')
        } catch {
          // Already exited.
        }
      }
      await server.close()
    }
  })

  it('times out a real hanging child using the real default setTimeout', async () => {
    await assert.rejects(
      () =>
        runNodeCommand(['-e', 'setInterval(() => {}, 60000)'], {
          timeoutMs: 120,
          stdio: 'ignore'
        }),
      (error) => {
        assert.ok(isRecoveryPackTimeoutError(error))
        assert.equal(error.treeKilled, true)
        assert.equal(error.exited, true)
        return true
      }
    )
  })

  it('rejects a real non-zero child exit as a plain Error, never as a timeout', async () => {
    await assert.rejects(
      () =>
        runNodeCommand(['-e', 'process.exit(17)'], {
          timeoutMs: 10_000,
          stdio: 'ignore'
        }),
      (error) => {
        assert.equal(isRecoveryPackTimeoutError(error), false)
        assert.match(error.message, /failed: exit=17, signal=null/)
        return true
      }
    )
  })

  it('recovers end-to-end when pack attempt 1 hangs with a grandchild and attempt 2 succeeds in a fresh folder', async () => {
    const server = await startReadyServer()
    const { options, calls, warnings } = fixture()
    let pids = null
    let fallbackTimer = null
    let packAttempt = 0
    try {
      const result = await runWindowsRecoveryTestBuild({
        ...options,
        packTimeoutMs: 5_000,
        async run(args, config) {
          calls.push({ args, ...config })
          if (args[0] !== options.builderCli) return
          packAttempt++
          if (packAttempt === 1) {
            await runNodeCommand(hangWithGrandchildArgs(server.port), {
              timeoutMs: config.timeoutMs,
              stdio: 'ignore',
              setTimer: (fn) => {
                fallbackTimer = setTimeout(fn, 15_000)
                server.waitForMessage().then((msg) => {
                  pids = msg
                  clearTimeout(fallbackTimer)
                  fn()
                })
                return fallbackTimer
              },
              clearTimer: (id) => clearTimeout(id)
            })
            return
          }
          await runNodeCommand(['-e', 'process.exit(0)'], {
            timeoutMs: config.timeoutMs,
            stdio: 'ignore'
          })
        }
      })
      assert.equal(result.packAttempts, 2)
      assert.equal(packAttempt, 2)
      assert.equal(warnings.length, 1)
      assert.ok(pids?.childPid > 0)
      assert.ok(pids?.grandchildPid > 0)
      assert.equal(await waitUntilDead(pids.childPid), true)
      assert.equal(await waitUntilDead(pids.grandchildPid), true)
      const smokeCall = calls.find((c) =>
        c.args[0].endsWith('smoke-windows-main-window-recovery.mjs')
      )
      assert.equal(
        smokeCall.env.VIDEORC_PERF_APP_EXECUTABLE,
        join(options.testDirectory, 'attempt-2', 'win-unpacked', 'Videorc.exe')
      )
    } finally {
      clearTimeout(fallbackTimer)
      if (pids?.grandchildPid && isPidAlive(pids.grandchildPid)) {
        try {
          process.kill(pids.grandchildPid, 'SIGKILL')
        } catch {
          // Already exited.
        }
      }
      if (pids?.childPid && isPidAlive(pids.childPid)) {
        try {
          process.kill(pids.childPid, 'SIGKILL')
        } catch {
          // Already exited.
        }
      }
      await server.close()
    }
  })
})
