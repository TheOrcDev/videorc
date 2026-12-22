import { execFile, spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path'

import { readPackagedBuildFlags } from './packaged-app-hardening.mjs'

// Healthy `electron-builder --win dir` on hosted windows-latest takes ~75-85s
// (of which `npm list` is ~6s). 4 min gives ~3x headroom on slow runners while
// catching a 20-minute npm hang fast enough for one retry + recovery smoke
// inside the 20-minute workflow step.
export const DEFAULT_PACK_TIMEOUT_MS = 4 * 60 * 1000
export const PACK_MAX_ATTEMPTS = 2
export const DEFAULT_KILL_GRACE_MS = 10_000

export class RecoveryPackTimeoutError extends Error {
  constructor(message, details = {}) {
    super(message)
    this.name = 'RecoveryPackTimeoutError'
    this.code = 'RECOVERY_PACK_TIMEOUT'
    this.timeoutMs = details.timeoutMs ?? null
    this.pid = details.pid ?? null
    this.treeKilled = details.treeKilled ?? null
    this.exited = details.exited ?? null
    this.killMethod = details.killMethod ?? null
  }
}

export function isRecoveryPackTimeoutError(error) {
  return error instanceof RecoveryPackTimeoutError || error?.code === 'RECOVERY_PACK_TIMEOUT'
}

function identity(executable) {
  return Object.fromEntries(
    [executable, join(dirname(executable), 'resources', 'app.asar')].map((path) => [
      path,
      createHash('sha256').update(readFileSync(path)).digest('hex')
    ])
  )
}

function assertOutsideProduction(productionDirectory, candidate) {
  for (const [parent, child] of [
    [productionDirectory, candidate],
    [candidate, productionDirectory]
  ]) {
    const path = relative(parent, child)
    if (!isAbsolute(path) && path !== '..' && !path.startsWith(`..${sep}`)) {
      throw new Error('Recovery test output must be outside the production package.')
    }
  }
}

function execFilePromise(file, args, options) {
  return new Promise((resolveExec, rejectExec) => {
    execFile(file, args, options, (error, stdout, stderr) => {
      if (error) {
        rejectExec(error)
        return
      }
      resolveExec({ stdout, stderr })
    })
  })
}

function isChildExited(child) {
  return Boolean(child && (child.exitCode !== null || child.signalCode !== null))
}

function waitForChildExit(child, graceMs) {
  if (isChildExited(child)) return Promise.resolve(true)
  return new Promise((resolveExit) => {
    const onExit = () => {
      clearTimeout(timer)
      resolveExit(true)
    }
    const timer = setTimeout(() => {
      child.off('exit', onExit)
      resolveExit(isChildExited(child))
    }, graceMs)
    child.once('exit', onExit)
  })
}

/**
 * Kill a hung child's entire process tree by its own recorded PID only.
 * Never scans for or kills processes by name.
 */
export async function killChildProcessTree(
  pid,
  child,
  {
    platform = process.platform,
    execFileAsync = execFilePromise,
    killPid = process.kill.bind(process),
    taskkillTimeoutMs = DEFAULT_KILL_GRACE_MS
  } = {}
) {
  if (!Number.isInteger(pid) || pid <= 0) {
    return { killed: false, method: 'none', reason: 'invalid-pid' }
  }
  if (platform === 'win32') {
    // Once Node sees a child exit on Windows, its PID can be reassigned to an
    // unrelated process; never run taskkill against an already-exited child.
    if (isChildExited(child)) {
      return { killed: false, method: 'none', reason: 'already-exited' }
    }
    try {
      await execFileAsync('taskkill', ['/PID', String(pid), '/T', '/F'], {
        windowsHide: true,
        timeout: taskkillTimeoutMs
      })
      return { killed: true, method: 'taskkill' }
    } catch (error) {
      if (!isChildExited(child)) {
        try {
          child?.kill('SIGKILL')
        } catch {
          // Nothing left to signal.
        }
      }
      return { killed: false, method: 'taskkill', error: error?.message ?? String(error) }
    }
  }
  // POSIX: timed children run detached in their own process group (-pid),
  // whose PGID is not reused while any descendant lives.
  try {
    killPid(-pid, 'SIGKILL')
    return { killed: true, method: 'process-group-sigkill' }
  } catch (error) {
    if (error?.code === 'ESRCH') {
      if (!isChildExited(child)) {
        try {
          child?.kill('SIGKILL')
        } catch {
          // Nothing left to signal.
        }
      }
      return { killed: true, method: 'process-group-sigkill', reason: 'already-gone' }
    }
    if (!isChildExited(child)) {
      try {
        child?.kill('SIGKILL')
      } catch {
        // Nothing left to signal.
      }
    }
    return {
      killed: false,
      method: 'process-group-sigkill',
      error: error?.message ?? String(error)
    }
  }
}

/**
 * Run a Node script as a child process. When `timeoutMs` is set, a hang kills
 * the child's whole process tree by its own PID and rejects with
 * RecoveryPackTimeoutError; real exit errors and spawn errors reject as plain
 * Errors and are never classified as timeouts.
 */
export function runNodeCommand(
  args,
  {
    cwd,
    env,
    timeoutMs,
    killGraceMs = DEFAULT_KILL_GRACE_MS,
    stdio = 'inherit',
    platform = process.platform,
    spawnProcess = spawn,
    killTree = killChildProcessTree,
    setTimer = setTimeout,
    clearTimer = clearTimeout
  } = {}
) {
  return new Promise((resolveRun, rejectRun) => {
    const hasTimeout = Number.isFinite(timeoutMs) && timeoutMs > 0
    const child = spawnProcess(process.execPath, args, {
      cwd,
      env,
      stdio,
      windowsHide: true,
      detached: hasTimeout && platform !== 'win32'
    })
    let settled = false
    let timedOut = false
    let timer = null

    const clearPendingTimer = () => {
      if (timer !== null) {
        clearTimer(timer)
        timer = null
      }
    }

    child.once('error', (error) => {
      if (settled || timedOut) return
      settled = true
      clearPendingTimer()
      rejectRun(error)
    })

    child.once('exit', (code, signal) => {
      if (settled || timedOut) return
      settled = true
      clearPendingTimer()
      if (code === 0) {
        resolveRun()
        return
      }
      rejectRun(new Error(`${args[0]} failed: exit=${code}, signal=${signal}`))
    })

    if (hasTimeout) {
      timer = setTimer(() => {
        timer = null
        if (settled || timedOut || isChildExited(child)) return
        timedOut = true
        const pid = child.pid ?? null
        const exitPromise = waitForChildExit(child, killGraceMs)
        Promise.all([
          killTree(pid, child, { platform, taskkillTimeoutMs: killGraceMs }),
          exitPromise
        ]).then(
          ([killResult, exited]) => {
            if (settled) return
            settled = true
            const seconds = Math.round(timeoutMs / 1000)
            const treeKilled = Boolean(killResult?.killed)
            const killMethod = killResult?.method ?? 'none'
            rejectRun(
              new RecoveryPackTimeoutError(
                `${args[0]} timed out after ${seconds}s (${timeoutMs}ms) (pid=${pid ?? 'unknown'}, kill=${killMethod}:${treeKilled}, exited=${exited})`,
                { timeoutMs, pid, treeKilled, exited, killMethod }
              )
            )
          },
          (killError) => {
            if (settled) return
            settled = true
            rejectRun(
              new RecoveryPackTimeoutError(
                `${args[0]} timed out after ${Math.round(timeoutMs / 1000)}s (${timeoutMs}ms) and tree kill threw: ${killError?.message ?? String(killError)}`,
                { timeoutMs, pid, treeKilled: false, exited: isChildExited(child) }
              )
            )
          }
        )
      }, timeoutMs)
    }
  })
}

/** Build a separate CDP-enabled directory; never repack the installer under test. */
export async function runWindowsRecoveryTestBuild({
  repoRoot,
  productionExecutable,
  testDirectory,
  viteCli,
  builderCli,
  env,
  run,
  readIdentity = identity,
  readFlags = (path) => readPackagedBuildFlags(path, 'win32'),
  packTimeoutMs = DEFAULT_PACK_TIMEOUT_MS,
  packMaxAttempts = PACK_MAX_ATTEMPTS,
  preparePackDirectory = null,
  logWarn = (message) => console.warn(message)
}) {
  if (!Number.isFinite(packTimeoutMs) || packTimeoutMs <= 0) {
    throw new Error(`packTimeoutMs must be a positive number (got ${packTimeoutMs}).`)
  }
  if (!Number.isInteger(packMaxAttempts) || packMaxAttempts < 1) {
    throw new Error(`packMaxAttempts must be a positive integer (got ${packMaxAttempts}).`)
  }
  const production = resolve(productionExecutable)
  const output = resolve(testDirectory)
  const productionDirectory = dirname(production)
  assertOutsideProduction(productionDirectory, output)
  const desktop = join(repoRoot, 'apps', 'desktop')
  const check = join(repoRoot, 'scripts', 'check-packaged-app.mjs')
  const original = readIdentity(production)
  await run([check, '--app', production], { cwd: repoRoot, env })
  if (readFlags(production)?.packagedTestHooks !== false) {
    throw new Error('The installer under test must be a production build.')
  }
  try {
    const buildEnv = {
      ...env,
      VIDEORC_PACKAGED_TEST_HOOKS: '1',
      CSC_IDENTITY_AUTO_DISCOVERY: 'false'
    }
    await run([viteCli, 'build'], { cwd: desktop, env: buildEnv })
    let packedOutput = null
    let packAttempts = 0
    for (let attempt = 1; attempt <= packMaxAttempts; attempt++) {
      packAttempts = attempt
      const attemptOutput = resolve(join(output, `attempt-${attempt}`))
      assertOutsideProduction(productionDirectory, attemptOutput)
      if (preparePackDirectory) {
        await preparePackDirectory(attemptOutput, attempt)
      }
      try {
        await run(
          [
            builderCli,
            '--win',
            'dir',
            '--publish',
            'never',
            '--config',
            'electron-builder.yml',
            `--config.directories.output=${attemptOutput}`
          ],
          { cwd: desktop, env: buildEnv, timeoutMs: packTimeoutMs }
        )
        packedOutput = attemptOutput
        break
      } catch (error) {
        if (!isRecoveryPackTimeoutError(error)) {
          throw error
        }
        if (error.exited === false) {
          throw new RecoveryPackTimeoutError(
            `Recovery test package packing timed out on attempt ${attempt}/${packMaxAttempts} and the hung process did not exit after kill (${error.message}); aborting without retrying.`,
            {
              timeoutMs: error.timeoutMs ?? packTimeoutMs,
              pid: error.pid ?? null,
              treeKilled: error.treeKilled ?? null,
              exited: false,
              killMethod: error.killMethod ?? null
            }
          )
        }
        if (attempt >= packMaxAttempts) {
          throw new RecoveryPackTimeoutError(
            `Recovery test package packing timed out on attempt ${attempt}/${packMaxAttempts} after ${Math.round(packTimeoutMs / 1000)}s per attempt (${error.message}); aborting without further retries.`,
            {
              timeoutMs: error.timeoutMs ?? packTimeoutMs,
              pid: error.pid ?? null,
              treeKilled: error.treeKilled ?? null,
              exited: error.exited ?? null,
              killMethod: error.killMethod ?? null
            }
          )
        }
        logWarn(
          `::warning::Recovery test package packing timed out on attempt ${attempt}/${packMaxAttempts} (${error.message}); retrying once in a fresh output folder.`
        )
      }
    }
    const testExecutable = join(packedOutput, 'win-unpacked', 'Videorc.exe')
    await run([check, '--app', testExecutable, '--allow-test-hooks'], { cwd: repoRoot, env })
    if (readFlags(testExecutable)?.packagedTestHooks !== true) {
      throw new Error('Recovery smoke requires a separate packaged test build with CDP enabled.')
    }
    const testIdentity = readIdentity(testExecutable)
    await run([join(repoRoot, 'scripts', 'smoke-windows-main-window-recovery.mjs')], {
      cwd: repoRoot,
      env: { ...env, VIDEORC_PERF_APP_EXECUTABLE: testExecutable }
    })
    return {
      production: original,
      test: testIdentity,
      evidenceKind: 'packaged-test-build',
      packAttempts
    }
  } finally {
    if (JSON.stringify(readIdentity(production)) !== JSON.stringify(original)) {
      throw new Error('The production package changed during recovery testing.')
    }
  }
}
