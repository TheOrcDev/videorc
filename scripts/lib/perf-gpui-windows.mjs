// Plan 270. Only the process names and counters needed for the measurement.
// Never collect command lines (the smoke launcher passes credentials).
import { execFile } from 'node:child_process'
import { join } from 'node:path'
import { promisify } from 'node:util'

import { cpuBetween, processRole, processTree, round } from './perf-gpui-bench.mjs'

const run = promisify(execFile)

async function powershell(script) {
  const { stdout } = await run(
    join(process.env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe'),
    ['-NoProfile', '-NonInteractive', '-Command', "$ErrorActionPreference = 'Stop'; " + script],
    { windowsHide: true, timeout: 15000, maxBuffer: 8 * 1024 * 1024 }
  )
  return JSON.parse(stdout)
}

export async function checkWindowsApp() {
  const pids = await powershell(`
    $running = @(Get-CimInstance Win32_Process -Filter "Name='Videorc.exe'" -Property ProcessId |
      Select-Object -ExpandProperty ProcessId)
    ConvertTo-Json -InputObject $running -Compress
  `)
  if (pids.length) throw new Error(`perf:gpui: another Videorc is running (pid ${pids.join(', ')})`)
}

export async function windowsSnapshot() {
  // Use the same monotonic clock in both probes. PowerShell startup and JSON
  // serialization can otherwise skew shorter windows by hundreds of ms.
  return powershell(`
    $rows = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,Name,CreationDate,KernelModeTime,UserModeTime,WorkingSetSize,PrivatePageCount
    $at = [Diagnostics.Stopwatch]::GetTimestamp() / [Diagnostics.Stopwatch]::Frequency
    $processes = @($rows | Select-Object @{n='pid';e={$_.ProcessId}},@{n='ppid';e={$_.ParentProcessId}},
      @{n='comm';e={$_.Name}},@{n='birth';e={if ($_.CreationDate) {$_.CreationDate.ToFileTimeUtc().ToString()}}},
      KernelModeTime,UserModeTime,WorkingSetSize,PrivatePageCount)
    @{at=$at; rows=$processes} | ConvertTo-Json -Compress -Depth 3
  `)
}

// Plan 270 S2.4: the adapter, driver, display mode and power source change
// what a run can reach. Names and versions only: no serials or device IDs.
export async function windowsHostInfo() {
  return normalizeWindowsHost(
    await powershell(`
      Add-Type -AssemblyName System.Windows.Forms
      $adapters = @(Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,
        CurrentHorizontalResolution,CurrentVerticalResolution,CurrentRefreshRate)
      $line = [System.Windows.Forms.SystemInformation]::PowerStatus.PowerLineStatus.ToString()
      $scheme = (powercfg /getactivescheme) -join ' '
      $dpi = (Get-ItemProperty 'HKCU:\\Control Panel\\Desktop\\WindowMetrics' -Name AppliedDPI -ErrorAction SilentlyContinue).AppliedDPI
      ConvertTo-Json -Compress -Depth 3 -InputObject @{adapters=$adapters; line=$line; scheme=$scheme; dpi=$dpi}
    `)
  )
}

export function normalizeWindowsHost(raw) {
  const adapters = (Array.isArray(raw?.adapters) ? raw.adapters : []).map((a) => ({
    name: a?.Name ?? null,
    driver: a?.DriverVersion ?? null,
    // Only an adapter that drives a display reports a mode.
    display: a?.CurrentHorizontalResolution
      ? {
          width: a.CurrentHorizontalResolution,
          height: a.CurrentVerticalResolution ?? null,
          refreshHz: a.CurrentRefreshRate ?? null
        }
      : null
  }))
  const power = { Online: 'ac', Offline: 'battery' }[raw?.line] ?? 'unknown'
  const dpi = Number.isInteger(raw?.dpi) && raw.dpi > 0 ? raw.dpi : null
  return {
    adapters,
    power,
    // `powercfg` ends its line with the plan's name in parentheses.
    powerPlan: /\(([^()]+)\)\s*$/.exec(String(raw?.scheme ?? ''))?.[1] ?? null,
    // The sign-in DPI. A monitor with its own scale can differ.
    systemDpi: dpi,
    systemScalePct: dpi && round((dpi / 96) * 100, 0)
  }
}

function ownedRows(snapshot, roots) {
  const processes = new Map(snapshot.rows.map((row) => [row.pid, row]))
  // Win32_Process retains the parent's numeric ID after exit. An older
  // process can appear to belong to a new app which inherited that ID.
  const candidates = snapshot.rows.filter((row) => {
    if (/^videorc\.exe$/i.test(row.comm) && row.pid !== roots[0])
      throw new Error('perf:gpui: another Videorc started during measurement')
    const parent = processes.get(row.ppid)
    return (
      roots.includes(row.pid) ||
      !parent?.birth ||
      !row.birth ||
      BigInt(parent.birth) <= BigInt(row.birth)
    )
  })
  const tree = processTree(candidates, roots)
  const rows = candidates.filter((row) => tree.has(row.pid))
  if (rows.length !== tree.size || new Set(rows.map((r) => r.pid)).size !== tree.size) {
    throw new Error('perf:gpui: missing or duplicate Windows process')
  }
  return rows.map((row) => {
    const counters = [
      row.KernelModeTime,
      row.UserModeTime,
      row.WorkingSetSize,
      row.PrivatePageCount
    ]
    if (!row.birth || !row.comm || counters.some((v) => !Number.isSafeInteger(v) || v < 0)) {
      throw new Error(`perf:gpui: incomplete Windows counters for pid ${row.pid}`)
    }
    // Win32_Process reports CPU time in 100 ns ticks.
    return { ...row, cpuSeconds: (row.KernelModeTime + row.UserModeTime) / 1e7 }
  })
}

export function windowsMeasurement(before, after, { appPid, backendPid }) {
  const roots = [appPid, backendPid]
  if (appPid === backendPid || roots.some((pid) => !Number.isInteger(pid) || pid <= 0)) {
    throw new Error('perf:gpui: missing Windows app or backend PID')
  }
  const seconds = after.at - before.at
  if (!Number.isFinite(seconds) || seconds <= 0)
    throw new Error('perf:gpui: invalid Windows interval')
  const start = ownedRows(before, roots)
  const end = ownedRows(after, roots)
  const last = new Map(end.map((row) => [row.pid, row]))
  for (const row of start) {
    const next = last.get(row.pid)
    if (
      start.length !== end.length ||
      next?.birth !== row.birth ||
      next.ppid !== row.ppid ||
      next.cpuSeconds < row.cpuSeconds
    ) {
      throw new Error('perf:gpui: Windows process tree changed during measurement')
    }
  }
  const memory = (field) => ({
    app: round(last.get(appPid)[field] / 1048576),
    backend: round(last.get(backendPid)[field] / 1048576)
  })
  // Name what `other` holds (a console host, a crash reporter), by image name
  // only. The tree is unchanged, so every row has its start.
  const otherSeconds = {}
  for (const row of start) {
    if (processRole(row, { appPid, backendPid }) !== 'other') continue
    const used = last.get(row.pid).cpuSeconds - row.cpuSeconds
    otherSeconds[row.comm] = (otherSeconds[row.comm] ?? 0) + used
  }
  const otherByNamePct = Object.fromEntries(
    Object.entries(otherSeconds)
      .filter(([, used]) => used > 0)
      .map(([name, used]) => [name, round((used / seconds) * 100, 2)])
  )
  return {
    seconds,
    cpu: {
      ...cpuBetween(start, end, seconds, { appPid, backendPid, tree: new Set(last.keys()) }),
      otherByNamePct
    },
    memoryMb: memory('WorkingSetSize'),
    privateMb: memory('PrivatePageCount')
  }
}

// The GPUI feed keeps its last reported FPS across a stall. Count actual
// mailbox commits during this interval, never infer OS paints from that rate.
export function windowsPreviewProgress(before, after) {
  const progress = previewProgress(before, after)
  // Say why a preview did not advance: the element's reason, and what the
  // backend's ring writer did over the same interval.
  const ring = ringProgress(before.ring, after.ring)
  return {
    ...progress,
    ...(progress.state !== 'advancing' && after.message ? { reason: after.message } : {}),
    ...(ring ? { ring } : {})
  }
}

// A release backend (no debug assertions) never shows a frame composed from
// the test pattern: the Preview keeps its last program frame
// (`presented_frame_store_for`). That is by design, not a stall, and the
// window then measures no Preview work.
const BACKSTOP_LINE = 'preview backstop: refusing a frame composed from a test-pattern scene'

// The backend logs the refusal once per compositor run (`note_refusal`), so a
// line anywhere in the log is not evidence about the measured interval. The
// label is therefore a likely cause, and it never replaces the state.
const BACKSTOP_REASON =
  'Likely held: this backend refused a test-pattern frame to the Preview earlier in this compositor run, and the Preview keeps its last frame.'

export function previewHeldByBackstop(backendLog) {
  return String(backendLog ?? '').includes(BACKSTOP_LINE)
}

export function labelPreviewBackstop(progress, backendLog) {
  if (progress?.state !== 'no-progress' || !previewHeldByBackstop(backendLog)) return progress
  return { ...progress, likelyCause: 'held-by-backstop', reason: BACKSTOP_REASON }
}

// A scene switch is timed to the Preview showing its revision, which a held
// Preview never does: name the cause instead of reporting no samples.
export function sceneSwitchHeldReason(switches, backendLog) {
  return switches.length > 0 &&
    switches.every((s) => s.presentedMs === null) &&
    previewHeldByBackstop(backendLog)
    ? BACKSTOP_REASON
    : null
}

function previewProgress(before, after) {
  const seconds = (after.atMs - before.atMs) / 1000
  if (
    ![before, after].every(
      (s) => Number.isSafeInteger(s.presented) && Number.isSafeInteger(s.presentedFrameId)
    ) ||
    !(seconds > 0) ||
    after.presented < before.presented
  ) {
    return { state: 'unavailable', commitsPerSecond: null }
  }
  const commits = after.presented - before.presented
  if (commits === 0 || after.presentedFrameId === before.presentedFrameId)
    return { state: 'no-progress', commitsPerSecond: null }
  if (![before, after].every((s) => s.state === 'live' && s.visible === true))
    return { state: 'not-live', commitsPerSecond: null }
  return { state: 'advancing', commitsPerSecond: round(commits / seconds, 2) }
}

const RING_COUNTERS = {
  written: 'framesWritten',
  idle: 'framesIdle',
  withoutPixels: 'framesWithoutPixels',
  skipped: 'framesSkipped'
}

// `preview.cpu.status` counts since the writer opened. The Preview's own reset
// (reset-native-path) asks again on the same lease, and the backend hands back
// the writer it has, counters and all (`open_with`). Only a lease that closes
// and reopens makes a new writer, and on Windows its mapping name repeats
// (`<pid>-<generation>`, the generation restarting), so a changed handle is a
// new frame size, not a reopen. A changed handle, a falling ring count or a
// falling counter makes the interval unknown. A reconnect whose new counts
// outgrow the old ones is not visible here.
function ringProgress(before, after) {
  if (!before?.open || !after?.open) return null
  if (before.ring && after.ring && before.ring.handle !== after.ring.handle) return null
  if (after.ringsCreated < before.ringsCreated) return null
  const delta = {}
  for (const [name, field] of Object.entries(RING_COUNTERS)) {
    const change = after[field] - before[field]
    if (!Number.isSafeInteger(change) || change < 0) return null
    delta[name] = change
  }
  return delta
}

// The shared wall-duration gate only bounds a take from below. A file longer
// than the time Record was held, plus the encoder's drain, holds frames that
// were never live (a Clips history, say).
export function takeOverrunFailures({ heldMs, actualSeconds, tolerance = 0.02, slackMs = 1000 }) {
  if (!(heldMs > 0) || !Number.isFinite(actualSeconds)) return ['take duration is unknown']
  const maxSeconds = (heldMs * (1 + tolerance) + slackMs) / 1000
  if (actualSeconds <= maxSeconds) return []
  return [
    `final artifact duration ${actualSeconds.toFixed(2)}s exceeds the ${(heldMs / 1000).toFixed(2)}s Record was held`
  ]
}

// These are cumulative snapshots, not counts of muxed frames. In particular,
// a GPU sample can be submitted without ever making it to the final file.
export function windowsRecordingSample(status, stats, sessionId) {
  if (
    !sessionId ||
    status?.sessionId !== sessionId ||
    status.state !== 'recording' ||
    status.replayOnly ||
    stats?.sessionId !== sessionId ||
    !stats.compositorBackend
  ) {
    throw new Error('perf:gpui: missing or mismatched recording diagnostics')
  }
  const media = stats.windowsD3d11Media
  return {
    targetFps: stats.targetFps,
    renderFps: stats.renderFps,
    compositor: stats.compositorBackend,
    encoder: stats.encoderBridgeEncodedOutputEncoderIdentity,
    videoOutput: stats.encoderBridgeEffectiveVideoOutput,
    recordingAtRisk: stats.recordingAtRisk,
    previewTransport: stats.previewTransport,
    previewPresentFps: stats.previewPresentFps,
    previewLatencyP95Ms: stats.previewInputToPresentLatencyP95Ms,
    bridgeInputFps: stats.encoderBridgeInputFps,
    bridgeDroppedFrames: stats.encoderBridgeDroppedFrames,
    bridgeRepeatedFrames: stats.encoderBridgeRepeatedFrames,
    d3d11: media && {
      state: media.state,
      generation: media.generation,
      captureBackend: media.captureBackend,
      textureImportFrames: media.textureImportFrames,
      repeatedCaptureFrames: media.repeatedCaptureFrames,
      encoderGpuSamples: media.encoderGpuSamples,
      renderTickOverruns: media.renderTickOverruns,
      texturePoolPressure: media.texturePoolPressure,
      mediaStageTimings: media.mediaStageTimings
    }
  }
}
