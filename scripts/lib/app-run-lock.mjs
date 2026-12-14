// The app-run lock: ONE app-driven run at a time on this Mac.
//
// `~/videorc-app-run.lock` is a DIRECTORY (mkdir is the atomic take) holding
// an `owner` file with one line: `<lane> pid <PID> <ISO time>`. The sentinel's
// scripts, `launch-check-release.mjs` and the gallery write and read the same
// shape (`... pid <N> ...`), so the helper only relies on `pid <N>`.
//
//   const lock = await acquireAppRunLock({ lane: 'cloud-talk-show' })
//   ...                      // released on exit and on SIGINT/SIGTERM/SIGHUP
//   lock.release()
//
// - A lock whose owner PID is dead is stale and is cleared.
// - A lock held by THIS process, or by an ancestor of it (a lane shell that
//   took the lock and runs the smoke), counts as held: nothing waits on
//   itself.
// - Otherwise it waits (default 30 min) and then throws, naming the holder.
// - `requireAppRunLock()` is what launchers call: it refuses to start an app
//   without the lock (and takes it when nobody holds it).
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'

export const DEFAULT_WAIT_MS = 30 * 60 * 1000
export const DEFAULT_POLL_MS = 2_000
// A lock directory with no owner file yet: the taker is between mkdir and
// writeFile. After this long it is a crashed taker's.
export const OWNERLESS_GRACE_MS = 10_000

export function appRunLockPath(env = process.env) {
  return env.VIDEORC_APP_RUN_LOCK_PATH || join(homedir(), 'videorc-app-run.lock')
}

export function formatOwner({ lane, pid, time = new Date() }) {
  const stamp = time instanceof Date ? time.toISOString().replace(/\.\d+Z$/, 'Z') : String(time)
  return `${lane} pid ${pid} ${stamp}\n`
}

/** `{ lane, pid, time }` from an owner line, or null when it names no PID. */
export function parseOwner(text) {
  const line = String(text ?? '')
    .split('\n')
    .find((candidate) => /\bpid (\d+)\b/.test(candidate))
  if (!line) return null
  const match = line.match(/^(.*?)\s*\bpid (\d+)\b\s*(.*)$/)
  if (!match) return null
  return {
    lane: match[1].trim() || 'unknown',
    pid: Number(match[2]),
    time: match[3].trim() || null
  }
}

export function pidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return error.code === 'EPERM'
  }
}

/** This process's parent chain, nearest first (the lane shell that holds the lock). */
export function ancestorPids(start = process.pid, parentOf = defaultParentOf) {
  const chain = []
  let pid = start
  for (let depth = 0; depth < 32; depth += 1) {
    const parent = parentOf(pid)
    if (!Number.isInteger(parent) || parent <= 1 || chain.includes(parent)) break
    chain.push(parent)
    pid = parent
  }
  return chain
}

/**
 * The parent of each process, from `Get-CimInstance Win32_Process` as CSV
 * (`"ProcessId","ParentProcessId"` rows). Windows has no `ps`; a PowerShell
 * snapshot answers the whole chain in one call.
 */
export function parseWindowsProcessTable(csv) {
  const parents = new Map()
  for (const line of String(csv ?? '').split(/\r?\n/)) {
    const match = /^"?(\d+)"?\s*,\s*"?(\d+)"?\s*$/.exec(line.trim())
    if (match) parents.set(Number(match[1]), Number(match[2]))
  }
  return parents
}

/** A parent lookup for the platform: `ps` on POSIX, one PowerShell snapshot on Windows. */
export function parentLookup({ platform = process.platform, execFile = execFileSync } = {}) {
  if (platform === 'win32') {
    let table = null
    return (pid) => {
      try {
        table ??= parseWindowsProcessTable(
          execFile(
            'powershell.exe',
            [
              '-NoProfile',
              '-NonInteractive',
              '-Command',
              'Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId | ConvertTo-Csv -NoTypeInformation'
            ],
            { encoding: 'utf8', timeout: 15_000, windowsHide: true }
          )
        )
        return table.get(pid) ?? NaN
      } catch {
        return NaN
      }
    }
  }
  return (pid) => {
    try {
      return Number(execFile('ps', ['-p', String(pid), '-o', 'ppid='], { encoding: 'utf8' }).trim())
    } catch {
      return NaN
    }
  }
}

function defaultParentOf(pid) {
  return (defaultLookup ??= parentLookup())(pid)
}
let defaultLookup = null

function readOwnerRaw(lockPath) {
  try {
    return readFileSync(join(lockPath, 'owner'), 'utf8')
  } catch {
    return null
  }
}

/** A clearer's mutex older than this is a crashed clearer's: removable. */
export const CLEARING_STALE_MS = 10_000

/** The filesystem calls `clearLockIf` makes (injected by its tests). */
const realFs = {
  mkdir: (path) => mkdirSync(path),
  remove: (path) => rmSync(path, { recursive: true, force: true }),
  read: (path) => {
    try {
      return readFileSync(path, 'utf8')
    } catch {
      return null
    }
  },
  write: (path, text) => writeFileSync(path, text),
  ageMs: (path, now) => {
    try {
      return now() - statSync(path).mtimeMs
    } catch {
      return null
    }
  }
}

/**
 * Clears a lock judged stale, but only the lock that was judged: `expected`
 * is the owner text that was read (null for "no owner file").
 *
 * Reading and then removing is a race (2026-11-29 08:50: the sentinel's live
 * lock removed under it): between the two, another waiter may clear the same
 * stale lock and take it. So clearers serialize on `<lock>.clearing` (an
 * exclusive mkdir) and, under it, read the owner again and remove the lock
 * only if it is still the owner that was judged. This is sound because while
 * the lock directory exists no taker can take it (mkdir fails) and its dead
 * owner never releases it: a stale lock can change hands only through a
 * clearer, and clearers are one at a time. A live lock is never moved or
 * removed.
 *
 * A clearer's mutex names its pid; one older than CLEARING_STALE_MS is a
 * crashed clearer's and is removed, and right before removing the lock the
 * clearer checks the mutex is still its own (two clearers recovering the same
 * crashed mutex never both remove).
 *
 * Returns 'cleared'; 'kept' (the owner is no longer the one judged, or an
 * ownerless lock is no longer past its grace: left alone); 'gone' (no lock);
 * or 'busy' (another clearer is at it: try again).
 *
 * Accepted residual: after a clearer CRASHES holding the mutex, two
 * recoverers can interleave so that one removes a lock a taker made a moment
 * earlier. It needs a clearer crash, two recoverers and a taker within
 * microseconds, and the taker then fails its owner write (ENOENT) rather
 * than two runs holding the lock.
 */
export function clearLockIf(
  lockPath,
  expected,
  {
    fs = realFs,
    now = Date.now,
    pid = process.pid,
    staleMs = CLEARING_STALE_MS,
    ownerlessGraceMs = OWNERLESS_GRACE_MS
  } = {}
) {
  const mutex = `${lockPath}.clearing`
  const mine = `clearer pid ${pid} ${now()}\n`
  const take = () => {
    try {
      fs.mkdir(mutex)
      fs.write(join(mutex, 'owner'), mine)
      return true
    } catch {
      return false
    }
  }
  if (!take()) {
    const age = fs.ageMs(mutex, now)
    if (age === null || age <= staleMs) return 'busy'
    // A crashed clearer's mutex.
    fs.remove(mutex)
    if (!take()) return 'busy'
  }
  try {
    if (fs.ageMs(lockPath, now) === null) return 'gone'
    if (fs.read(join(lockPath, 'owner')) !== expected) return 'kept'
    // Judged ownerless: it must still be old under the mutex. A lock a
    // taker just made (owner not written yet) after another clearer cleared
    // the old one reads ownerless too, but it is fresh: never remove it.
    if (expected === null) {
      const age = fs.ageMs(lockPath, now)
      if (age === null || age <= ownerlessGraceMs) return 'kept'
    }
    if (fs.read(join(mutex, 'owner')) !== mine) return 'busy'
    fs.remove(lockPath)
    return 'cleared'
  } finally {
    if (fs.read(join(mutex, 'owner')) === mine) fs.remove(mutex)
  }
}

function lockAgeMs(lockPath, now) {
  try {
    return now() - statSync(lockPath).mtimeMs
  } catch {
    return 0
  }
}

/**
 * Windows: a lock directory another process is removing while some handle
 * (a waiter's stat, Defender, the indexer) is still open on it stays in
 * STATUS_DELETE_PENDING. stat, read and mkdir on it fail with EPERM until the
 * last handle closes, so it reads as "gone" but can't be made yet. That is a
 * lock still on its way out: wait a poll and try again. On POSIX, EPERM from
 * mkdir is a real permission problem and is thrown.
 *
 * A real Windows permission denial is EPERM too and looks the same, so the
 * wait is bounded: after DELETE_PENDING_GRACE_MS of EPERM in a row the take
 * gives up and says it may be either.
 */
export function isDeletePending(error, platform = process.platform) {
  return platform === 'win32' && error?.code === 'EPERM'
}

/** How long mkdir may keep failing with EPERM on Windows before the take gives up. */
export const DELETE_PENDING_GRACE_MS = 10_000

// What this process holds, for `requireAppRunLock` and the exit hooks.
let held = null
/** Does this process hold the app-run lock it took itself? */
export const appRunLockHeld = () => held !== null
let hooked = false

function installReleaseHooks() {
  if (hooked) return
  hooked = true
  process.on('exit', () => held?.release())
  for (const [signal, code] of [
    ['SIGINT', 130],
    ['SIGTERM', 143],
    ['SIGHUP', 129]
  ]) {
    process.on(signal, () => {
      held?.release()
      process.exit(code)
    })
  }
}

/**
 * Takes the lock, waiting for a live holder. Resolves with `{ lockPath,
 * release, held }` (`held: 'self' | 'ancestor' | 'taken'`).
 * Injection points (`alive`, `ancestors`, `now`, `sleep`, `makeDir`,
 * `writeFile`, `platform`) are for tests.
 */
export async function acquireAppRunLock({
  lane = process.env.VIDEORC_LANE || 'unnamed-lane',
  env = process.env,
  lockPath = appRunLockPath(env),
  timeoutMs = Number(env.VIDEORC_APP_RUN_LOCK_TIMEOUT_MS ?? DEFAULT_WAIT_MS),
  pollMs = DEFAULT_POLL_MS,
  alive = pidAlive,
  ancestors = () => ancestorPids(),
  now = Date.now,
  sleep = (ms) => new Promise((done) => setTimeout(done, ms)),
  onWait = () => {},
  pid = process.pid,
  makeDir = mkdirSync,
  writeFile = writeFileSync,
  platform = process.platform
} = {}) {
  if (held && held.lockPath === lockPath) return { ...held, held: 'self' }
  const deadline = now() + timeoutMs
  let lastWaitNote = Number.NEGATIVE_INFINITY
  // When mkdir started failing with EPERM (Windows delete-pending), or null.
  let epermSince = null
  for (;;) {
    let made = false
    try {
      makeDir(lockPath)
      made = true
    } catch (error) {
      // Only the take itself (mkdir) can meet a lock still being removed. An
      // EPERM from the owner write below is a real error: it throws.
      if (isDeletePending(error, platform)) {
        // The lock is still being removed (it read as cleared or gone a
        // moment ago): held for now, so wait a poll before the next take.
        // Only for a short grace: a real permission denial is EPERM too.
        epermSince ??= now()
        if (now() - epermSince >= DELETE_PENDING_GRACE_MS || now() >= deadline) {
          throw new Error(
            `${lockPath} is still being removed or access denied (EPERM); retried ${Math.round((now() - epermSince) / 1000)} s.`,
            { cause: error }
          )
        }
        if (now() - lastWaitNote >= 60_000) {
          lastWaitNote = now()
          onWait(null)
        }
        await sleep(pollMs)
        continue
      }
      if (error.code !== 'EEXIST') throw error
    }
    epermSince = null
    if (made) {
      const owner = formatOwner({ lane, pid, time: new Date(now()) })
      writeFile(join(lockPath, 'owner'), owner)
      const mine = owner
      const handle = {
        lockPath,
        held: 'taken',
        release() {
          // Only what this process wrote: never a lock somebody else took
          // after a stale clear.
          try {
            if (readFileSync(join(lockPath, 'owner'), 'utf8') === mine) {
              rmSync(lockPath, { recursive: true, force: true })
            }
          } catch {
            /* already gone */
          }
          if (held === handle) held = null
        }
      }
      held = handle
      installReleaseHooks()
      return handle
    }
    const ownerText = readOwnerRaw(lockPath)
    const owner = ownerText === null ? null : parseOwner(ownerText)
    if (owner) {
      if (owner.pid === pid) return { lockPath, held: 'self', release() {} }
      if (alive(owner.pid) && ancestors().includes(owner.pid)) {
        return { lockPath, held: 'ancestor', release() {} }
      }
      if (!alive(owner.pid)) {
        // Stale: its owner died without releasing. Clear that lock only,
        // never one another waiter took meanwhile. Cleared, gone or taken
        // by someone else since the read: read it again before the
        // deadline, so a timeout names who holds it now. Only a clearer
        // busy with it waits a poll.
        if (clearLockIf(lockPath, ownerText, { now }) !== 'busy') continue
        if (now() >= deadline)
          throw new Error(`${lockPath} could not be cleared (stale, pid ${owner.pid} is gone).`)
        await sleep(pollMs)
        continue
      }
    } else if (lockAgeMs(lockPath, now) > OWNERLESS_GRACE_MS) {
      if (clearLockIf(lockPath, ownerText, { now }) !== 'busy') continue
      if (now() >= deadline) throw new Error(`${lockPath} could not be cleared (no owner).`)
      await sleep(pollMs)
      continue
    }
    if (now() >= deadline) {
      const who = owner
        ? `${owner.lane} (pid ${owner.pid}${owner.time ? `, since ${owner.time}` : ''})`
        : 'another run'
      throw new Error(
        `${lockPath} is held by ${who}; waited ${Math.round(timeoutMs / 1000)} s. Try again when it is gone.`
      )
    }
    if (now() - lastWaitNote >= 60_000) {
      lastWaitNote = now()
      onWait(owner)
    }
    await sleep(pollMs)
  }
}

/**
 * What an app launcher calls before it starts an app: the run must hold the
 * lock (taken here when nobody has it). `VIDEORC_APP_RUN_LOCK=off` is the
 * test suites' switch, never a smoke's.
 */
export async function requireAppRunLock(options = {}) {
  const env = options.env ?? process.env
  if (env.VIDEORC_APP_RUN_LOCK === 'off') return { lockPath: null, held: 'off', release() {} }
  return acquireAppRunLock(options)
}
