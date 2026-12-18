import { createHash } from 'node:crypto'
import { execFile } from 'node:child_process'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { basename, join } from 'node:path'
import { promisify } from 'node:util'

const execFileAsync = promisify(execFile)
const RESOURCE_METRICS = ['physicalFootprintBytes', 'openFileCount']

export function ownedProcessLedgerPaths({
  appDataDir,
  userDataDir,
  workspaceRoot,
  appName = 'Videorc'
}) {
  const workspaceKey = createHash('sha256').update(workspaceRoot).digest('hex').slice(0, 16)
  return [
    join(appDataDir, appName, 'owned-processes', 'global.json'),
    join(userDataDir, 'owned-processes', `${workspaceKey}.json`),
    join(userDataDir, 'owned-processes', `rust-${workspaceKey}.json`)
  ]
}

export function readOwnedProcessLedgers(ledgerPaths, { readFile = readFileSync } = {}) {
  const seen = new Set()
  const records = []
  for (const ledgerPath of ledgerPaths) {
    let parsed
    try {
      parsed = JSON.parse(readFile(ledgerPath, 'utf8'))
    } catch {
      continue
    }
    if (!Array.isArray(parsed)) {
      continue
    }
    for (const record of parsed) {
      if (!isOwnedProcessRecord(record) || seen.has(record.pid)) {
        continue
      }
      seen.add(record.pid)
      records.push({ ...record, ledgerPath })
    }
  }
  return records
}

/**
 * The process roles of the app under test (`VIDEORC_APP`): `electron` (main,
 * renderers, GPU) or `gpui`, one native process that draws its own windows
 * and hosts the preview (`gpui-app`). Electron's roles stay as they were.
 */
export function processAppKind(env = process.env) {
  return env.VIDEORC_APP === 'gpui' ? 'gpui' : 'electron'
}

/**
 * Roles that are the app itself and count as owned though no ledger records
 * them: the GPUI app spawns the backend and records it, never itself.
 * Electron's main and renderers are measured by role, not as owned, as before.
 */
export const OWNED_APP_ROLES = new Set(['gpui-app'])

/**
 * The app's own processes as the performance and memory gates count them:
 * each role the app must have running (`minRoleCount`), at most how many
 * (`maxRoleCount`), and its env-name stem for per-role limits
 * (`VIDEORC_PERF_MAX_<stem>_RSS_MB`, ..._SLOPE_MB_MIN). Electron: one main,
 * one to three renderers. GPUI: one app process, which draws its windows and
 * hosts the preview itself (no renderer, no GPU process).
 */
export function appProcessRoleContract(app = processAppKind()) {
  if (app === 'gpui') {
    return {
      appRole: 'gpui-app',
      minRoleCount: { 'gpui-app': 1 },
      maxRoleCount: { 'gpui-app': 1 },
      envStems: { 'gpui-app': 'APP' }
    }
  }
  return {
    appRole: 'electron-main',
    minRoleCount: { 'electron-main': 1, 'electron-renderer': 1 },
    maxRoleCount: { 'electron-main': 1, 'electron-renderer': 3 },
    envStems: { 'electron-main': 'MAIN', 'electron-renderer': 'RENDERER', 'electron-gpu': 'GPU' }
  }
}

export async function collectProcessCensus({
  ledgerPaths,
  pgid,
  rootPid,
  extraPids = [],
  readFile = readFileSync,
  readProcessTable = readSystemProcessTable,
  app = processAppKind()
}) {
  const records = readOwnedProcessLedgers(ledgerPaths, { readFile })
  const processTable = await readProcessTable()
  const rowsByPid = new Map(processTable.map((row) => [row.pid, row]))
  const interestingPids = new Set([...records.map((record) => record.pid), ...extraPids])
  const processGroupRows =
    typeof pgid === 'number'
      ? processGroupTreeRows(processTable, pgid)
      : Number.isInteger(rootPid) && rootPid > 1
        ? processTreeRows(processTable, rootPid)
        : []
  for (const row of processGroupRows) {
    interestingPids.add(row.pid)
  }
  const recordPids = new Set(records.map((record) => record.pid))
  const isForkTransient = (row) =>
    !recordPids.has(row.pid) && isPreExecForkChild(row, rowsByPid, { app })
  const processRows = processTable
    .filter((row) => interestingPids.has(row.pid) && !isForkTransient(row))
    .map((row) => ({ ...row, role: classifyProcessInTable(row, rowsByPid, { app }) }))
    .sort((a, b) => a.pid - b.pid)
  const aliveRecords = records.filter((record) => rowsByPid.has(record.pid))
  const deadRecords = records.filter((record) => !rowsByPid.has(record.pid))

  return {
    records,
    aliveRecords,
    deadRecords,
    processRows,
    // The pre-exec fork children left out above, for the report.
    forkTransientRows: processTable
      .filter((row) => interestingPids.has(row.pid) && isForkTransient(row))
      .map(({ pid, ppid, command }) => ({ pid, ppid, command })),
    processGroupRows: processGroupRows
      .filter((row) => !isForkTransient(row))
      .map((row) => ({
        ...row,
        role: classifyProcessInTable(row, rowsByPid, { app })
      })),
    summary: summarizeRows(processRows)
  }
}

/**
 * Windows does not expose POSIX process groups. Follow the launcher PID and
 * every descendant instead, so an Electron main process, its renderer/GPU
 * children, backend, and FFmpeg are measured as one owned app tree.
 */
export function processTreeRows(processTable, rootPid) {
  if (!Number.isInteger(rootPid) || rootPid <= 1) {
    return []
  }
  return descendantRows(processTable, [rootPid])
}

/**
 * Every member of POSIX process group `pgid`, plus the nested groups the
 * package manager made. pnpm 11 starts each script it runs in a process group
 * of its own, so in `pnpm dev` the launched group can hold only the outer pnpm
 * while Electron, its renderers and the backend sit in a nested group (Linux,
 * 2026-11-03: the lifecycle gate counted no Electron main or renderer). The
 * walk crosses into a child's new group only when its parent is tooling
 * (pnpm, a node script runner); a group the app makes itself, such as the
 * backend's bounded jobs (`process_group(0)` in process_job.rs), stays out of
 * the census exactly as with a plain pgid filter.
 */
export function processGroupTreeRows(processTable, pgid) {
  const rootPids = (processTable ?? [])
    .filter((row) => Number.isInteger(row?.pid) && row.pid > 1 && row.pgid === pgid)
    .map((row) => row.pid)
  return descendantRows(processTable, rootPids, (child, parent) => {
    if (child.pgid === parent?.pgid) return true
    return parent !== undefined && classifyProcess(parent) === 'tooling'
  })
}

function descendantRows(processTable, rootPids, canEnter = () => true) {
  const childrenByParent = new Map()
  for (const row of processTable ?? []) {
    if (!Number.isInteger(row?.pid) || !Number.isInteger(row?.ppid)) {
      continue
    }
    const children = childrenByParent.get(row.ppid) ?? []
    children.push(row)
    childrenByParent.set(row.ppid, children)
  }
  const rowsByPid = new Map((processTable ?? []).map((row) => [row.pid, row]))
  const roots = rootPids.filter((pid) => rowsByPid.has(pid))
  const seen = new Set(roots)
  const queue = [...roots]
  while (queue.length > 0) {
    const parentPid = queue.shift()
    for (const child of childrenByParent.get(parentPid) ?? []) {
      if (seen.has(child.pid)) continue
      if (!canEnter(child, rowsByPid.get(parentPid))) continue
      seen.add(child.pid)
      queue.push(child.pid)
    }
  }
  return [...seen]
    .map((pid) => rowsByPid.get(pid))
    .filter(Boolean)
    .sort((left, right) => left.pid - right.pid)
}

/**
 * Expensive checkpoint-only details. Keep these out of the one-second census:
 * macOS `footprint` and `lsof` are useful leak evidence, but sampling them at
 * telemetry cadence would perturb the workload under test.
 */
export async function collectProcessResourceDetails(
  census,
  { platform = process.platform, exec = execFileAsync } = {}
) {
  const rows = await Promise.all(
    (census?.processRows ?? []).map(async (row) => {
      const base = {
        pid: row.pid,
        role: row.role,
        physicalFootprintBytes: null,
        openFileCount: null
      }
      if (platform !== 'darwin') return base
      const [physicalFootprintBytes, openFileCount] = await Promise.all([
        macPhysicalFootprintBytes(row.pid, exec),
        macOpenFileCount(row.pid, exec)
      ])
      return { ...base, physicalFootprintBytes, openFileCount }
    })
  )
  const coverage = Object.fromEntries(
    RESOURCE_METRICS.map((metric) => [metric, summarizeResourceMetricCoverage(rows, metric)])
  )
  return {
    capturedAt: new Date().toISOString(),
    rows,
    coverage,
    totals: {
      physicalFootprintBytes: completeResourceMetricTotal(
        rows,
        'physicalFootprintBytes',
        coverage.physicalFootprintBytes
      ),
      openFileCount: completeResourceMetricTotal(rows, 'openFileCount', coverage.openFileCount)
    }
  }
}

/**
 * Capture checkpoint-only resources from a stable process population. The
 * backend's cached diagnostics sampler intentionally launches one exact `ps`
 * observer once per second; exclude only that known backend child and record
 * every exclusion in the checkpoint. Requiring two consecutive identical
 * PID/role censuses plus complete resource coverage handles all other observer
 * races without hiding a persistent process addition, replacement, or failed
 * probe.
 */
export async function collectStableProcessResourceCheckpoint({
  collectCensus,
  collectResources = collectProcessResourceDetails,
  maxAttempts = 8,
  settleMs = 50,
  sleepFn = sleep
}) {
  if (typeof collectCensus !== 'function' || typeof collectResources !== 'function') {
    throw new Error('Stable resource checkpoint requires census and resource collectors.')
  }
  if (!Number.isInteger(maxAttempts) || maxAttempts < 2) {
    throw new Error(`Stable resource checkpoint requires at least 2 attempts, got ${maxAttempts}.`)
  }

  let previousIdentity = null
  let lastReason = 'no census collected'
  const observedExcludedObservers = new Map()
  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    const observedCensus = await collectCensus()
    const { census, excludedObservers } = resourceCheckpointCensus(observedCensus)
    for (const observer of excludedObservers) {
      observedExcludedObservers.set(observer.pid, observer)
    }
    const identity = processCensusIdentity(census)
    if (identity === previousIdentity) {
      const checkpoint = await collectResources(census)
      if (resourceCheckpointCoverageComplete(checkpoint)) {
        return {
          census,
          checkpoint: {
            ...checkpoint,
            stability: {
              attempts: attempt,
              consecutiveIdentitySamples: 2,
              excludedObservers: [...observedExcludedObservers.values()].sort(
                (left, right) => left.pid - right.pid
              )
            }
          }
        }
      }
      lastReason = `resource coverage was incomplete (${resourceCheckpointCoverageReason(checkpoint)})`
    } else {
      lastReason = `process population was still changing (${identity})`
    }
    previousIdentity = identity
    if (attempt < maxAttempts && settleMs > 0) await sleepFn(settleMs)
  }

  throw new Error(
    `Could not capture a stable complete process-resource checkpoint after ${maxAttempts} attempts: ${lastReason}`
  )
}

/**
 * Resource totals are only meaningful deltas when both checkpoints covered the
 * same live processes. Keep exact PID continuity separate from role-population
 * continuity so a helper restart cannot masquerade as a memory/file decrease.
 */
export function compareProcessResourceCheckpoints(first, last) {
  const firstRowsByPid = resourceRowsByPid(first?.rows)
  const lastRowsByPid = resourceRowsByPid(last?.rows)
  const firstPids = [...firstRowsByPid.keys()].sort((a, b) => a - b)
  const lastPids = [...lastRowsByPid.keys()].sort((a, b) => a - b)
  const retainedPids = firstPids.filter((pid) => lastRowsByPid.has(pid))
  const removedPids = firstPids.filter((pid) => !lastRowsByPid.has(pid))
  const addedPids = lastPids.filter((pid) => !firstRowsByPid.has(pid))
  const roleChanges = retainedPids
    .filter((pid) => firstRowsByPid.get(pid).role !== lastRowsByPid.get(pid).role)
    .map((pid) => ({
      pid,
      firstRole: firstRowsByPid.get(pid).role,
      lastRole: lastRowsByPid.get(pid).role
    }))
  const roles = [
    ...new Set([
      ...[...firstRowsByPid.values()].map((row) => row.role),
      ...[...lastRowsByPid.values()].map((row) => row.role)
    ])
  ].sort()
  const byRole = Object.fromEntries(
    roles.map((role) => {
      const roleFirstPids = pidsForRole(firstRowsByPid, role)
      const roleLastPids = pidsForRole(lastRowsByPid, role)
      const roleRetainedPids = roleFirstPids.filter((pid) => roleLastPids.includes(pid))
      const roleRemovedPids = roleFirstPids.filter((pid) => !roleLastPids.includes(pid))
      const roleAddedPids = roleLastPids.filter((pid) => !roleFirstPids.includes(pid))
      return [
        role,
        {
          firstPids: roleFirstPids,
          lastPids: roleLastPids,
          retainedPids: roleRetainedPids,
          removedPids: roleRemovedPids,
          addedPids: roleAddedPids,
          pidContinuity: roleRemovedPids.length === 0 && roleAddedPids.length === 0,
          countContinuity: roleFirstPids.length === roleLastPids.length
        }
      ]
    })
  )
  const replacements = Object.entries(byRole)
    .filter(([, role]) => role.removedPids.length > 0 && role.addedPids.length > 0)
    .map(([role, details]) => ({
      role,
      removedPids: details.removedPids,
      addedPids: details.addedPids
    }))
  const pidContinuity = removedPids.length === 0 && addedPids.length === 0
  const roleContinuity =
    roleChanges.length === 0 && Object.values(byRole).every((role) => role.countContinuity)
  const processContinuity = {
    comparable: pidContinuity && roleContinuity,
    pidContinuity,
    roleContinuity,
    firstCount: firstPids.length,
    lastCount: lastPids.length,
    retainedPids,
    removedPids,
    addedPids,
    roleChanges,
    replacements,
    byRole
  }

  return {
    processContinuity,
    metrics: Object.fromEntries(
      RESOURCE_METRICS.map((metric) => [
        metric,
        compareResourceMetric(metric, first, last, processContinuity)
      ])
    )
  }
}

export async function waitForCleanProcessState({
  ledgerPaths,
  pgid,
  rootPid,
  timeoutMs = 10000,
  intervalMs = 250,
  readFile = readFileSync,
  readProcessTable = readSystemProcessTable
}) {
  const deadline = Date.now() + timeoutMs
  let lastCensus = null
  while (Date.now() <= deadline) {
    lastCensus = await collectProcessCensus({
      ledgerPaths,
      pgid,
      rootPid,
      readFile,
      readProcessTable
    })
    if (lastCensus.records.length === 0 && lastCensus.processGroupRows.length === 0) {
      return lastCensus
    }
    await sleep(intervalMs)
  }

  const details = lastCensus ? formatCensus(lastCensus) : 'No process census was collected.'
  throw new Error(`Timed out waiting for clean process state.\n${details}`)
}

export async function waitForNoLiveProcessState({
  ledgerPaths,
  pgid,
  rootPid,
  timeoutMs = 10000,
  intervalMs = 250,
  readFile = readFileSync,
  readProcessTable = readSystemProcessTable
}) {
  const deadline = Date.now() + timeoutMs
  let lastCensus = null
  while (Date.now() <= deadline) {
    lastCensus = await collectProcessCensus({
      ledgerPaths,
      pgid,
      rootPid,
      readFile,
      readProcessTable
    })
    if (lastCensus.aliveRecords.length === 0 && lastCensus.processGroupRows.length === 0) {
      return lastCensus
    }
    await sleep(intervalMs)
  }

  const details = lastCensus ? formatCensus(lastCensus) : 'No process census was collected.'
  throw new Error(`Timed out waiting for live owned processes to exit.\n${details}`)
}

/**
 * Assert teardown truth before performing best-effort recovery. Recovery may
 * make a dirty host usable again, but it must never turn the original failure
 * into a passing lifecycle smoke. A recovery rejection is exposed as the
 * original error's `recoveryError` diagnostic without replacing that error.
 */
export async function verifyCleanProcessStateBeforeRecovery({ verify, recover }) {
  try {
    return await verify()
  } catch (error) {
    try {
      await recover()
    } catch (recoveryError) {
      if (error !== null && (typeof error === 'object' || typeof error === 'function')) {
        try {
          Reflect.defineProperty(error, 'recoveryError', {
            configurable: true,
            enumerable: true,
            value: recoveryError
          })
        } catch {
          // Diagnostic attachment must never replace the original verification failure.
        }
      }
    }
    throw error
  }
}

export async function pruneDeadOwnedProcessRecords({
  ledgerPaths,
  readFile = readFileSync,
  writeFile = writeFileSync,
  readProcessTable = readSystemProcessTable
}) {
  const processTable = await readProcessTable()
  const alivePids = new Set(processTable.map((row) => row.pid))
  const pruned = []
  for (const ledgerPath of ledgerPaths) {
    let parsed
    try {
      parsed = JSON.parse(readFile(ledgerPath, 'utf8'))
    } catch {
      continue
    }
    if (!Array.isArray(parsed)) {
      continue
    }
    const kept = []
    const removed = []
    for (const record of parsed) {
      if (!isOwnedProcessRecord(record) || !alivePids.has(record.pid)) {
        removed.push(record)
        continue
      }
      kept.push(record)
    }
    if (removed.length > 0) {
      writeFile(ledgerPath, `${JSON.stringify(kept, null, 2)}\n`)
      pruned.push({ ledgerPath, removed, kept })
    }
  }
  return pruned
}

export async function readSystemProcessTable({ platform = process.platform } = {}) {
  if (platform === 'win32') {
    const { stdout } = await execFileAsync(
      'powershell.exe',
      [
        '-NoProfile',
        '-ExecutionPolicy',
        'Bypass',
        '-Command',
        [
          'Get-CimInstance Win32_Process',
          'Select-Object ProcessId,ParentProcessId,CreationDate,WorkingSetSize,KernelModeTime,UserModeTime,ExecutablePath,CommandLine',
          'ConvertTo-Json -Compress'
        ].join(' | ')
      ],
      { maxBuffer: 16 * 1024 * 1024 }
    )
    return parseWindowsProcessTable(stdout)
  }

  const { stdout } = await execFileAsync('ps', ['-axo', 'pid=,ppid=,pgid=,rss=,comm=,args='])
  return parseProcessTable(stdout)
}

export function parseProcessTable(stdout) {
  const rows = []
  for (const line of stdout.split('\n')) {
    const match = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s*(.*)$/.exec(line)
    if (!match) {
      continue
    }
    rows.push({
      pid: Number(match[1]),
      ppid: Number(match[2]),
      pgid: Number(match[3]),
      rssKb: Number(match[4]),
      command: match[5],
      args: match[6] ?? ''
    })
  }
  return rows
}

export function parseWindowsProcessTable(stdout) {
  const trimmed = typeof stdout === 'string' ? stdout.trim() : ''
  if (!trimmed) {
    return []
  }

  const parsed = JSON.parse(trimmed)
  const entries = Array.isArray(parsed) ? parsed : [parsed]
  return entries
    .map((entry) => windowsProcessRow(entry))
    .filter((row) => row !== null)
    .sort((a, b) => a.pid - b.pid)
}

/**
 * Singleton app/engine roles that never legitimately spawn a child keeping the
 * parent's own executable and argv. On POSIX, `ps` can snapshot a child in the
 * window between `fork()` and `execve()` (for example `videorc-backend`
 * spawning its 1 s diagnostics `ps` or an `ffmpeg`/`ffprobe` worker): the child
 * briefly carries the parent's `args` and CoW `rssKb`. Ignoring that pre-exec
 * child avoids a phantom duplicate role and doubled RSS while still flagging a
 * real second backend spawned by the app or orphaned under pid 1.
 *
 * The child's `comm` is not compared: Linux copies the comm of the THREAD that
 * forked, not the process's. The backend's sampler runs on a thread named
 * `videorc-resource-sampler`, so its pre-exec child reads `videorc-resourc`
 * (15 bytes) while its args are still the backend's (plan 262 C7 night 2).
 */
const PRE_EXEC_FORK_PARENT_ROLES = new Set([
  'backend',
  'gpui-app',
  'electron-main',
  'native-preview-helper'
])

export function isPreExecForkChild(row, rowsByPid, { app = processAppKind() } = {}) {
  if (!row || !rowsByPid) return false
  const parent = rowsByPid.get(row.ppid)
  if (!parent || parent.pid === row.pid) return false
  const role = classifyProcess(row, { app })
  if (!PRE_EXEC_FORK_PARENT_ROLES.has(role)) return false
  if (classifyProcess(parent, { app }) !== role) return false
  const args = String(row.args ?? '').trim()
  return args !== '' && args === String(parent.args ?? '').trim()
}

/**
 * The census can't tell a pre-exec fork child from a same-args duplicate in
 * one sample, but a fork child lives microseconds: the same (pid, ppid) left
 * out in two or more samples is a child that outlived its fork (stuck before
 * execve, or a real duplicate of a singleton), and must not stay hidden.
 * Pure: `samples` are censuses with `forkTransientRows`.
 */
export function persistentForkTransients(samples, { minSamples = 2 } = {}) {
  const seen = new Map()
  for (const sample of samples ?? []) {
    const keys = new Set()
    for (const row of sample?.forkTransientRows ?? []) {
      const key = `${row.pid}:${row.ppid}`
      if (keys.has(key)) continue
      keys.add(key)
      const entry = seen.get(key) ?? {
        pid: row.pid,
        ppid: row.ppid,
        command: row.command,
        samples: 0
      }
      entry.samples += 1
      seen.set(key, entry)
    }
  }
  return [...seen.values()].filter((entry) => entry.samples >= minSamples)
}

/** The gate's words for `persistentForkTransients` entries. Pure. */
export function persistentForkTransientFailures(persistent) {
  return (persistent ?? []).map(
    (entry) =>
      `pid ${entry.pid} (${entry.command}, child of ${entry.ppid}) carried its parent's args in ` +
      `${entry.samples} samples: not a pre-exec fork child but a stuck child or a duplicate`
  )
}

/**
 * Linux Chromium forks renderers and the GPU process from its zygotes, so
 * `ps` shows them all as `--type=zygote` (they inherit the zygote's argv).
 * Their role follows from ancestry instead: main → sandboxed zygote →
 * zygote init → renderer (two zygote ancestors), and main → no-sandbox
 * zygote → GPU. Without this the lifecycle gate counted no renderer on Linux
 * (Linux plan 0020).
 */
export function classifyProcessInTable(row, rowsByPid, { app = processAppKind() } = {}) {
  if (isPreExecForkChild(row, rowsByPid, { app })) return 'pre-exec-fork'
  const role = classifyProcess(row, { app })
  if (role !== 'electron-child' || !/--type=zygote(?:\s|$)/.test(row.args ?? '')) return role
  const isZygote = (candidate) => /--type=zygote(?:\s|$)/.test(candidate?.args ?? '')
  const parent = rowsByPid.get(row.ppid)
  if (!isZygote(parent)) return role
  if (/--no-zygote-sandbox/.test(parent.args ?? '')) return 'electron-gpu'
  return isZygote(rowsByPid.get(parent.ppid)) ? 'electron-renderer' : role
}

export function classifyProcess(row, { app = processAppKind() } = {}) {
  if (isExitedProcessRow(row)) {
    return 'exited'
  }
  const text = `${row.command} ${row.args}`
  const lowerText = text.toLowerCase()
  const commandName = (row.command.split(/[\\/]/).pop() ?? row.command).toLowerCase()
  const argumentExecutableName = processArgumentExecutableName(row.args)
  const executableNames = new Set([commandName, argumentExecutableName])
  if (commandName === 'cargo') {
    return 'cargo'
  }
  if (
    executableNames.has('native_preview_host_helper') ||
    executableNames.has('native_preview_host_helper.exe')
  ) {
    return 'native-preview-helper'
  }
  if (executableNames.has('videorc-backend') || executableNames.has('videorc-backend.exe')) {
    return 'backend'
  }
  // By executable name, not substring: a checkout under a directory named
  // `…ffmpeg…` put every Electron process's argv over the line and the census
  // read the whole app as FFmpeg (Linux, 2026-11-06).
  if (executableNames.has('ffmpeg') || executableNames.has('ffmpeg.exe')) {
    return 'ffmpeg'
  }
  if (executableNames.has('ffprobe') || executableNames.has('ffprobe.exe')) {
    return 'ffprobe'
  }
  for (const role of ['notes', 'comments', 'captions']) {
    if (lowerText.includes(`--videorc-renderer-role=${role}`)) {
      return `electron-renderer-${role}`
    }
  }
  if (lowerText.includes('--type=renderer')) {
    return 'electron-renderer'
  }
  if (lowerText.includes('--type=gpu-process')) {
    return 'electron-gpu'
  }
  if (lowerText.includes('--type=')) {
    return 'electron-child'
  }
  // The GPUI app: `Videorc` (the bundle and the dev build's binary) or
  // `videorc-app` (cargo's package binary). Never Electron's main.
  if (
    app === 'gpui' &&
    ['videorc', 'videorc.exe', 'videorc-app', 'videorc-app.exe'].some((name) =>
      executableNames.has(name)
    )
  ) {
    return 'gpui-app'
  }
  if (
    (executableNames.has('electron') &&
      /electron\.app\/contents\/macos\/electron/.test(lowerText)) ||
    // Linux dev: `node_modules/.pnpm/electron@…/dist/electron .` (no --type,
    // and its path contains "pnpm", which read as tooling).
    commandName === 'electron' ||
    executableNames.has('electron.exe') ||
    executableNames.has('videorc') ||
    executableNames.has('videorc.exe')
  ) {
    return 'electron-main'
  }
  if (
    lowerText.includes('pnpm') ||
    lowerText.includes('electron-vite') ||
    lowerText.includes('esbuild')
  ) {
    return 'tooling'
  }
  return 'other'
}

/**
 * procps prints a process without a command line as its bracketed name. Outside
 * kernel threads (group 0) that is a process that has exited: a zombie its
 * parent has not reaped yet (`[electron] <defunct>`, after the comm column's
 * own `electron <defun`, cut at 15 characters) or one already tearing down its
 * memory (`[electron]`, no RSS). Linux Chromium's zygote forks the renderers
 * and reaps them, so in the moment between a renderer's exit and the reap the
 * census read a nameless `electron` without `--type=` as a second Electron
 * main and failed the lifecycle gate (Linux, 2026-11-06).
 */
function isExitedProcessRow(row) {
  const args = String(row.args ?? '').trim()
  if (/(?:^|\s)\[[^\]]*\] <defunct>$/.test(args)) {
    return true
  }
  return row.pgid !== 0 && Number(row.rssKb) === 0 && args === `[${row.command}]`
}

function processArgumentExecutableName(args) {
  const match = /^\s*(?:"([^"]+)"|'([^']+)'|(\S+))/.exec(args ?? '')
  const executable = match?.[1] ?? match?.[2] ?? match?.[3] ?? ''
  return (executable.split(/[\\/]/).pop() ?? executable).toLowerCase()
}

export function summarizeRows(rows) {
  const summary = {}
  for (const row of rows) {
    const role = row.role ?? classifyProcess(row)
    const entry = (summary[role] ??= { count: 0, rssKb: 0 })
    entry.count += 1
    entry.rssKb += row.rssKb
  }
  return summary
}

export function formatCensus(census) {
  const lines = []
  lines.push(`ledger records: ${census.records.length}`)
  for (const record of census.records) {
    const state = census.aliveRecords.some((alive) => alive.pid === record.pid) ? 'alive' : 'dead'
    lines.push(`  ${state} ${record.label}:${record.pid} from ${record.ledgerPath}`)
  }
  lines.push(`process group rows: ${census.processGroupRows.length}`)
  for (const row of census.processRows) {
    lines.push(
      `  pid=${row.pid} ppid=${row.ppid} pgid=${row.pgid} role=${row.role} rss=${row.rssKb}KB args=${row.args}`
    )
  }
  return lines.join('\n')
}

export function processExists(pid) {
  if (!Number.isInteger(pid) || pid <= 1) {
    return false
  }
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return error?.code === 'EPERM'
  }
}

export function ledgerExists(ledgerPath) {
  return existsSync(ledgerPath)
}

function isOwnedProcessRecord(value) {
  return (
    value &&
    typeof value === 'object' &&
    Number.isInteger(value.pid) &&
    value.pid > 1 &&
    typeof value.label === 'string' &&
    typeof value.startedAt === 'string'
  )
}

function summarizeResourceMetricCoverage(rows, metric) {
  const roles = [...new Set(rows.map((row) => row.role))].sort()
  const byRole = Object.fromEntries(
    roles.map((role) => {
      const roleRows = rows.filter((row) => row.role === role)
      const succeeded = roleRows.filter((row) => Number.isFinite(row[metric])).length
      return [
        role,
        {
          requested: roleRows.length,
          succeeded,
          complete: roleRows.length > 0 && succeeded === roleRows.length
        }
      ]
    })
  )
  const succeeded = rows.filter((row) => Number.isFinite(row[metric])).length
  return {
    requested: rows.length,
    succeeded,
    complete: rows.length > 0 && succeeded === rows.length,
    byRole
  }
}

function processCensusIdentity(census) {
  return (census?.processRows ?? [])
    .map((row) => `${row.pid}:${row.role ?? 'other'}`)
    .sort()
    .join(',')
}

function resourceCheckpointCensus(census) {
  const processRows = census?.processRows ?? []
  const backendPids = new Set(
    processRows.filter((row) => row.role === 'backend').map((row) => row.pid)
  )
  const excludedRows = processRows.filter((row) =>
    isBackendRuntimeResourceSampler(row, backendPids)
  )
  if (excludedRows.length === 0) {
    return { census, excludedObservers: [] }
  }
  const excludedPids = new Set(excludedRows.map((row) => row.pid))
  const retainedRows = processRows.filter((row) => !excludedPids.has(row.pid))
  return {
    census: {
      ...census,
      processRows: retainedRows,
      summary: summarizeRows(retainedRows)
    },
    excludedObservers: excludedRows.map((row) => ({
      pid: row.pid,
      role: row.role,
      command: row.command,
      args: row.args
    }))
  }
}

function isBackendRuntimeResourceSampler(row, backendPids) {
  if (
    row?.role !== 'other' ||
    !backendPids.has(row.ppid) ||
    basename(String(row.command ?? '')) !== 'ps'
  ) {
    return false
  }
  const args = String(row.args ?? '')
    .trim()
    .replace(/\s+/g, ' ')
  return /^(?:(?:\/usr)?\/bin\/)?ps -axo pid=,ppid=,rss=,comm=$/.test(args)
}

function resourceCheckpointCoverageComplete(checkpoint) {
  return RESOURCE_METRICS.every((metric) => checkpoint?.coverage?.[metric]?.complete === true)
}

function resourceCheckpointCoverageReason(checkpoint) {
  return RESOURCE_METRICS.map(
    (metric) => `${metric}=${coverageRatio(checkpoint?.coverage?.[metric])}`
  ).join(', ')
}

function completeResourceMetricTotal(rows, metric, coverage) {
  if (!coverage.complete) return null
  return rows.reduce((total, row) => total + row[metric], 0)
}

function resourceRowsByPid(rows) {
  return new Map(
    (rows ?? [])
      .filter((row) => Number.isInteger(row?.pid) && row.pid > 0)
      .map((row) => [row.pid, { ...row, role: row.role ?? 'other' }])
  )
}

function pidsForRole(rowsByPid, role) {
  return [...rowsByPid.values()]
    .filter((row) => row.role === role)
    .map((row) => row.pid)
    .sort((a, b) => a - b)
}

function compareResourceMetric(metric, first, last, processContinuity) {
  const reasons = []
  const firstCoverage = first?.coverage?.[metric]
  const lastCoverage = last?.coverage?.[metric]
  if (firstCoverage?.complete !== true) {
    reasons.push(`first coverage incomplete (${coverageRatio(firstCoverage)})`)
  }
  if (lastCoverage?.complete !== true) {
    reasons.push(`last coverage incomplete (${coverageRatio(lastCoverage)})`)
  }
  if (!processContinuity.pidContinuity) {
    const replacements = processContinuity.replacements
      .map(
        (replacement) =>
          `${replacement.role} ${replacement.removedPids.join(',')} -> ${replacement.addedPids.join(',')}`
      )
      .join('; ')
    reasons.push(`process PID set changed${replacements ? ` (${replacements})` : ''}`)
  }
  if (!processContinuity.roleContinuity) {
    reasons.push('process role population changed')
  }
  const firstTotal = first?.totals?.[metric]
  const lastTotal = last?.totals?.[metric]
  if (!Number.isFinite(firstTotal) && firstCoverage?.complete === true) {
    reasons.push('first total missing')
  }
  if (!Number.isFinite(lastTotal) && lastCoverage?.complete === true) {
    reasons.push('last total missing')
  }
  const comparable = reasons.length === 0
  return {
    comparable,
    first: Number.isFinite(firstTotal) ? firstTotal : null,
    last: Number.isFinite(lastTotal) ? lastTotal : null,
    delta: comparable ? lastTotal - firstTotal : null,
    reasons
  }
}

function coverageRatio(coverage) {
  return `${coverage?.succeeded ?? 0}/${coverage?.requested ?? 0}`
}

async function macPhysicalFootprintBytes(pid, exec) {
  try {
    const { stdout } = await exec('footprint', ['-p', String(pid), '-f', 'bytes', '--noCategories'])
    const match = /phys_footprint:\s+(\d+)\s+B/i.exec(stdout)
    return match ? Number(match[1]) : null
  } catch {
    return null
  }
}

async function macOpenFileCount(pid, exec) {
  try {
    const { stdout } = await exec('lsof', ['-a', '-p', String(pid), '-Ff'])
    return stdout.split('\n').filter((line) => /^f\d+$/.test(line)).length
  } catch {
    return null
  }
}

function windowsProcessRow(entry) {
  const pid = Number(entry?.ProcessId)
  if (!Number.isInteger(pid) || pid <= 0) {
    return null
  }
  const ppid = Number(entry?.ParentProcessId)
  const workingSetSize = Number(entry?.WorkingSetSize)
  const kernelModeTime = Number(entry?.KernelModeTime)
  const userModeTime = Number(entry?.UserModeTime)
  const creationDate =
    typeof entry?.CreationDate === 'string' && entry.CreationDate.trim() ? entry.CreationDate : null
  const args = typeof entry?.CommandLine === 'string' ? entry.CommandLine : ''
  const command =
    typeof entry?.ExecutablePath === 'string' && entry.ExecutablePath.trim()
      ? entry.ExecutablePath
      : firstWindowsCommandToken(args)

  return {
    pid,
    ppid: Number.isInteger(ppid) && ppid >= 0 ? ppid : 0,
    pgid: null,
    rssKb: Number.isFinite(workingSetSize) ? Math.round(workingSetSize / 1024) : 0,
    cpuTimeMs:
      Number.isFinite(kernelModeTime) && Number.isFinite(userModeTime)
        ? (kernelModeTime + userModeTime) / 10_000
        : null,
    creationDate,
    command,
    args
  }
}

function firstWindowsCommandToken(commandLine) {
  if (typeof commandLine !== 'string') {
    return ''
  }
  const trimmed = commandLine.trim()
  if (!trimmed) {
    return ''
  }
  const quoted = /^"([^"]+)"/.exec(trimmed)
  if (quoted) {
    return quoted[1]
  }
  return trimmed.split(/\s+/)[0] ?? ''
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
