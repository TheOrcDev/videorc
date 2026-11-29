// Host-wide smoke admission. TCP ownership is authoritative; JSON is diagnostics only.
import net from 'node:net'
import os from 'node:os'
import {
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  statSync,
  writeFileSync,
  unlinkSync
} from 'node:fs'
import { join, posix, resolve } from 'node:path'
import { execFileSync } from 'node:child_process'
import { setTimeout as delay } from 'node:timers/promises'
import { AsyncLocalStorage } from 'node:async_hooks'

const repoRoot = resolve(import.meta.dirname, '../..')
const infoPath = (port) => join(os.tmpdir(), 'videorc-host-locks', `${port}.json`)
const noop = () => ({ release: async () => {} })
const live = (value) => {
  const pid = Number(value)
  if (!Number.isInteger(pid) || pid <= 0) return false
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return error.code === 'EPERM'
  }
}
const number = (env, key, fallback) => {
  const value = Number(env[key] ?? fallback)
  if (!Number.isInteger(value) || value < 0) throw new Error(`Invalid ${key}: ${env[key]}`)
  return value
}
function holder(port) {
  try {
    const info = JSON.parse(readFileSync(infoPath(port), 'utf8'))
    if (live(info.pid) && info.worktree && info.script && Number.isFinite(info.startedAt)) {
      return `${info.script} in ${info.worktree} (pid ${info.pid}, ${Math.floor((Date.now() - info.startedAt) / 60000)}m held)`
    }
  } catch {
    /* Side files never decide ownership. */
  }
  return `held by an unknown process on 127.0.0.1:${port}`
}
async function tryPort(port) {
  // Hang up on any peer (port scanners such as T3 Code's probe every localhost listener):
  // an accepted socket left open makes server.close(), and so release(), wait forever.
  const server = net.createServer((socket) => socket.destroy())
  const acquired = await new Promise((resolveListen, reject) => {
    server.once('error', (error) =>
      error.code === 'EADDRINUSE'
        ? resolveListen(false)
        : reject(new Error(`Host lock cannot listen on 127.0.0.1:${port}: ${error.message}`))
    )
    server.listen({ host: '127.0.0.1', port, exclusive: true }, () => resolveListen(true))
  })
  if (!acquired) return null
  server.unref()
  try {
    mkdirSync(join(os.tmpdir(), 'videorc-host-locks'), { recursive: true })
    writeFileSync(
      infoPath(port),
      JSON.stringify({
        pid: process.pid,
        worktree: repoRoot,
        script: process.argv[1] ?? 'node',
        startedAt: Date.now()
      })
    )
  } catch {
    /* Informational only. */
  }
  let released = false
  return {
    port,
    async release() {
      if (released) return
      released = true
      try {
        if (JSON.parse(readFileSync(infoPath(port), 'utf8')).pid === process.pid)
          unlinkSync(infoPath(port))
      } catch {
        /* Missing or replaced side file. */
      }
      await new Promise((done) => server.close(done))
    }
  }
}
// A FIFO ticket queue for the build slots. Binding a port is a race: whoever polls at the right moment wins, so
// a waiter could starve for an hour while later arrivals got slots. Each waiter now writes a ticket (pid, the time
// it joined, a nonce) in a queue folder, and only the oldest N live tickets (N = free slots) may try to bind.
// A ticket whose process is dead (or whose pid was recycled) is dropped; the ticket goes when its waiter does.
// One queue per slot pool, keyed by its first port: pools on other ports (the tests', a second checkout's) never
// queue behind this one's waiters.
export const slotQueueDir = (env = process.env, port = 47871) =>
  env.VIDEORC_SLOT_QUEUE_DIR || join(os.tmpdir(), 'videorc-host-locks', `build-slot-queue-${port}`)
export function joinSlotQueue(dir, { pid = process.pid, now = Date.now(), nonce } = {}) {
  mkdirSync(dir, { recursive: true })
  const tag = nonce ?? Math.random().toString(36).slice(2, 8)
  const file = join(dir, `${String(now).padStart(15, '0')}-${pid}-${tag}.json`)
  // Written whole: a reader never sees half a ticket (the temp name does not end in .json).
  const temporary = `${file}.${process.pid}.tmp`
  writeFileSync(
    temporary,
    JSON.stringify({ pid, at: now, nonce: tag, time: new Date(now).toISOString() })
  )
  renameSync(temporary, file)
  return { file, pid, at: now, nonce: tag }
}
export function leaveSlotQueue(ticket) {
  try {
    unlinkSync(ticket.file)
  } catch {
    /* Already gone. */
  }
}
/** The queue's live tickets, oldest first; dead, recycled and unreadable ones are removed on the way. */
export function liveSlotTickets(
  dir,
  {
    isAlive = (pid, ticket) => sentinelPidAlive(pid, ticket),
    readDir = readdirSync,
    readFile = (path) => readFileSync(path, 'utf8'),
    remove = unlinkSync,
    statMtime = (path) => statSync(path).mtimeMs
  } = {}
) {
  let names
  try {
    names = readDir(dir)
  } catch {
    return []
  }
  const drop = (file) => {
    try {
      remove(file)
    } catch {
      /* Someone else dropped it. */
    }
  }
  const tickets = []
  for (const name of names) {
    if (!name.endsWith('.json')) continue
    const file = join(dir, name)
    let ticket
    try {
      ticket = JSON.parse(readFile(file))
    } catch {
      // joinSlotQueue renames a whole file, so an unreadable file that stays that way is residue: drop it
      // once it is ten seconds old.
      try {
        if (Date.now() - statMtime(file) > 10000) drop(file)
      } catch {
        /* Gone already. */
      }
      continue
    }
    if (!Number.isInteger(ticket?.pid) || ticket.pid < 1 || !Number.isFinite(ticket?.at)) {
      drop(file)
      continue
    }
    if (
      !isAlive(ticket.pid, { ...ticket, time: ticket.time ?? new Date(ticket.at).toISOString() })
    ) {
      drop(file)
      continue
    }
    tickets.push({ file, pid: ticket.pid, at: ticket.at, nonce: String(ticket.nonce ?? '') })
  }
  return tickets.toSorted(
    (a, b) => a.at - b.at || a.pid - b.pid || (a.nonce < b.nonce ? -1 : a.nonce > b.nonce ? 1 : 0)
  )
}
/** May this ticket try to bind a port now: is it among the oldest `free` live tickets (at least one)? */
export function mayTryNow(tickets, mine, free) {
  const position = tickets.findIndex((ticket) => ticket.file === mine.file)
  return position < 0 || position < Math.max(1, free) // a ticket that vanished never starves its waiter
}
function heldPorts(ports) {
  let held = 0
  for (const port of ports) {
    try {
      if (live(JSON.parse(readFileSync(infoPath(port), 'utf8')).pid)) held++
    } catch {
      /* No side file: free as far as anyone knows. */
    }
  }
  return held
}
async function acquirePorts({
  ports,
  waitMs,
  pollMs = 2000,
  log = console.error,
  label,
  waitKnob,
  queue = false,
  env = process.env
}) {
  if (process.platform === 'win32') return noop()
  if (ports.some((port) => !Number.isInteger(port) || port < 1 || port > 65535)) {
    throw new Error('Invalid VIDEORC_SMOKE_LOCK_PORT: expected fixed TCP ports in 1..65535')
  }
  const start = Date.now()
  let nextLog = 0
  const dir = slotQueueDir(env, ports[0])
  let ticket = null
  if (queue) {
    try {
      ticket = joinSlotQueue(dir)
    } catch {
      ticket = null // no queue folder: fall back to the plain race
    }
  }
  const onExit = () => ticket && leaveSlotQueue(ticket)
  const onSignal = (signal) => {
    onExit()
    // The handler was `once`, so this takes the default action, unless the caller has handlers of its own for
    // the signal: those run for the original signal and must not be signalled a second time.
    if (process.listenerCount(signal) === 0) process.kill(process.pid, signal)
  }
  const signals = ['SIGINT', 'SIGTERM', 'SIGHUP']
  const handlers = signals.map((signal) => [signal, () => onSignal(signal)])
  if (ticket) {
    process.once('exit', onExit)
    for (const [signal, handler] of handlers) process.once(signal, handler)
  }
  try {
    for (;;) {
      let position = ''
      let myTurn = true
      if (ticket) {
        try {
          const tickets = liveSlotTickets(dir)
          myTurn = mayTryNow(tickets, ticket, ports.length - heldPorts(ports))
          const at = tickets.findIndex((t) => t.file === ticket.file)
          if (at >= 0) position = ` (queue position ${at + 1} of ${tickets.length})`
        } catch {
          myTurn = true
        }
      }
      if (myTurn) {
        for (const port of ports) {
          const lock = await tryPort(port)
          if (lock) return lock
        }
      }
      const owners = ports.map(holder).join('; ')
      if (Date.now() - start >= waitMs)
        throw new Error(`${label}: timed out waiting for ${owners}; adjust ${waitKnob}`)
      if (Date.now() >= nextLog) {
        log(`[${label}] waiting for ${owners}${position}`)
        nextLog = Date.now() + 30000
      }
      await delay(Math.min(pollMs, Math.max(1, waitMs - (Date.now() - start))))
    }
  } finally {
    if (ticket) {
      process.off('exit', onExit)
      for (const [signal, handler] of handlers) process.off(signal, handler)
      leaveSlotQueue(ticket)
    }
  }
}
export function acquirePortLock({
  port,
  waitMs = 3600000,
  pollMs,
  log,
  label = 'smoke:host-lock',
  waitKnob = 'VIDEORC_SMOKE_HOST_LOCK_WAIT_MS'
}) {
  return acquirePorts({ ports: [port], waitMs, pollMs, log, label, waitKnob })
}
let smokeLock
/** Does this process hold the smoke host lock (taken by an earlier launch, kept for the process lifetime)? */
export const hostSmokeLockHeld = () => smokeLock !== undefined
export async function acquireHostSmokeLock({ log, env = process.env, pollMs } = {}) {
  if (process.platform === 'win32' || env.VIDEORC_SMOKE_HOST_LOCK === '0') return noop()
  if (smokeLock) return smokeLock
  if (live(env.VIDEORC_SMOKE_HOST_LOCK_HOLDER)) return noop()
  smokeLock = acquirePortLock({
    port: number(env, 'VIDEORC_SMOKE_LOCK_PORT', 47870),
    waitMs: number(env, 'VIDEORC_SMOKE_HOST_LOCK_WAIT_MS', 3600000),
    pollMs,
    log
  })
    .then((lock) => {
      process.env.VIDEORC_SMOKE_HOST_LOCK_HOLDER = String(process.pid)
      return lock
    })
    .catch((error) => {
      smokeLock = undefined
      throw error
    })
  return smokeLock
}
const buildContext = new AsyncLocalStorage()
let activeBuilds = 0
let previousBuildHolder
export async function withBuildSlot(fn, { log, env = process.env, pollMs } = {}) {
  const count = number(env, 'VIDEORC_SMOKE_BUILD_SLOTS', 2)
  if (
    process.platform === 'win32' ||
    count === 0 ||
    buildContext.getStore() ||
    (live(env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER) &&
      (Number(env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER) !== process.pid || activeBuilds === 0))
  )
    return fn()
  const base = number(env, 'VIDEORC_SMOKE_LOCK_PORT', 47870)
  if (base < 1 || base + count > 65535) throw new Error('Invalid smoke build slot port range')
  const lock = await acquirePorts({
    ports: Array.from({ length: count }, (_, i) => base + i + 1),
    waitMs: number(env, 'VIDEORC_SMOKE_BUILD_SLOT_WAIT_MS', 3600000),
    pollMs,
    log,
    label: 'smoke:build-slot',
    waitKnob: 'VIDEORC_SMOKE_BUILD_SLOT_WAIT_MS',
    queue: true,
    env
  })
  if (activeBuilds++ === 0) previousBuildHolder = process.env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER
  process.env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER = String(process.pid)
  try {
    return await buildContext.run(true, fn)
  } finally {
    if (--activeBuilds === 0) {
      if (previousBuildHolder === undefined) delete process.env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER
      else process.env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER = previousBuildHolder
    }
    await lock.release()
  }
}
export function parseDarwinMemory(pressure, free, swap) {
  const level = Number(String(pressure).trim())
  const freePercent = Number(String(free).trim())
  if (![1, 2, 4].includes(level) || !Number.isFinite(freePercent))
    throw new Error('Invalid macOS memory pressure output')
  const match = String(swap).match(/total\s*=\s*(\S+).*used\s*=\s*(\S+)/)
  return {
    level,
    freePercent,
    busy: level >= 2,
    pressure: level >= 4 ? 'critical' : level >= 2 ? 'warning' : 'normal',
    swap: match ? `${match[2]} of ${match[1]}` : 'unknown'
  }
}
export function parseAvailableMemory(available, total) {
  if (!Number.isFinite(available) || !Number.isFinite(total) || total <= 0)
    throw new Error('Invalid host memory output')
  const freePercent = (available / total) * 100
  return { freePercent, busy: freePercent < 10, pressure: freePercent < 10 ? 'warning' : 'normal' }
}
export function parseLinuxMemory(text) {
  return parseAvailableMemory(
    Number(text.match(/^MemAvailable:\s+(\d+)/m)?.[1]),
    Number(text.match(/^MemTotal:\s+(\d+)/m)?.[1])
  )
}
export function readHostMemoryPressure({ platform = process.platform } = {}) {
  if (platform === 'darwin') {
    const sysctl = (name) =>
      execFileSync('sysctl', ['-n', name], { encoding: 'utf8', timeout: 5000 })
    return parseDarwinMemory(
      sysctl('kern.memorystatus_vm_pressure_level'),
      sysctl('kern.memorystatus_level'),
      sysctl('vm.swapusage')
    )
  }
  if (platform === 'linux') return parseLinuxMemory(readFileSync('/proc/meminfo', 'utf8'))
  return parseAvailableMemory(os.freemem(), os.totalmem())
}
function topProcesses() {
  if (process.platform === 'win32') return ''
  try {
    return (
      '\nTop processes by RSS (KiB, pid, command):\n' +
      execFileSync('ps', ['-axo', 'rss=,pid=,comm='], { encoding: 'utf8', timeout: 5000 })
        .trim()
        .split('\n')
        .sort((a, b) => parseInt(b) - parseInt(a))
        .slice(0, 5)
        .join('\n')
    )
  } catch {
    return '\nTop processes unavailable.'
  }
}
export async function waitForHostMemory({
  log = console.error,
  env = process.env,
  read = readHostMemoryPressure,
  pollMs = 15000
} = {}) {
  if (env.VIDEORC_SMOKE_MEMORY_CHECK === '0') return
  const waitMs = number(env, 'VIDEORC_SMOKE_MEMORY_WAIT_MS', 600000)
  const start = Date.now()
  for (;;) {
    const state = await read()
    if (!state.busy) return
    const message = `Host busy: memory pressure ${state.pressure} (free ${Math.round(state.freePercent)}%${state.swap ? `, swap ${state.swap}` : ''})`
    log(`[smoke:memory] ${message}`)
    if (env.CI === 'true') return
    if (Date.now() - start >= waitMs)
      throw new Error(`${message}; adjust VIDEORC_SMOKE_MEMORY_WAIT_MS${topProcesses()}`)
    await delay(Math.min(pollMs, Math.max(1, waitMs - (Date.now() - start))))
  }
}

// 2026-11-04: a local release build started mid-stream (load 3 → 24 on 10 cores) and the
// owner's live stream stalled for two minutes with up to 12 s of silent audio. Heavy host
// work waits while this machine streams to a real ingest. A smoke's loopback RTMP sink is
// not a live stream, so smokes never wait on each other.
const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '[::1]'])
export function liveStreamPids(psOutput) {
  const pids = []
  for (const line of String(psOutput).split('\n')) {
    const match = line.match(/^\s*(\d+)\s+(.+)$/)
    if (!match) continue
    const [, pid, command] = match
    // The program itself must be ffmpeg: a shell whose script merely mentions one is not.
    if (!/^(\S*\/)?ffmpeg(\.exe)?\s/.test(command) || !/\bflv\b/.test(command)) continue
    const hosts = [...command.matchAll(/rtmps?:\/\/(\[[^\]]*\]|[^/:\s|\]]+)/gi)].map((host) =>
      host[1].toLowerCase()
    )
    if (hosts.some((host) => !LOOPBACK_HOSTS.has(host))) pids.push(Number(pid))
  }
  return pids
}
// 2026-11-19: a cloud talk show has no local ffmpeg push (the room publishes over WebRTC and
// the runner encodes in the cloud), so the scan above never saw one, and agent builds and
// tests ran through the owner's show at a 15-minute load of 38 on 10 cores. The installed
// app also writes `on-air.json` in its data folder while a livestream, local or cloud, is on
// air (apps/desktop/src/main/on-air-marker.ts). Only the installed app's folder counts:
// smoke apps run on isolated profiles, so smokes still never wait on each other. A marker
// whose pid is gone (a crash) holds nothing back.
export function installedAppOnAirMarkerPath({
  env = process.env,
  platform = process.platform,
  home = os.homedir()
} = {}) {
  if (env.VIDEORC_ON_AIR_MARKER) return env.VIDEORC_ON_AIR_MARKER
  if (platform === 'darwin')
    // A macOS path whatever runs this (tests run on Windows CI too): POSIX joins.
    return posix.join(home, 'Library', 'Application Support', 'Videorc', 'on-air.json')
  return null
}
export function onAirMarkerPid(text, isLive = live) {
  let marker
  try {
    marker = JSON.parse(text)
  } catch {
    return null
  }
  const pid = marker?.onAir === true ? Number(marker.pid) : Number.NaN
  return Number.isInteger(pid) && pid > 0 && isLive(pid) ? pid : null
}
export function readOnAirMarkerPids(options = {}) {
  const path = installedAppOnAirMarkerPath(options)
  if (!path) return []
  let text
  try {
    text = readFileSync(path, 'utf8')
  } catch {
    return []
  }
  const pid = onAirMarkerPid(text)
  return pid === null ? [] : [pid]
}
/** Every Videorc pid that is live on this machine: a local push, or the app's marker. */
export function readVideorcLivePids() {
  return [...new Set([...readLiveStreamPids(), ...readOnAirMarkerPids()])]
}
export function readLiveStreamPids() {
  // `-A`, never `-e`: on macOS `-e` prints every process environment.
  return liveStreamPids(
    execFileSync('ps', ['-A', '-ww', '-o', 'pid=,command='], {
      encoding: 'utf8',
      timeout: 5000,
      maxBuffer: 32 * 1024 * 1024
    })
  )
}
export async function waitWhileVideorcLive({
  log = console.error,
  env = process.env,
  platform = process.platform,
  read = readVideorcLivePids,
  pollMs = 30000,
  noticeMs = 300000
} = {}) {
  if (platform === 'win32' || env.CI === 'true' || env.VIDEORC_BUILD_WHILE_LIVE === '1') return
  let noticedAt
  for (;;) {
    let pids
    try {
      pids = await read()
    } catch {
      return // A failed scan never holds work back.
    }
    if (pids.length === 0) return
    if (noticedAt === undefined || Date.now() - noticedAt >= noticeMs) {
      log(
        `[host:live] Videorc is live on this machine (pid ${pids.join(', ')}); heavy builds and app smokes wait until the stream ends so it keeps the CPU. VIDEORC_BUILD_WHILE_LIVE=1 skips the wait.`
      )
      noticedAt = Date.now()
    }
    await delay(pollMs)
  }
}
/** Where the plan 260 sentinel keeps its backend-test requests (override: VIDEORC_SENTINEL_REQUESTS_DIR). */
export const DEFAULT_SENTINEL_REQUESTS_DIR = join(
  os.homedir(),
  'cloud-test/reports/2026-11-23-plan-260/sentinel/backend-requests'
)
/**
 * Live pids of lane backend-test requests that wait for the exclusive admission, which starts only
 * when no cargo or rustc runs anywhere. A request whose pid is dead (a stale file) is ignored,
 * as is a missing folder (CI, another machine).
 */
// `ps -o <field>=` for a pid: the trimmed output (empty when ps ran and knows no such process), or null when ps
// itself is unavailable (Windows has none; a stripped PATH has none): then there is no extra information.
const psField = (pid, field) => {
  try {
    return execFileSync('ps', ['-o', `${field}=`, '-p', String(pid)], {
      encoding: 'utf8',
      timeout: 5000,
      stdio: ['ignore', 'pipe', 'ignore']
    }).trim()
  } catch (error) {
    return error?.code === 'ENOENT' || error?.code === 'EACCES' ? null : ''
  }
}
/**
 * Is the process behind a sentinel request really there? `kill(pid, 0)` alone is not enough: it also
 * succeeds for a zombie (a killed process whose parent has not reaped it yet, which can take many
 * minutes) and for a pid the system has since given to an unrelated process. Both make a stale file
 * look like a live waiter and hold every build slot until the cap. EPERM still counts as alive.
 */
export function sentinelPidAlive(
  pid,
  request = {},
  { run = psField, isLive = live, platform = process.platform } = {}
) {
  if (!isLive(pid)) return false
  // The zombie and recycled-pid checks are POSIX only: Windows has no ps, and there kill(pid, 0) is all there is.
  if (platform === 'win32') return true
  const stat = run(pid, 'stat')
  if (stat === null) return true // ps is unavailable: keep what kill(pid, 0) said
  if (stat === '' || stat.startsWith('Z')) return false // gone between the calls, or killed and not reaped
  const started = Date.parse(run(pid, 'lstart') ?? '')
  const savedAt = Date.parse(request?.time)
  // The request file is saved after the process starts: a process that started later than the file's last
  // save (with a little slack) is another process that got the pid.
  if (Number.isFinite(started) && Number.isFinite(savedAt) && started > savedAt + 5000) return false
  return true
}
export function readSentinelWaiters({
  dir = DEFAULT_SENTINEL_REQUESTS_DIR,
  isLive = sentinelPidAlive,
  readDir = readdirSync,
  readFile = (path) => readFileSync(path, 'utf8')
} = {}) {
  let names
  try {
    names = readDir(dir)
  } catch {
    return []
  }
  const waiters = []
  for (const name of names) {
    if (!name.endsWith('-result.json')) continue
    try {
      const request = JSON.parse(readFile(join(dir, name)))
      const pid = Number(request?.pid)
      // The nightly suite waits for a quiet Mac on its own terms: lane builds never yield to it (a nightly that
      // waits for a gap would otherwise stall the whole night shift). Lane requests still win.
      if (String(request?.id ?? name).startsWith('nightly-')) continue
      if (
        request?.status === 'waiting-for-exclusive-admission' &&
        Number.isInteger(pid) &&
        pid > 0 &&
        isLive(pid, request)
      ) {
        waiters.push({ id: String(request.id ?? name), pid })
      }
    } catch {
      // An unreadable or half-written file never holds work back.
    }
  }
  return waiters
}
/**
 * Before a build slot is granted, yield while a sentinel backend request waits for the exclusive
 * admission (it needs a Mac with no compiler running, and slots that never yield starve it).
 * Capped (VIDEORC_SENTINEL_YIELD_MAX_MS, default 30 min); VIDEORC_SENTINEL_YIELD=0 skips it.
 */
export async function waitForSentinelAdmission({
  log = console.error,
  env = process.env,
  platform = process.platform,
  read = () =>
    readSentinelWaiters({
      dir: env.VIDEORC_SENTINEL_REQUESTS_DIR || DEFAULT_SENTINEL_REQUESTS_DIR
    }),
  pollMs = 15000,
  maxMs = number(env, 'VIDEORC_SENTINEL_YIELD_MAX_MS', 30 * 60 * 1000)
} = {}) {
  // VIDEORC_HOLDS_CARGO_SERIAL: the caller (the sentinel's main runner) holds cargo-serial.lock, which the waiting
  // admission needs. Yielding to it would wait for the admission while the admission waits for that lock.
  if (
    platform === 'win32' ||
    env.CI === 'true' ||
    env.VIDEORC_SENTINEL_YIELD === '0' ||
    env.VIDEORC_HOLDS_CARGO_SERIAL === '1'
  )
    return
  const startedAt = Date.now()
  let noticed = false
  for (;;) {
    let waiters
    try {
      waiters = await read()
    } catch {
      return
    }
    if (waiters.length === 0) return
    if (Date.now() - startedAt >= maxMs) {
      log(`[host:sentinel] waited ${Math.round(maxMs / 1000)}s for the sentinel; starting anyway.`)
      return
    }
    if (!noticed) {
      log(
        `[host:sentinel] build slot waits: sentinel backend request ${waiters.map((w) => w.id).join(', ')} waits for a Mac with no compiler running (VIDEORC_SENTINEL_YIELD=0 skips the wait).`
      )
      noticed = true
    }
    await delay(pollMs)
  }
}
export async function withLiveAwareBuildSlot(fn, options = {}) {
  await waitForSentinelAdmission(options)
  await waitWhileVideorcLive(options)
  return withBuildSlot(fn, options)
}
