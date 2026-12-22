// Windows main-window recovery smoke (plan 082).
//
// A 0.9.124 user saw the main window as a title bar over an empty client
// area. Crashing the renderer of that build reproduced the picture: the window
// stayed empty for ever and nothing was logged. This smoke launches the
// packaged app and proves, against the real window:
//
//   1. a normal launch mounts the UI on the opaque solid palette;
//   2. a crashed renderer is reloaded and the UI comes back, with log lines;
//   3. under VIDEORC_GLASS=clear (the plan 091 A/B, one release) the Mica
//      paint check reports painted, software rendering starts on the solid
//      window, never Mica, and a blank paint verdict drops Mica to solid and
//      the next launch stays solid.
//
// It reads the renderer over CDP and photographs the real desktop as evidence.
import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { performanceAppSpawnSpec } from './lib/app-launcher.mjs'
import { readPackagedBuildFlags } from './lib/packaged-app-hardening.mjs'
import {
  countCrashDumpFiles,
  crashMainRenderer,
  parseWindowsChildProcesses,
  selectMainRendererProcess,
  shouldForcePidFallback,
  windowsChildProcessesScript
} from './lib/main-window-recovery-crash.mjs'
import {
  evaluateBlankFallback,
  evaluateClearGlassLaunch,
  evaluateCrashRecovery,
  evaluateDefaultLaunch,
  evaluateRememberedFallback,
  evaluateSoftwareRenderingLaunch
} from './lib/main-window-recovery-gates.mjs'

if (process.platform !== 'win32') {
  throw new Error('The main-window recovery smoke must run on Windows.')
}
const spawnSpec = performanceAppSpawnSpec()
if (!spawnSpec) {
  throw new Error('Set VIDEORC_PERF_APP_EXECUTABLE to the packaged Videorc.exe.')
}
if (readPackagedBuildFlags(spawnSpec.command)?.packagedTestHooks !== true) {
  throw new Error(
    'The recovery probe needs a CDP-enabled test package. Run pnpm smoke:windows-main-window-recovery to build one separately.'
  )
}
const outputDirectory = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
    join(tmpdir(), `videorc-windows-main-window-recovery-${Date.now()}`)
)
mkdirSync(outputDirectory, { recursive: true })

const MOUNT_DEADLINE_MS = 90_000
const PAINT_CHECK_DEADLINE_MS = 45_000
const RECOVERY_DEADLINE_MS = 45_000
const POLL_MS = 500

const delay = (ms) => new Promise((done) => setTimeout(done, ms))

async function waitFor(read, deadlineMs) {
  const deadline = Date.now() + deadlineMs
  let last
  for (;;) {
    try {
      last = await read()
      if (last) return last
    } catch {
      // Not ready yet.
    }
    if (Date.now() >= deadline) return null
    await delay(POLL_MS)
  }
}

function freePort() {
  return new Promise((done, fail) => {
    const server = createServer()
    server.once('error', fail)
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => done(port))
    })
  })
}

function screenshot(file) {
  const result = spawnSync(
    'pwsh',
    [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `Add-Type -AssemblyName System.Windows.Forms, System.Drawing
       $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
       $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
       $g = [System.Drawing.Graphics]::FromImage($bmp)
       $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
       $bmp.Save('${file.replaceAll("'", "''")}', [System.Drawing.Imaging.ImageFormat]::Png)`
    ],
    { encoding: 'utf8' }
  )
  if (result.status !== 0) {
    console.warn(`screenshot failed: ${result.stderr?.trim()}`)
  }
}

async function mainTarget(port) {
  const response = await fetch(`http://127.0.0.1:${port}/json`)
  const targets = await response.json()
  return targets.find((t) => t.type === 'page' && /renderer\/index\.html/.test(t.url)) ?? null
}

function openSession(wsUrl) {
  return new Promise((done, fail) => {
    const socket = new WebSocket(wsUrl)
    const pending = new Map()
    const eventListeners = []
    let nextId = 1
    let closed = false
    const closedWaiters = []
    const markClosed = () => {
      if (closed) return
      closed = true
      for (const entry of pending.values()) {
        clearTimeout(entry.timer)
        entry.reject(new Error('CDP socket closed'))
      }
      pending.clear()
      for (const waiter of closedWaiters) waiter()
      closedWaiters.length = 0
    }
    socket.addEventListener('message', (event) => {
      const message = JSON.parse(event.data)
      if (message.id !== undefined) {
        const entry = pending.get(message.id)
        if (entry) {
          clearTimeout(entry.timer)
          pending.delete(message.id)
          entry.resolve(message)
        }
        return
      }
      for (const listener of eventListeners) {
        try {
          listener(message)
        } catch {
          // Listener errors never tear down the CDP socket.
        }
      }
    })
    socket.addEventListener('error', () => {
      if (socket.readyState === WebSocket.CONNECTING) {
        fail(new Error('CDP socket error'))
        return
      }
      markClosed()
    })
    socket.addEventListener('close', markClosed)
    socket.addEventListener('open', () =>
      done({
        send(method, params = {}, timeoutMs = 10_000) {
          if (closed) {
            return Promise.reject(new Error(`CDP ${method} failed: socket closed`))
          }
          const id = nextId++
          return new Promise((resolveMessage, rejectMessage) => {
            const timer = setTimeout(() => {
              pending.delete(id)
              rejectMessage(new Error(`CDP ${method} timed out after ${timeoutMs}ms`))
            }, timeoutMs)
            pending.set(id, { resolve: resolveMessage, reject: rejectMessage, timer })
            try {
              socket.send(JSON.stringify({ id, method, params }))
            } catch (error) {
              clearTimeout(timer)
              pending.delete(id)
              rejectMessage(error)
            }
          })
        },
        onEvent(listener) {
          eventListeners.push(listener)
        },
        waitClosed(timeoutMs) {
          if (closed) return Promise.resolve(true)
          return new Promise((resolveClosed) => {
            const timer = setTimeout(() => resolveClosed(false), timeoutMs)
            timer.unref?.()
            closedWaiters.push(() => {
              clearTimeout(timer)
              resolveClosed(true)
            })
          })
        },
        close: () => socket.close()
      })
    )
  })
}

function listWindowsChildProcesses(browserPid) {
  const result = spawnSync(
    'pwsh',
    ['-NoProfile', '-NonInteractive', '-Command', windowsChildProcessesScript(browserPid)],
    { encoding: 'utf8', windowsHide: true, timeout: 15_000 }
  )
  if (result.error) {
    throw result.error
  }
  if (result.status !== 0) {
    throw new Error(
      `Win32_Process query failed (exit=${result.status}): ${(result.stderr ?? '').trim()}`
    )
  }
  return parseWindowsChildProcesses(result.stdout)
}

function killExactWindowsProcess(pid) {
  if (!Number.isSafeInteger(pid) || pid <= 0) {
    throw new Error(`Refusing to kill invalid PID: ${pid}`)
  }
  // Force-kill ONLY the exact renderer PID (never /T), bypassing Crashpad/WER.
  const result = spawnSync('taskkill', ['/PID', String(pid), '/F'], {
    encoding: 'utf8',
    windowsHide: true,
    timeout: 15_000
  })
  return {
    ok: result.status === 0 && !result.error,
    status: result.status,
    stdout: (result.stdout ?? '').trim(),
    stderr: (result.stderr ?? '').trim(),
    error: result.error?.message ?? null
  }
}

/** What the main renderer says it mounted, plus main's runtime info. */
async function readPage(port) {
  const target = await mainTarget(port)
  if (!target) return null
  const session = await openSession(target.webSocketDebuggerUrl)
  try {
    const evaluated = await session.send('Runtime.evaluate', {
      returnByValue: true,
      awaitPromise: true,
      expression: `(async () => ({
        mounted: (document.getElementById('root')?.childElementCount ?? 0) > 0,
        runtimeInfo: await window.videorc?.getRuntimeInfo?.().catch(() => null)
      }))()`
    })
    return evaluated.result?.result?.value ?? null
  } finally {
    session.close()
  }
}

/**
 * Crash the main renderer and prove the app observed it.
 *
 * Records the exact main-window renderer PID first, tries CDP Page.crash once
 * with full diagnostic logging, and falls back to killing that exact recorded
 * PID when Page.crash hangs or fails on GitHub's Windows runner.
 */
async function crashRenderer(app) {
  return crashMainRenderer({
    browserPid: app.pid,
    readLog: () => app.log(),
    getMainTarget: () => mainTarget(app.port),
    openSession,
    listChildProcesses: async (browserPid) => listWindowsChildProcesses(browserPid),
    killProcess: async (pid) => killExactWindowsProcess(pid),
    forcePidFallback: shouldForcePidFallback(process.env)
  })
}

async function launch(name, env, userData) {
  const port = await freePort()
  const dir = join(outputDirectory, name)
  mkdirSync(dir, { recursive: true })
  let output = ''
  const child = spawn(spawnSpec.command, spawnSpec.args, {
    cwd: spawnSpec.cwd,
    env: {
      ...process.env,
      ...env,
      VIDEORC_SMOKE_SKIP_FIRST_RUN:
        env.VIDEORC_SMOKE_SKIP_FIRST_RUN ?? process.env.VIDEORC_SMOKE_SKIP_FIRST_RUN ?? '1',
      VIDEORC_APP_DATA_DIR: join(userData, 'app-data'),
      VIDEORC_DISABLE_BACKEND_REAP: '1',
      VIDEORC_USER_DATA_DIR: userData,
      VIDEORC_REMOTE_DEBUG_PORT: String(port)
    },
    stdio: ['ignore', 'pipe', 'pipe']
  })
  child.stdout.on('data', (chunk) => (output += chunk))
  child.stderr.on('data', (chunk) => (output += chunk))
  const exited = new Promise((done) => child.once('exit', done))
  return {
    pid: child.pid,
    dir,
    port,
    log: () => {
      const file = join(userData, 'logs', 'backend.log')
      return existsSync(file) ? readFileSync(file, 'utf8') : ''
    },
    async stop() {
      // Only the process tree this smoke started, with a bounded wait.
      spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'])
      await Promise.race([exited, delay(15_000)])
      writeFileSync(join(dir, 'app-output.log'), output)
      writeFileSync(join(dir, 'backend.log'), this.log())
    }
  }
}

const mounted = (app) => waitFor(async () => (await readPage(app.port))?.mounted, MOUNT_DEADLINE_MS)
const settledGlass = (app) =>
  waitFor(async () => {
    const glass = (await readPage(app.port))?.runtimeInfo?.windowGlass
    return glass && glass.paintCheck !== 'pending' ? glass : null
  }, PAINT_CHECK_DEADLINE_MS)

const failures = []
const report = { outputDirectory, scenarios: {} }
const record = (name, evidence, scenarioFailures) => {
  report.scenarios[name] = { ...evidence, failures: scenarioFailures }
  for (const failure of scenarioFailures) failures.push(`${name}: ${failure}`)
  console.log(`${scenarioFailures.length === 0 ? 'PASS' : 'FAIL'} ${name}`, evidence)
}

let micaOnThisMachine = false
// Mica only exists under the clear-glass A/B since plan 208.
const CLEAR_GLASS = { VIDEORC_GLASS: 'clear' }

// 1 + 2: normal launch, then a renderer crash.
{
  const defaultUserData = join(outputDirectory, 'default-userdata')
  const app = await launch('default', {}, defaultUserData)
  try {
    const isMounted = Boolean(await mounted(app))
    const glass = (await settledGlass(app)) ?? (await readPage(app.port))?.runtimeInfo?.windowGlass
    const osRelease = (await readPage(app.port))?.runtimeInfo?.osRelease
    screenshot(join(app.dir, 'screen-1-launched.png'))
    record(
      'default-launch',
      { mounted: isMounted, glass, osRelease },
      evaluateDefaultLaunch({ mounted: isMounted, glass })
    )

    const crashResult = await crashRenderer(app)
    // Always give remount a chance when the log already proves a crash, even
    // if the crash helper timed out — otherwise a late log line is discarded.
    const recovered = await waitFor(
      async () =>
        /Reloading the main window/.test(app.log()) && (await readPage(app.port))?.mounted,
      RECOVERY_DEADLINE_MS
    )
    screenshot(join(app.dir, 'screen-2-after-renderer-crash.png'))
    const remounted = Boolean(recovered)
    let recoveredRendererPid = null
    if (remounted && app.pid) {
      try {
        recoveredRendererPid =
          selectMainRendererProcess(listWindowsChildProcesses(app.pid), app.pid).process?.pid ??
          null
      } catch {
        // Diagnostic-only; recovery gate relies on remount + backend.log.
      }
    }
    const crashDumps = countCrashDumpFiles(join(defaultUserData, 'Crashpad'))
    const log = app.log()
    const crashed = crashResult.crashed || /Renderer process gone \(/.test(log)
    record(
      'crash-recovery',
      {
        crashed,
        remounted,
        method: crashResult.method,
        rendererPid: crashResult.rendererPid,
        recoveredRendererPid,
        pidExited: crashResult.pidExited,
        crashDumpCount: crashDumps.count,
        crashDumpFiles: crashDumps.files,
        crashDiagnostics: crashResult.diagnostics
      },
      evaluateCrashRecovery({
        crashed,
        remounted,
        log
      })
    )
  } finally {
    await app.stop()
  }
}

// 3a: the clear-glass A/B gets Mica on Windows 11, and its paint check passes.
{
  const app = await launch('clear-glass', CLEAR_GLASS, join(outputDirectory, 'clear-userdata'))
  try {
    const isMounted = Boolean(await mounted(app))
    const glass = (await settledGlass(app)) ?? (await readPage(app.port))?.runtimeInfo?.windowGlass
    const osRelease = (await readPage(app.port))?.runtimeInfo?.osRelease
    micaOnThisMachine = glass?.kind === 'mica'
    screenshot(join(app.dir, 'screen-1-launched.png'))
    record(
      'clear-glass-launch',
      { mounted: isMounted, glass, osRelease },
      evaluateClearGlassLaunch({ mounted: isMounted, glass, osRelease })
    )
  } finally {
    await app.stop()
  }
}

// 3b: software rendering never gets Mica.
{
  const app = await launch(
    'software-rendering',
    { ...CLEAR_GLASS, VIDEORC_DISABLE_GPU: '1' },
    join(outputDirectory, 'software-rendering-userdata')
  )
  try {
    const isMounted = Boolean(await mounted(app))
    const info = (await readPage(app.port))?.runtimeInfo
    screenshot(join(app.dir, 'screen-1-launched.png'))
    const evidence = {
      mounted: isMounted,
      glass: info?.windowGlass,
      osRelease: info?.osRelease,
      softwareRendering: info?.hardwareAccelerationDisabled
    }
    record('software-rendering', evidence, evaluateSoftwareRenderingLaunch(evidence))
  } finally {
    await app.stop()
  }
}

// 3c: a blank verdict drops Mica, and the next launch remembers.
if (micaOnThisMachine) {
  const userData = join(outputDirectory, 'blank-fallback-userdata')
  const stateFile = join(userData, 'window-glass-fallback.json')
  const first = await launch(
    'blank-fallback',
    { ...CLEAR_GLASS, VIDEORC_SMOKE_FORCE_BLANK_PAINT_CHECK: '1' },
    userData
  )
  try {
    await mounted(first)
    const glass = await settledGlass(first)
    const isMounted = Boolean((await readPage(first.port))?.mounted)
    screenshot(join(first.dir, 'screen-1-after-fallback.png'))
    const evidence = { mounted: isMounted, glass, stateFileExists: existsSync(stateFile) }
    record('blank-fallback', evidence, evaluateBlankFallback({ ...evidence, log: first.log() }))
  } finally {
    await first.stop()
  }

  const second = await launch('remembered-fallback', CLEAR_GLASS, userData)
  try {
    const isMounted = Boolean(await mounted(second))
    const glass = (await readPage(second.port))?.runtimeInfo?.windowGlass
    screenshot(join(second.dir, 'screen-1-launched.png'))
    const evidence = { mounted: isMounted, glass }
    record('remembered-fallback', evidence, evaluateRememberedFallback(evidence))
  } finally {
    await second.stop()
  }
} else {
  console.log('SKIP blank-fallback: this machine does not get the Mica window.')
  report.scenarios['blank-fallback'] = { skipped: 'no Mica on this machine' }
}

report.failures = failures
writeFileSync(join(outputDirectory, 'report.json'), JSON.stringify(report, null, 2))
if (failures.length > 0) {
  console.error(`Main-window recovery smoke failed:\n- ${failures.join('\n- ')}`)
  process.exit(1)
}
console.log(`Main-window recovery smoke passed. Evidence: ${outputDirectory}`)
