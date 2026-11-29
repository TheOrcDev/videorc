// F-014 gate: a dead backend must never leave the app a zombie that reports
// Ready. Kills the backend mid-run and asserts the session state (the status
// bar's, plan 235 D1) flips to "Videorc is reconnecting…", the supervisor
// restarts the process, and the state heals
// back to Ready with a working socket.
//
// Live-feedback batch 3 (B1): the crash must also leave durable evidence —
// userData/backend-crashes.json gains a record naming the signal with the
// dying generation's stderr tail, and userData/logs/backend.log exists — so a
// support bundle exported AFTER the restart can still explain the crash.
//
// Run: pnpm smoke:backend-resilience (VIDEORC_APP=gpui for the GPUI app)
//
// On the GPUI app (C8) the same gate runs without `eval-js`: the session's
// words come from `studio-state.sessionStatus` (the status bar draws the
// same `session_status`), and the exported crash evidence from the
// `runtime-info` command, which answers the support bundle's `runtimeInfo`.
// The crash file and backend.log are the same files at the same paths.

import { existsSync, mkdtempSync, readFileSync, statSync } from 'node:fs'
import { request as httpRequest } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { launchDevApp, smokeAppIsGpui, stopProcess } from './lib/app-launcher.mjs'
import { crashRecordShowsHarnessKill } from './lib/backend-crash-record.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 120000)
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const gpuiApp = smokeAppIsGpui()

// Pin the Electron userData dir so the crash evidence can be read back here.
const userDataDir = mkdtempSync(join(tmpdir(), 'videorc-smoke-resilience-user-data-'))
const crashLogPath = join(userDataDir, 'backend-crashes.json')
const backendLogPath = join(userDataDir, 'logs', 'backend.log')

const launched = await launchDevApp({
  requiredMarkers: ['backend-ready', 'preview-motion-ready'],
  timeoutMs,
  env: {
    VIDEORC_SMOKE_PRINT_BACKEND_READY: '1',
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    VIDEORC_SMOKE_PREVIEW_MOTION: '1',
    VIDEORC_USER_DATA_DIR: userDataDir
  }
})

try {
  const smoke = launched.connections['preview-motion-ready']
  const backend = launched.connections['backend-ready']
  if (!backend?.pid) {
    throw new Error('backend-ready marker did not include the backend pid.')
  }

  await smokeCommand(smoke, 'open-tab', { tab: 'studio' })
  await waitForBadge(smoke, 'Ready', 'initial Ready badge')
  console.log(`Backend resilience: initial badge Ready (backend pid ${backend.pid}).`)

  const killedAtMs = Date.now()
  process.kill(backend.pid, 'SIGKILL')
  console.log('Backend resilience: sent SIGKILL to the backend.')

  await waitForBadge(smoke, 'Videorc is reconnecting…', 'reconnecting badge after backend death')
  console.log('Backend resilience: Session badge reports "Videorc is reconnecting…".')

  await waitForBadge(smoke, 'Ready', 'Ready badge after supervisor restart', 60_000)
  console.log('Backend resilience: supervisor restarted, badge healed to Ready.')

  const record = await waitForCrashRecord(backend.pid, killedAtMs)
  console.log(
    `Backend resilience: crash record persisted (generation ${record.generation}, signal ${record.signal}, code ${record.code}, attempt ${record.attempt}, ${record.stderrTail.length} stderr lines).`
  )
  if (!existsSync(backendLogPath) || statSync(backendLogPath).size === 0) {
    throw new Error(`Expected a non-empty backend log at ${backendLogPath}.`)
  }
  const backendLog = readFileSync(backendLogPath, 'utf8')
  if (!backendLog.includes('Recorded backend crash evidence')) {
    throw new Error(`backend.log does not mention the crash record:\n${backendLog.slice(-2000)}`)
  }
  console.log(`Backend resilience: backend.log kept ${backendLog.split('\n').length} lines.`)

  const exported = await exportedCrashes(smoke)
  if (!Array.isArray(exported) || exported[0]?.at !== record.at) {
    throw new Error(
      `runtimeInfo.backendCrashes does not lead with the persisted record: ${JSON.stringify(exported)?.slice(0, 500)}`
    )
  }
  console.log(
    'Backend resilience smoke OK — offline surfaced, supervisor restarted, badge healed to Ready, crash evidence persisted and exported via runtimeInfo.'
  )
} finally {
  await stopProcess(launched.process, { timeoutMs: 15000 })
}

// The supervisor-restarted backend inherits the app's stdio pipes, which keeps
// this script's event loop alive after the assertions pass — exit explicitly
// (same pattern as preview-lifecycle-probe.mjs).
process.exit(0)

async function waitForCrashRecord(killedPid, killedAtMs, budgetMs = 15_000) {
  const deadline = Date.now() + budgetMs
  let last = null
  while (Date.now() < deadline) {
    try {
      const parsed = JSON.parse(readFileSync(crashLogPath, 'utf8'))
      const records = Array.isArray(parsed?.records) ? parsed.records : []
      last = records
      const record = records.find((entry) => entry?.intentional === false)
      if (record) {
        // POSIX names SIGKILL; Windows' TerminateProcess reads code 1 after
        // our kill (backend-crash-record.mjs).
        if (!crashRecordShowsHarnessKill(record, { killedAtMs })) {
          throw new Error(
            `Crash record for the killed backend (pid ${killedPid}) must show the harness kill (SIGKILL, or code 1 on Windows), saw ${JSON.stringify(record)}`
          )
        }
        if (!Array.isArray(record.stderrTail) || record.stderrTail.length === 0) {
          throw new Error(`Crash record carries no stderr tail: ${JSON.stringify(record)}`)
        }
        if (!Number.isInteger(record.attempt) || record.attempt < 1) {
          throw new Error(`Crash record has no restart attempt: ${JSON.stringify(record)}`)
        }
        return record
      }
    } catch (error) {
      if (error?.code !== 'ENOENT' && !(error instanceof SyntaxError)) {
        throw error
      }
      last = `read error: ${error.message}`
    }
    await sleep(300)
  }
  throw new Error(
    `Timed out waiting for a crash record in ${crashLogPath}; last saw ${JSON.stringify(last)}.`
  )
}

/** `runtimeInfo.backendCrashes`, as the support bundle exports it. */
async function exportedCrashes(smoke) {
  if (gpuiApp) {
    const runtimeInfo = await sendSmokeCommand(smoke, 'runtime-info')
    if (runtimeInfo?.app !== 'gpui') {
      throw new Error(`runtime-info did not answer the GPUI app: ${JSON.stringify(runtimeInfo)}`)
    }
    return runtimeInfo.backendCrashes
  }
  const runtimeInfo = await sendSmokeCommand(smoke, 'eval-js', {
    code: 'return await window.videorc.getRuntimeInfo()'
  })
  return runtimeInfo?.result?.backendCrashes
}

/** The session's words as the status bar shows them. */
async function sessionWords(smoke) {
  if (gpuiApp) {
    const state = await sendSmokeCommand(smoke, 'studio-state')
    return state?.sessionStatus ?? null
  }
  // The session's state words carry a dedicated data hook, on the
  // status bar since plan 235 D1 removed the Studio's Ready badge
  // (status-bar-session.tsx). The old probe grepped main divs for a
  // "Status" text prefix — that prefix died with the 0.9.7 session-panel
  // declutter, so the smoke saw null forever.
  const result = await sendSmokeCommand(smoke, 'eval-js', {
    code: `
      const badge = document.querySelector('[data-videorc-session-status]');
      return badge ? badge.textContent.trim() : null;
    `
  })
  return result?.result ?? null
}

async function waitForBadge(smoke, expected, label, budgetMs = 30_000) {
  const deadline = Date.now() + budgetMs
  let last = null
  while (Date.now() < deadline) {
    try {
      last = await sessionWords(smoke)
      if (last === expected) {
        return
      }
    } catch (error) {
      last = `command error: ${error.message}`
    }
    await sleep(400)
  }
  throw new Error(`Timed out waiting for ${label}: expected "${expected}", last saw "${last}".`)
}

function sendSmokeCommand(smoke, command, params = {}) {
  const body = JSON.stringify({ command, params })
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        hostname: smoke.host,
        port: smoke.port,
        path: '/command',
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'Content-Length': Buffer.byteLength(body),
          Authorization: `Bearer ${smoke.capability}`
        }
      },
      (res) => {
        res.setEncoding('utf8')
        let text = ''
        res.on('data', (chunk) => (text += chunk))
        res.on('end', () => {
          try {
            const payload = JSON.parse(text)
            if (res.statusCode !== 200) {
              reject(new Error(payload.error ?? `HTTP ${res.statusCode}`))
            } else {
              resolve(payload.result ?? payload)
            }
          } catch {
            reject(new Error(`Bad smoke response (${res.statusCode}): ${text.slice(0, 300)}`))
          }
        })
      }
    )
    req.on('error', reject)
    req.setTimeout(15000, () => req.destroy(new Error('smoke command timeout')))
    req.end(body)
  })
}

async function smokeCommand(smoke, command, params = {}) {
  const deadline = Date.now() + timeoutMs
  let lastError = null
  while (Date.now() < deadline) {
    try {
      return await sendSmokeCommand(smoke, command, params)
    } catch (error) {
      lastError = error
      await sleep(250)
    }
  }
  throw lastError ?? new Error(`Timed out waiting for smoke command ${command}.`)
}
