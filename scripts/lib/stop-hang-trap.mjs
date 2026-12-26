/**
 * Saves what a hung Stop looks like on a hosted Mac, before the engine kills
 * FFmpeg (seen once in about 1,000 stops, 2026-12-26: FFmpeg ignored SIGTERM
 * and its last state was gone with the runner).
 *
 * The launcher hands every app line to `onLine`. A normal Stop ends FFmpeg in
 * under 0.4 s; the engine sends SIGTERM after 3 s and SIGKILL after 6 s. So
 * 1.5 s after a Stop with no FFmpeg exit the trap takes, into
 * `VIDEORC_STOP_HANG_DIR`:
 *   - a one second sample of each FFmpeg the engine started (its threads);
 *   - the files and pipes FFmpeg has open, the pipes the engine has open, and
 *     every process that holds one of FFmpeg's named pipes;
 *   - facts about the unfinished recording: its size, its container's parts,
 *     each track's last moment, and whether FFmpeg reads it to the end.
 *
 * This repository is public, so anyone can download a run's artifacts. The
 * trap therefore runs only on GitHub's own Macs, never with real cameras or
 * microphones. It never saves the recording itself, a command line, an
 * environment, a socket or the app's log (those can carry stream keys and the
 * launch's own tokens), and it replaces user names and home folders. A job
 * uploads the folder with `retention-days: 3`.
 */
import { execFile } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir, userInfo } from 'node:os'
import { basename, extname, join } from 'node:path'

import { realDevicesAllowed } from './smoke-fixture-devices.mjs'
import { recordingFacts } from './stop-hang-recording.mjs'

export const STOP_HANG_DIR_ENV = 'VIDEORC_STOP_HANG_DIR'
/** Well past a normal Stop, and early enough to finish before SIGTERM. */
export const STOP_HANG_AFTER_MS = 1_500
const MAX_TRAPS_PER_LAUNCH = 3
const MAX_RECORDING_BYTES = 200 * 1024 * 1024
const ESCAPES = new RegExp(`${String.fromCharCode(27)}\\[[0-9;]*m`, 'g')
const STOP_MARK =
  /recording timeline mark kind="stop" session="([0-9a-f-]{36})" phase="(stopping-published|ffmpeg-exit|terminal)"/
const ENGINE_PID =
  /Backend generation \d+ spawned as pid (\d+)|\[smoke\] backend-ready .*"pid":(\d+)/

/** Why the trap stays off here, or null. */
export function stopHangTrapRefusal(env = process.env, platform = process.platform) {
  if (!env[STOP_HANG_DIR_ENV]) return `${STOP_HANG_DIR_ENV} is not set`
  if (platform !== 'darwin') return 'not a Mac'
  if (env.GITHUB_ACTIONS !== 'true' || env.RUNNER_ENVIRONMENT !== 'github-hosted')
    return 'not a GitHub-hosted runner'
  if (realDevicesAllowed(env)) return 'this run may open a real camera or microphone'
  return null
}

/** `ps -axo pid=,ppid=,comm=`: the FFmpeg processes `enginePid` started. */
export function ffmpegChildren(psText, enginePid) {
  return psText
    .split('\n')
    .map((line) => line.match(/^\s*(\d+)\s+(\d+)\s+(.+?)\s*$/))
    .filter((row) => row && Number(row[2]) === enginePid && /^ffmpeg/.test(basename(row[3])))
    .map((row) => Number(row[1]))
}

/** `lsof -F pcfatn` as rows; one row per open file. */
export function parseLsof(text) {
  const rows = []
  let owner = {}
  let row = null
  for (const line of text.split('\n')) {
    const value = line.slice(1)
    if (line[0] === 'p') owner = { pid: Number(value), command: '' }
    else if (line[0] === 'c') owner.command = value
    else if (line[0] === 'f')
      rows.push((row = { ...owner, fd: value, access: '', type: '', name: '' }))
    else if (row && line[0] === 'a') row.access = value.trim()
    else if (row && line[0] === 't') row.type = value
    else if (row && line[0] === 'n') row.name = value
  }
  return rows
}

const isPipe = (row) => row.type === 'FIFO' || row.type === 'PIPE'
/** Never sockets: their names are addresses. */
export const pipesOf = (rows) => rows.filter(isPipe)
export const filesAndPipesOf = (rows) =>
  rows.filter((row) => isPipe(row) || (/^\d/.test(row.fd) && ['REG', 'CHR'].includes(row.type)))

/** The recording FFmpeg still writes: never the Clips ring's segments. */
export const unfinishedRecordings = (rows) =>
  rows
    .filter((row) => row.type === 'REG' && ['w', 'u'].includes(row.access))
    .map((row) => row.name)
    .filter((path) => ['.mkv', '.mp4'].includes(extname(path)))

/** Home folders and the user's name, out of everything that is saved. */
export function withoutUser(text, user = userInfo().username) {
  const name = user.replace(/[^\w-]/g, '\\$&')
  return text
    .replace(/\/(Users|home)\/[^/\s"]+/g, '/$1/user')
    .replace(new RegExp(`(?<![\\w-])${name}(?![\\w-])`, 'g'), 'user')
}

function runTool(command, args, timeout = 4_000) {
  return new Promise((done) => {
    const options = { timeout, maxBuffer: 32 * 1024 * 1024 }
    execFile(command, args, options, (error, stdout, stderr) =>
      done({ ok: !error, code: error ? (error.code ?? 'failed') : 0, stdout, stderr })
    )
  })
}

/** Null where the trap must stay off. `dispose` when the app has closed. */
export function createStopHangTrap({
  env = process.env,
  platform = process.platform,
  log = () => {},
  run = runTool,
  afterMs = STOP_HANG_AFTER_MS
} = {}) {
  if (stopHangTrapRefusal(env, platform)) return null
  const waiting = new Map()
  const taken = []
  let enginePid = null

  const clear = (session) => {
    clearTimeout(waiting.get(session))
    waiting.delete(session)
  }

  async function take(session, stoppedAt) {
    const sinceStop = () => Math.round(performance.now() - stoppedAt)
    const dir = join(env[STOP_HANG_DIR_ENV], `stop-${session}`)
    const facts = { session, afterStopMs: { began: sinceStop() }, ffmpeg: [], recordings: [] }
    const save = (name, text) => writeFileSync(join(dir, name), withoutUser(text))
    const saveFacts = () => save('facts.json', JSON.stringify(facts, null, 2))

    mkdirSync(dir, { recursive: true })
    const ps = await run('/bin/ps', ['-axo', 'pid=,ppid=,comm='])
    const pids = enginePid ? ffmpegChildren(ps.stdout, enginePid) : []
    if (pids.length === 0) {
      facts.note = enginePid ? 'the engine has no FFmpeg any more' : 'the engine pid is not known'
      return saveFacts()
    }

    const [lists, ...samples] = await Promise.all([
      run('/usr/sbin/lsof', ['-n', '-P', '-F', 'pcfatn', '-p', [enginePid, ...pids].join(',')]),
      ...pids.map(async (pid) => {
        const args = [String(pid), '1', '10', '-mayDie', '-file', '/dev/stdout']
        // A signed FFmpeg can only be sampled by root; hosted Macs allow it.
        const root = await run('/usr/bin/sudo', ['-n', '/usr/bin/sample', ...args])
        return root.ok && root.stdout ? root : run('/usr/bin/sample', args)
      })
    ])
    facts.afterStopMs.sampled = sinceStop()
    pids.forEach((pid, at) => {
      const { ok, code, stdout } = samples[at]
      save(`ffmpeg-${pid}-sample.txt`, stdout)
      facts.ffmpeg.push({ pid, sampled: ok && stdout.length > 0, code })
    })

    const rows = parseLsof(lists.stdout)
    const ofFfmpeg = rows.filter((row) => pids.includes(row.pid))
    // The recording as it is before the kill. The copy never leaves the runner.
    const copyDir = mkdtempSync(join(tmpdir(), 'videorc-stop-hang-copy-'))
    try {
      const copies = []
      for (const path of new Set(unfinishedRecordings(ofFfmpeg))) {
        const recording = { type: extname(path), bytes: statSync(path).size }
        facts.recordings.push(recording)
        if (recording.bytes > MAX_RECORDING_BYTES) continue
        const copy = join(copyDir, `${copies.length}${recording.type}`)
        copyFileSync(path, copy)
        copies.push({ copy, recording })
      }
      facts.afterStopMs.recordingCopied = sinceStop()

      const named = new Set(pipesOf(ofFfmpeg).map((row) => row.name))
      const paths = [...named].filter((name) => name.startsWith('/'))
      const holders = paths.length
        ? await run('/usr/sbin/lsof', ['-n', '-P', '-F', 'pcfatn', '--', ...paths])
        : { stdout: '' }
      const open = {
        ffmpeg: filesAndPipesOf(ofFfmpeg),
        engine: pipesOf(rows.filter((row) => row.pid === enginePid)),
        whoHoldsFfmpegsNamedPipes: pipesOf(parseLsof(holders.stdout))
      }
      save('open-files.json', JSON.stringify(open, null, 2))
      facts.afterStopMs.done = sinceStop()
      // Before the slower reading below: the smoke may end meanwhile.
      saveFacts()

      const ffmpeg = env.VIDEORC_SMOKE_FFMPEG_PATH || 'ffmpeg'
      const ffprobe = env.VIDEORC_SMOKE_FFPROBE_PATH || 'ffprobe'
      for (const { copy, recording } of copies)
        Object.assign(recording, await recordingFacts(copy, { run, ffmpeg, ffprobe }))
      saveFacts()
    } finally {
      rmSync(copyDir, { recursive: true, force: true })
    }
    log(`[smoke:stop-hang] FFmpeg still runs after Stop; saved ${dir}`)
  }

  return {
    onLine(raw) {
      const line = raw.replace(ESCAPES, '')
      const engine = line.match(ENGINE_PID)
      if (engine) enginePid = Number(engine[1] ?? engine[2])
      const mark = line.match(STOP_MARK)
      if (!mark) return
      const [, session, phase] = mark
      clear(session)
      if (phase !== 'stopping-published' || taken.length >= MAX_TRAPS_PER_LAUNCH) return
      const stoppedAt = performance.now()
      const timer = setTimeout(() => {
        waiting.delete(session)
        // A trap that fails must never change the smoke's own result.
        taken.push(
          take(session, stoppedAt).catch((error) =>
            log(`[smoke:stop-hang] could not save the hung Stop: ${error?.message ?? error}`)
          )
        )
      }, afterMs)
      waiting.set(session, timer)
    },
    async dispose() {
      for (const session of [...waiting.keys()]) clear(session)
      await Promise.all(taken)
    }
  }
}
