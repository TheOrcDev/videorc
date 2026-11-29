// Plan 260 S4.M1 (review 2026-11-28, B3; owner R5: the opt-in beta waits for
// it): a crash of the GPUI app must not end the take or the stream. The smoke
// (`scripts/smoke-gpui-app-crash-survival.mjs`) kills only the app's PID
// mid-take, relaunches it, and judges the run here. Everything below is pure
// except `startByteTimelineTap`, a TCP tap that timestamps the bytes the
// publisher sends so the receiver's gap across the crash can be measured.

import { connect as netConnect, createServer as createNetServer } from 'node:net'

/**
 * The gaps, in causal order: the first one usually explains the rest. A run
 * passes with none.
 */
export const CRASH_SURVIVAL_GAPS = Object.freeze([
  'app-did-not-show-the-session',
  'backend-exited-with-the-app',
  'stream-gap-over-budget',
  'relaunch-did-not-adopt-the-backend',
  'relaunch-does-not-show-the-session',
  'stop-not-through-the-app',
  'take-not-playable'
])

/** The session phases a Studio that shows a running take or stream reports. */
export const RUNNING_PHASES = Object.freeze(['recording', 'streaming', 'live', 'running'])

/**
 * The largest silence in the publisher's bytes between `fromMs` and
 * `untilMs`: from `fromMs` to the first arrival, between arrivals, and from
 * the last arrival to `untilMs`. `arrivals` are `{ atMs }`, any order.
 */
export function largestByteGap(arrivals, { fromMs, untilMs }) {
  if (!(untilMs >= fromMs)) throw new Error('largestByteGap needs fromMs <= untilMs')
  const times = arrivals
    .map((arrival) => arrival.atMs)
    .filter((atMs) => atMs >= fromMs && atMs <= untilMs)
    .sort((left, right) => left - right)
  let gap = { gapMs: 0, startMs: fromMs, endMs: fromMs }
  let previous = fromMs
  for (const atMs of [...times, untilMs]) {
    if (atMs - previous > gap.gapMs)
      gap = { gapMs: atMs - previous, startMs: previous, endMs: atMs }
    previous = atMs
  }
  return gap
}

/**
 * Whether `studio-state` shows a running take or stream: with `sessionId`,
 * that very session. The Clips replay ring (`status.replayOnly`) is never the
 * session: a relaunched app starts its own ring, which reads as "recording"
 * with another session id.
 */
export function studioShowsSession(state, sessionId = null) {
  if (!state || typeof state !== 'object') return false
  const phase = String(state.phase ?? '').toLowerCase()
  const status = state.status && typeof state.status === 'object' ? state.status : {}
  const statusState = String(status.state ?? '').toLowerCase()
  if (!RUNNING_PHASES.includes(phase) && !RUNNING_PHASES.includes(statusState)) return false
  if (status.replayOnly === true) return false
  return sessionId == null || status.sessionId === sessionId
}

/** What `studio-state` shows instead of the session, for a gap's detail. */
function shownInstead(state) {
  const status = state?.status ?? {}
  if (status.replayOnly === true) return `its own Clips replay ring (session ${status.sessionId})`
  const phase = `phase ${JSON.stringify(state?.phase ?? null)}`
  return status.sessionId ? `${phase}, session ${status.sessionId}` : phase
}

/** The backend PID `studio-state` says the app is connected to, or null. */
export function studioBackendPid(state) {
  const pid = state?.connection?.state === 'connected' ? state.connection.pid : null
  return Number.isSafeInteger(pid) && pid > 1 ? pid : null
}

/**
 * The named gaps of one run, from what the smoke observed. Each is
 * `{ name, detail }`; an empty list is a pass.
 *
 * `observed`:
 * - `session`: `{ id }`, the take and stream the smoke started.
 * - `beforeCrash`: `{ studioState }`, the app's own view before the kill.
 * - `backend`: `{ pid, aliveAfterMs, exitedAtMs }`: how long the backend the
 *   app started lived after the app's SIGKILL (`exitedAtMs` null while alive
 *   at the end of the watch); `watchMs` the watch's length.
 * - `stream`: `{ gapMs, budgetMs, resumed }` across the crash and relaunch.
 * - `relaunch`: `{ studioState }`, or `{ error }` when it did not come up.
 * - `stop`: `{ route: 'app' | 'none', sessionId, error }`: what stopped, and
 *   the session the app showed when it was asked to.
 * - `take`: `{ path, pass, failures }`: whether the file is playable.
 */
export function crashSurvivalGaps(observed) {
  const gaps = []
  const add = (name, detail) => gaps.push({ name, detail })
  const sessionId = observed.session?.id ?? null
  const before = observed.beforeCrash?.studioState
  if (!studioShowsSession(before, sessionId)) {
    add('app-did-not-show-the-session', `before the crash the app showed ${shownInstead(before)}`)
  }
  const backend = observed.backend ?? {}
  if (backend.exitedAtMs != null) {
    add(
      'backend-exited-with-the-app',
      `backend ${backend.pid} exited ${Math.round(backend.aliveAfterMs)} ms after the app was killed (watched ${backend.watchMs} ms)`
    )
  }
  const stream = observed.stream ?? {}
  if (!stream.resumed) {
    add('stream-gap-over-budget', 'no publisher bytes reached the receiver after the crash')
  } else if (stream.gapMs > stream.budgetMs) {
    add(
      'stream-gap-over-budget',
      `the receiver got no bytes for ${Math.round(stream.gapMs)} ms (budget ${stream.budgetMs} ms)`
    )
  }
  const relaunch = observed.relaunch ?? {}
  const relaunchPid = studioBackendPid(relaunch.studioState)
  if (relaunch.error) {
    add(
      'relaunch-did-not-adopt-the-backend',
      `the relaunched app did not come up: ${relaunch.error}`
    )
  } else if (relaunchPid !== backend.pid) {
    add(
      'relaunch-did-not-adopt-the-backend',
      `the relaunched app is connected to backend ${relaunchPid}, not the session's backend ${backend.pid}`
    )
  }
  if (!relaunch.error && !studioShowsSession(relaunch.studioState, sessionId)) {
    add(
      'relaunch-does-not-show-the-session',
      `the relaunched app shows ${shownInstead(relaunch.studioState)}, not session ${sessionId}`
    )
  }
  const stop = observed.stop ?? {}
  const stoppedTheSession = stop.route === 'app' && !stop.error && stop.sessionId === sessionId
  if (!stoppedTheSession) {
    add(
      'stop-not-through-the-app',
      stop.error
        ? `the app's Stop failed: ${stop.error}`
        : stop.route === 'app'
          ? `the app's Stop ended session ${stop.sessionId ?? 'none'}, not ${sessionId}`
          : `stopped through ${stop.route ?? 'nothing'}`
    )
  }
  const take = observed.take ?? {}
  if (!take.pass || !stoppedTheSession) {
    const facts = take.path
      ? `${take.path}${take.pass ? ' is playable' : `: ${(take.failures ?? []).join('; ') || 'not playable'}`}`
      : 'no take file was found'
    add(
      'take-not-playable',
      take.pass ? `${facts}, but no Stop through the app finalized it` : facts
    )
  }
  return gaps
}

/** One line per gap, for the smoke's failure message. */
export function formatCrashSurvivalGaps(gaps) {
  return gaps.map((gap) => `GAP ${gap.name}: ${gap.detail}`).join('\n')
}

/**
 * A TCP tap in front of a local RTMP receiver that forwards both ways and
 * timestamps every chunk the publisher sends: `arrivals` holds
 * `{ atMs, conn, bytes }`, `connections` holds `{ conn, openedAtMs, closedAtMs }`.
 */
export function startByteTimelineTap({ listenPort, targetPort, now = Date.now }) {
  const arrivals = []
  const connections = []
  const sockets = new Set()
  let counter = 0
  const server = createNetServer((client) => {
    counter += 1
    const record = { conn: counter, openedAtMs: now(), closedAtMs: null }
    connections.push(record)
    const upstream = netConnect({ host: '127.0.0.1', port: targetPort })
    sockets.add(client)
    sockets.add(upstream)
    const finish = () => {
      if (record.closedAtMs == null) record.closedAtMs = now()
      client.destroy()
      upstream.destroy()
      sockets.delete(client)
      sockets.delete(upstream)
    }
    client.on('data', (chunk) => {
      arrivals.push({ atMs: now(), conn: record.conn, bytes: chunk.length })
      if (!upstream.write(chunk)) client.pause()
    })
    upstream.on('drain', () => client.resume())
    upstream.on('data', (chunk) => {
      if (!client.write(chunk)) upstream.pause()
    })
    client.on('drain', () => upstream.resume())
    for (const socket of [client, upstream]) {
      socket.on('error', finish)
      socket.on('close', finish)
    }
    client.on('end', () => upstream.end())
  })
  return new Promise((resolveStart, rejectStart) => {
    server.once('error', rejectStart)
    server.listen(listenPort, '127.0.0.1', () => {
      server.off('error', rejectStart)
      resolveStart({
        arrivals,
        connections,
        port: server.address().port,
        close: () =>
          new Promise((resolveClose) => {
            for (const socket of sockets) socket.destroy()
            server.close(() => resolveClose())
          })
      })
    })
  })
}

/**
 * Where the smoke runs: macOS, Linux and Windows. Node's
 * `process.kill(pid, 'SIGKILL')` is a SIGKILL on POSIX and `TerminateProcess`
 * on Windows, the same hard kill a crash is; nothing here needs `ps`,
 * signals beyond that, or process groups (the launcher's stop is
 * `taskkill /PID <pid> /T /F` on Windows, #2665).
 */
export const CRASH_SMOKE_PLATFORMS = Object.freeze(['darwin', 'linux', 'win32'])

/** What the hard kill is called on `platform`, for the log and the report. */
export function hardKillName(platform = process.platform) {
  return platform === 'win32' ? 'TerminateProcess' : 'SIGKILL'
}

/**
 * Whether the 1-minute load average means anything on `platform`: Windows has
 * none (`os.loadavg()` is always zeros there), so the load gate is skipped and
 * the run says so instead of passing a meaningless check.
 */
export function loadGateApplies(platform = process.platform) {
  return platform !== 'win32'
}
