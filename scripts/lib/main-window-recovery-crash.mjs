// Deterministic renderer crash & PID-kill fallback for
// smoke-windows-main-window-recovery.mjs (plan 082).
//
// Timing evidence from failing GitHub Windows runs (50991474292 attempt 1 and
// 51009332452 attempt 1) shows the renderer stopped answering CDP after the
// first Page.crash (subsequent Page.enable calls hit the 10 s timeout) yet
// Electron never observed the OS process exit ("Renderer process gone" was
// never logged). Because Page.crash raises an in-process STATUS_BREAKPOINT,
// this is likely a Windows exception-handling / dump-capture stall leaving the
// faulting renderer process suspended instead of terminated.
//
// This helper:
//   1. Records the exact main-window renderer PID (direct child of the
//      launched browser PID with --type=renderer and --videorc-renderer-role=main)
//      before sending Page.crash.
//   2. Attempts CDP Page.crash once while logging every CDP answer, error,
//      timeout, and targetCrashed event (never swallowing replies), unless the
//      test-only forcePidFallback switch is explicitly enabled.
//   3. If backend.log does not record "Renderer process gone (" promptly,
//      falls back to force-terminating that exact pre-recorded renderer PID
//      (never a newly reloaded replacement, never a process tree), waits for
//      proof that the recorded PID actually exited, and waits for backend.log
//      to record "Renderer process gone (". Emits a ::warning:: annotation when
//      the fallback kill is used so unplanned occurrences remain visible.
//   4. Returns crashed: false whenever the renderer was not proven dead and
//      logged, so the recovery gate fails honestly.

import { existsSync, readdirSync } from 'node:fs'
import { join } from 'node:path'

const RENDERER_GONE_RE = /Renderer process gone \(/
const TYPE_FLAG_RE = /(?:^|[\s"])--type=([a-z0-9_-]+)(?:[\s"]|$)/i
const ROLE_FLAG_RE = /(?:^|[\s"])--videorc-renderer-role=([a-z0-9_-]+)(?:[\s"]|$)/i

export const FORCE_PID_FALLBACK_ENV = 'VIDEORC_SMOKE_RECOVERY_FORCE_PID_FALLBACK'

const DEFAULT_CDP_ENABLE_TIMEOUT_MS = 5_000
const DEFAULT_PAGE_CRASH_WAIT_MS = 6_000
const DEFAULT_PID_EXIT_WAIT_MS = 8_000
const DEFAULT_LOG_AFTER_KILL_WAIT_MS = 8_000
const DEFAULT_POLL_MS = 200

function isPositiveSafeInteger(value) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0
}

function formatCdpReply(reply) {
  if (!reply || typeof reply !== 'object') return 'empty'
  if (reply.error) {
    const code = reply.error.code ?? 'unknown'
    const message = reply.error.message ?? JSON.stringify(reply.error)
    return `cdp-error(${code}): ${message}`
  }
  return 'ok'
}

function errorText(error) {
  if (error instanceof Error) return error.message
  return String(error)
}

function extractFlagValue(commandLine, regex) {
  if (typeof commandLine !== 'string' || !commandLine) return null
  const match = regex.exec(commandLine)
  return match ? match[1].toLowerCase() : null
}

/**
 * Test-only switch to skip CDP Page.crash and exercise the exact-PID kill
 * fallback on Windows. Strictly off by default; requires exact `'1'`.
 */
export function shouldForcePidFallback(env = process.env) {
  return env?.[FORCE_PID_FALLBACK_ENV] === '1'
}

/**
 * Count Crashpad `.dmp` files under `<userData>/Crashpad` (basenames only).
 * Used as report evidence since `*-userdata/` is not uploaded as an artifact.
 */
export function countCrashDumpFiles(crashpadDir) {
  if (!crashpadDir || !existsSync(crashpadDir)) {
    return { count: 0, files: [] }
  }
  const files = []
  const stack = [crashpadDir]
  while (stack.length > 0) {
    const dir = stack.pop()
    let entries
    try {
      entries = readdirSync(dir, { withFileTypes: true })
    } catch {
      continue
    }
    for (const entry of entries) {
      const fullPath = join(dir, entry.name)
      if (entry.isDirectory()) {
        stack.push(fullPath)
      } else if (entry.isFile() && entry.name.toLowerCase().endsWith('.dmp')) {
        files.push(entry.name)
      }
    }
  }
  files.sort()
  return { count: files.length, files }
}

/**
 * PowerShell script that lists direct Win32_Process children of one browser
 * PID with integer timestamps so the caller can match exact process identity.
 *
 * Uses `$ErrorActionPreference = 'Stop'` so a non-terminating Get-CimInstance
 * error exits non-zero instead of printing `[]` and reading as "process gone".
 */
export function windowsChildProcessesScript(browserPid) {
  if (!isPositiveSafeInteger(browserPid)) {
    throw new Error(`Invalid browser PID: ${browserPid}`)
  }
  return [
    "$ErrorActionPreference = 'Stop'",
    `$rows = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = ${browserPid}" | ForEach-Object {`,
    '  [PSCustomObject]@{',
    '    pid = [int]$_.ProcessId',
    '    ppid = [int]$_.ParentProcessId',
    '    name = [string]$_.Name',
    '    createdAtMs = if ($_.CreationDate) { ([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds() } else { $null }',
    '    commandLine = [string]$_.CommandLine',
    '  }',
    '})',
    'ConvertTo-Json -InputObject $rows -Compress'
  ].join('\n')
}

/** Parse JSON emitted by `windowsChildProcessesScript`. */
export function parseWindowsChildProcesses(stdout) {
  const trimmed = typeof stdout === 'string' ? stdout.trim() : ''
  if (!trimmed || trimmed === 'null') return []
  const parsed = JSON.parse(trimmed)
  const rawList = Array.isArray(parsed) ? parsed : [parsed]
  const rows = []
  for (const item of rawList) {
    if (!item || typeof item !== 'object') continue
    const pid = Number(item.pid ?? item.ProcessId)
    const ppid = Number(item.ppid ?? item.ParentProcessId)
    if (!isPositiveSafeInteger(pid) || !Number.isSafeInteger(ppid) || ppid < 0) continue
    const rawCreated = item.createdAtMs
    const createdAtMs =
      typeof rawCreated === 'number' && Number.isFinite(rawCreated) ? rawCreated : null
    rows.push({
      pid,
      ppid,
      name: typeof (item.name ?? item.Name) === 'string' ? (item.name ?? item.Name) : '',
      createdAtMs,
      commandLine:
        typeof (item.commandLine ?? item.CommandLine) === 'string'
          ? (item.commandLine ?? item.CommandLine)
          : ''
    })
  }
  return rows.sort((a, b) => a.pid - b.pid)
}

/** Safe summary of child processes for CI logs and report.json (no full paths/args). */
export function summarizeChildProcesses(processes, browserPid) {
  return (processes ?? [])
    .filter((row) => row && row.ppid === browserPid && isPositiveSafeInteger(row.pid))
    .map((row) => ({
      pid: row.pid,
      name: row.name ?? '',
      type: extractFlagValue(row.commandLine, TYPE_FLAG_RE),
      role: extractFlagValue(row.commandLine, ROLE_FLAG_RE),
      createdAtMs:
        typeof row.createdAtMs === 'number' && Number.isFinite(row.createdAtMs)
          ? row.createdAtMs
          : null
    }))
}

/**
 * Identify the exact main-window renderer among direct children of `browserPid`.
 *
 * Requires an unambiguous `--type=renderer --videorc-renderer-role=main`
 * process. Never matches an untagged renderer (which could be a spare
 * renderer) and refuses to guess when multiple candidates exist.
 */
export function selectMainRendererProcess(processes, browserPid) {
  if (!isPositiveSafeInteger(browserPid)) {
    return {
      process: null,
      matchedBy: null,
      rendererCount: 0,
      error: `invalid browser PID (${browserPid})`
    }
  }
  const children = (processes ?? []).filter(
    (row) =>
      row && row.ppid === browserPid && isPositiveSafeInteger(row.pid) && row.pid !== browserPid
  )
  const renderers = children.filter(
    (row) => extractFlagValue(row.commandLine, TYPE_FLAG_RE) === 'renderer'
  )
  const mainRoleRenderers = renderers.filter(
    (row) => extractFlagValue(row.commandLine, ROLE_FLAG_RE) === 'main'
  )
  if (mainRoleRenderers.length === 1) {
    return {
      process: mainRoleRenderers[0],
      matchedBy: 'role-flag',
      rendererCount: renderers.length,
      error: null
    }
  }
  if (mainRoleRenderers.length > 1) {
    return {
      process: null,
      matchedBy: null,
      rendererCount: renderers.length,
      error: `multiple main-role renderers found (${mainRoleRenderers.map((r) => r.pid).join(', ')})`
    }
  }
  return {
    process: null,
    matchedBy: null,
    rendererCount: renderers.length,
    error:
      renderers.length === 0
        ? `no --type=renderer child found under browser pid=${browserPid}`
        : `no --videorc-renderer-role=main renderer found among ${renderers.length} renderer child(ren) (${renderers.map((r) => r.pid).join(', ')})`
  }
}

/** Check whether the exact pre-recorded renderer process is still present. */
export function isRecordedProcessPresent(processes, recorded, browserPid) {
  if (!recorded || !isPositiveSafeInteger(recorded.pid)) return false
  return (processes ?? []).some(
    (row) =>
      row &&
      row.pid === recorded.pid &&
      row.ppid === browserPid &&
      (recorded.createdAtMs == null ||
        row.createdAtMs == null ||
        row.createdAtMs === recorded.createdAtMs)
  )
}

async function pollUntil(check, deadlineMs, { pollMs, now, sleep }) {
  const deadline = now() + deadlineMs
  for (;;) {
    const value = await check()
    if (value) return value
    if (now() >= deadline) return null
    await sleep(pollMs)
  }
}

async function waitForRecordedProcessExit(
  recorded,
  browserPid,
  listChildProcesses,
  deadlineMs,
  timing,
  emit
) {
  const startedAt = timing.now()
  let lastQueryError = null
  const exited = await pollUntil(
    async () => {
      try {
        const processes = await listChildProcesses(browserPid)
        lastQueryError = null
        return !isRecordedProcessPresent(processes, recorded, browserPid)
      } catch (error) {
        lastQueryError = errorText(error)
        return false
      }
    },
    deadlineMs,
    timing
  )
  if (lastQueryError && !exited) {
    emit(
      `crashRenderer: process exit check failed while polling pid=${recorded.pid}: ${lastQueryError}`
    )
  }
  return {
    exited: Boolean(exited),
    elapsedMs: timing.now() - startedAt,
    queryError: exited ? null : lastQueryError
  }
}

/**
 * Crash the main renderer and prove the app observed it.
 *
 * Records the exact main renderer PID up front, tries CDP Page.crash once with
 * full diagnostic logging (unless `forcePidFallback` is explicitly true), and
 * if the renderer does not exit and log "Renderer process gone (" promptly,
 * force-terminates that exact recorded PID and verifies both OS process exit
 * and the backend.log crash line.
 */
export async function crashMainRenderer({
  browserPid,
  readLog,
  getMainTarget,
  openSession,
  listChildProcesses,
  killProcess,
  forcePidFallback = false,
  log = (message) => console.log(message),
  now = () => Date.now(),
  sleep = (ms) => new Promise((done) => setTimeout(done, ms)),
  cdpEnableTimeoutMs = DEFAULT_CDP_ENABLE_TIMEOUT_MS,
  pageCrashWaitMs = DEFAULT_PAGE_CRASH_WAIT_MS,
  pidExitWaitMs = DEFAULT_PID_EXIT_WAIT_MS,
  logAfterKillWaitMs = DEFAULT_LOG_AFTER_KILL_WAIT_MS,
  pollMs = DEFAULT_POLL_MS
}) {
  const timing = { now, sleep, pollMs }
  const startedAt = now()
  const sawCrash = () => RENDERER_GONE_RE.test(readLog() ?? '')
  const messages = []
  const emit = (message) => {
    messages.push(message)
    log(message)
  }

  const diagnostics = {
    browserPid,
    forcePidFallback: Boolean(forcePidFallback),
    recordedRenderer: null,
    selectionError: null,
    initialChildren: [],
    cdp: {
      targetFound: false,
      inspectorEnable: 'skipped',
      pageEnable: 'skipped',
      pageCrash: forcePidFallback ? 'skipped (forced pid fallback)' : 'skipped',
      targetCrashedEvent: false,
      socketClosed: false,
      waitedMs: 0,
      error: null
    },
    fallback: null,
    messages
  }

  if (sawCrash()) {
    emit(
      'crashRenderer: backend.log already contains "Renderer process gone (" before crash attempt'
    )
    return {
      crashed: true,
      method: 'already-crashed',
      rendererPid: null,
      pidExited: null,
      sawCrashLog: true,
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  // Step 1: Snapshot the child process tree and record the exact main renderer PID.
  let recordedRenderer = null
  try {
    const initialProcesses = await listChildProcesses(browserPid)
    diagnostics.initialChildren = summarizeChildProcesses(initialProcesses, browserPid)
    const selection = selectMainRendererProcess(initialProcesses, browserPid)
    if (selection.process) {
      recordedRenderer = selection.process
      diagnostics.recordedRenderer = {
        pid: recordedRenderer.pid,
        matchedBy: selection.matchedBy,
        createdAtMs: recordedRenderer.createdAtMs,
        rendererCount: selection.rendererCount
      }
      emit(
        `crashRenderer: recorded main renderer pid=${recordedRenderer.pid} (${selection.matchedBy}, ${selection.rendererCount} renderer child(ren) of browser pid=${browserPid})`
      )
    } else {
      diagnostics.selectionError = selection.error
      emit(
        `crashRenderer: could not record main renderer PID before crash: ${selection.error}; children=${JSON.stringify(diagnostics.initialChildren)}`
      )
    }
  } catch (error) {
    diagnostics.selectionError = `process list failed: ${errorText(error)}`
    emit(`crashRenderer: ${diagnostics.selectionError}`)
  }

  // Step 2: Try CDP Page.crash once and log every reply/error/event (never swallow),
  // unless the test-only forced-fallback switch explicitly skips Page.crash.
  let cdpRefused = false
  if (forcePidFallback) {
    emit(
      `crashRenderer: skipping CDP Page.crash (${FORCE_PID_FALLBACK_ENV}=1); exercising exact-PID fallback`
    )
  } else {
    let session = null
    let closingByCaller = false
    const cdpStartedAt = now()
    try {
      const target = await getMainTarget()
      diagnostics.cdp.targetFound = Boolean(target)
      if (!target) {
        emit('crashRenderer: no main CDP page target found for Page.crash')
      } else {
        session = await openSession(target.webSocketDebuggerUrl)
        if (typeof session.onEvent === 'function') {
          session.onEvent((event) => {
            if (event?.method === 'Inspector.targetCrashed') {
              diagnostics.cdp.targetCrashedEvent = true
            }
          })
        }
        if (typeof session.waitClosed === 'function') {
          void session.waitClosed(pageCrashWaitMs + cdpEnableTimeoutMs + 1_000).then((closed) => {
            if (closed && !closingByCaller) {
              diagnostics.cdp.socketClosed = true
            }
          })
        }

        try {
          const inspectorReply = await session.send('Inspector.enable', {}, cdpEnableTimeoutMs)
          diagnostics.cdp.inspectorEnable = formatCdpReply(inspectorReply)
        } catch (error) {
          diagnostics.cdp.inspectorEnable = `error: ${errorText(error)}`
        }

        try {
          const pageEnableReply = await session.send('Page.enable', {}, cdpEnableTimeoutMs)
          diagnostics.cdp.pageEnable = formatCdpReply(pageEnableReply)
        } catch (error) {
          diagnostics.cdp.pageEnable = `error: ${errorText(error)}`
        }

        diagnostics.cdp.pageCrash = 'pending'
        const crashReplyPromise = session.send('Page.crash', {}, pageCrashWaitMs + 2_000)
        crashReplyPromise.then(
          (reply) => {
            diagnostics.cdp.pageCrash = formatCdpReply(reply)
            if (reply?.error) {
              cdpRefused = true
            }
          },
          (error) => {
            if (closingByCaller) {
              if (diagnostics.cdp.pageCrash === 'pending') {
                diagnostics.cdp.pageCrash = 'no-reply'
              }
            } else {
              diagnostics.cdp.pageCrash = `error: ${errorText(error)}`
            }
          }
        )

        await pollUntil(
          async () => {
            if (sawCrash()) return 'logged'
            if (cdpRefused) return 'cdp-refused'
            return null
          },
          pageCrashWaitMs,
          timing
        )
      }
    } catch (error) {
      diagnostics.cdp.error = errorText(error)
      emit(`crashRenderer: CDP Page.crash threw: ${diagnostics.cdp.error}`)
    } finally {
      closingByCaller = true
      if (diagnostics.cdp.pageCrash === 'pending') {
        diagnostics.cdp.pageCrash = 'no-reply'
      }
      try {
        session?.close()
      } catch {
        // Session already closed.
      }
      diagnostics.cdp.waitedMs = now() - cdpStartedAt
    }

    emit(
      `crashRenderer: CDP attempt finished in ${diagnostics.cdp.waitedMs}ms (target=${diagnostics.cdp.targetFound}, inspectorEnable=${diagnostics.cdp.inspectorEnable}, pageEnable=${diagnostics.cdp.pageEnable}, pageCrash=${diagnostics.cdp.pageCrash}, targetCrashed=${diagnostics.cdp.targetCrashedEvent}, socketClosed=${diagnostics.cdp.socketClosed}, sawCrashLog=${sawCrash()})`
    )

    if (sawCrash()) {
      let pidExited = null
      if (recordedRenderer) {
        const exitCheck = await waitForRecordedProcessExit(
          recordedRenderer,
          browserPid,
          listChildProcesses,
          pidExitWaitMs,
          timing,
          emit
        )
        pidExited = exitCheck.exited
      }
      return {
        crashed: true,
        method: 'cdp-page-crash',
        rendererPid: recordedRenderer?.pid ?? null,
        pidExited,
        sawCrashLog: true,
        elapsedMs: now() - startedAt,
        diagnostics
      }
    }
  }

  // Step 3: Fallback to killing the exact pre-recorded main-window renderer PID.
  diagnostics.fallback = {
    triggered: true,
    reason: forcePidFallback
      ? 'forced-pid-fallback'
      : cdpRefused
        ? 'page-crash-cdp-error'
        : diagnostics.cdp.targetFound
          ? 'page-crash-did-not-terminate-renderer'
          : 'no-main-cdp-target',
    pid: recordedRenderer?.pid ?? null,
    aliveBeforeKill: null,
    killResult: null,
    pidExited: null,
    pidExitMs: null
  }

  if (!recordedRenderer) {
    try {
      const freshProcesses = await listChildProcesses(browserPid)
      const retrySelection = selectMainRendererProcess(freshProcesses, browserPid)
      if (retrySelection.process) {
        recordedRenderer = retrySelection.process
        diagnostics.recordedRenderer = {
          pid: recordedRenderer.pid,
          matchedBy: retrySelection.matchedBy,
          createdAtMs: recordedRenderer.createdAtMs,
          rendererCount: retrySelection.rendererCount
        }
        diagnostics.fallback.pid = recordedRenderer.pid
        emit(
          `crashRenderer: identified main renderer pid=${recordedRenderer.pid} on retry (${retrySelection.matchedBy})`
        )
      } else {
        diagnostics.selectionError = retrySelection.error
      }
    } catch (error) {
      diagnostics.selectionError = `retry process list failed: ${errorText(error)}`
    }
  }

  if (!recordedRenderer) {
    emit(
      `crashRenderer: cannot fall back to PID kill — no unambiguous main renderer PID (${diagnostics.selectionError ?? 'unknown'})`
    )
    return {
      crashed: false,
      method: 'failed',
      rendererPid: null,
      pidExited: false,
      sawCrashLog: sawCrash(),
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  if (sawCrash()) {
    return {
      crashed: true,
      method: 'cdp-page-crash',
      rendererPid: recordedRenderer.pid,
      pidExited: null,
      sawCrashLog: true,
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  // Verify the exact recorded renderer PID is still alive before killing it,
  // so a late Page.crash exit + fast reload can never kill a replacement or
  // reused PID.
  let aliveBeforeKill = null
  try {
    const currentProcesses = await listChildProcesses(browserPid)
    aliveBeforeKill = isRecordedProcessPresent(currentProcesses, recordedRenderer, browserPid)
    diagnostics.fallback.aliveBeforeKill = aliveBeforeKill
  } catch (error) {
    emit(
      `crashRenderer: could not confirm liveness of pid=${recordedRenderer.pid} before fallback kill: ${errorText(error)}`
    )
    return {
      crashed: false,
      method: 'failed',
      rendererPid: recordedRenderer.pid,
      pidExited: false,
      sawCrashLog: sawCrash(),
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  if (!aliveBeforeKill) {
    diagnostics.fallback.pidExited = true
    emit(
      `crashRenderer: recorded renderer pid=${recordedRenderer.pid} already exited before fallback kill; waiting for backend.log`
    )
    const loggedLate = Boolean(
      await pollUntil(async () => (sawCrash() ? true : null), logAfterKillWaitMs, timing)
    )
    return {
      crashed: loggedLate,
      method: loggedLate ? 'cdp-page-crash' : 'failed',
      rendererPid: recordedRenderer.pid,
      pidExited: true,
      sawCrashLog: loggedLate,
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  if (sawCrash()) {
    return {
      crashed: true,
      method: 'cdp-page-crash',
      rendererPid: recordedRenderer.pid,
      pidExited: null,
      sawCrashLog: true,
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  emit(
    forcePidFallback
      ? `crashRenderer: force-killing exact renderer pid=${recordedRenderer.pid} (${FORCE_PID_FALLBACK_ENV}=1)`
      : `crashRenderer: Page.crash did not terminate renderer pid=${recordedRenderer.pid}; force-killing exact renderer PID`
  )
  let killResult
  try {
    killResult = await killProcess(recordedRenderer.pid)
  } catch (error) {
    killResult = { ok: false, status: null, stdout: '', stderr: '', error: errorText(error) }
  }
  diagnostics.fallback.killResult = killResult
  emit(
    `crashRenderer: kill pid=${recordedRenderer.pid} result ok=${killResult.ok} status=${killResult.status ?? 'null'} stdout=${JSON.stringify(killResult.stdout ?? '')} stderr=${JSON.stringify(killResult.stderr ?? '')}${killResult.error ? ` error=${killResult.error}` : ''}`
  )

  const exitCheck = await waitForRecordedProcessExit(
    recordedRenderer,
    browserPid,
    listChildProcesses,
    pidExitWaitMs,
    timing,
    emit
  )
  diagnostics.fallback.pidExited = exitCheck.exited
  diagnostics.fallback.pidExitMs = exitCheck.elapsedMs
  if (!exitCheck.exited) {
    emit(
      `crashRenderer: renderer pid=${recordedRenderer.pid} was not confirmed dead within ${pidExitWaitMs}ms after kill`
    )
    return {
      crashed: false,
      method: 'failed',
      rendererPid: recordedRenderer.pid,
      pidExited: false,
      sawCrashLog: sawCrash(),
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  emit(
    `crashRenderer: confirmed renderer pid=${recordedRenderer.pid} exited in ${exitCheck.elapsedMs}ms; waiting for "Renderer process gone (" in backend.log`
  )
  const loggedAfterKill = Boolean(
    await pollUntil(async () => (sawCrash() ? true : null), logAfterKillWaitMs, timing)
  )
  if (!loggedAfterKill) {
    emit(
      `crashRenderer: renderer pid=${recordedRenderer.pid} exited, but backend.log never recorded "Renderer process gone (" within ${logAfterKillWaitMs}ms`
    )
    return {
      crashed: false,
      method: 'failed',
      rendererPid: recordedRenderer.pid,
      pidExited: true,
      sawCrashLog: false,
      elapsedMs: now() - startedAt,
      diagnostics
    }
  }

  const method = killResult.ok ? 'pid-kill-fallback' : 'renderer-exited-before-kill'
  if (method === 'pid-kill-fallback') {
    emit(
      forcePidFallback
        ? `::warning::Main-window recovery smoke used exact-PID fallback kill on pid=${recordedRenderer.pid} (forced via ${FORCE_PID_FALLBACK_ENV}=1).`
        : `::warning::Main-window recovery smoke fell back to killing exact renderer pid=${recordedRenderer.pid} because CDP Page.crash did not terminate the renderer.`
    )
  } else {
    emit(
      `crashRenderer: taskkill did not terminate pid=${recordedRenderer.pid} (ok=false), so the renderer exited on its own just before kill`
    )
  }

  emit(
    `crashRenderer: backend.log confirmed "Renderer process gone (" for pid=${recordedRenderer.pid} (method=${method})`
  )
  return {
    crashed: true,
    method,
    rendererPid: recordedRenderer.pid,
    pidExited: true,
    sawCrashLog: true,
    elapsedMs: now() - startedAt,
    diagnostics
  }
}
