// A Videorc backend binary run on its own, on a profile the caller names, and
// spoken to over the same WebSocket the apps use. It prints
// `READY {host, port, token, ...}` when it is up (`backend_bootstrap`). Both
// apps (Electron's and the GPUI app's) start this one binary and read the same
// profile, so what one wrote the other must read: that is what the crossover
// proof compares.
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'

const READY_PREFIX = 'READY '

/**
 * Every variable that moves a backend's profile somewhere else. A proof sets all of
 * them (isolated) or none (account): an inherited one must never point a run at
 * another profile or another secrets store. VIDEORC_SECRETS_PATH wins over the
 * database's folder (`secrets.rs`, `secrets_path`), so it is pinned too, and so
 * is VIDEORC_RECORDINGS_DIR: a Library recording a proof seeds must never land in
 * the account's own ~/Movies/Videorc/Recordings.
 */
export const PROFILE_OVERRIDE_KEYS = [
  'VIDEORC_APP_DATA_DIR',
  'VIDEORC_DATABASE_PATH',
  'VIDEORC_USER_DATA_DIR',
  'VIDEORC_SECRETS_PATH',
  'VIDEORC_SECRET_STORE',
  'VIDEORC_RECORDINGS_DIR'
]

// Nothing a proof does is a real install's usage or a stream's email.
const QUIET = {
  VIDEORC_USAGE_STATS: '0',
  VIDEORC_STREAM_REPORT_EMAIL: '0',
  VIDEORC_LIVE_STATUS: '0'
}

/** The variables that point a backend at one profile folder and nothing else. */
export function profileEnv(profileDir, extra = {}) {
  return {
    VIDEORC_APP_DATA_DIR: `${profileDir}/app-data`,
    VIDEORC_DATABASE_PATH: `${profileDir}/app-data/videorc.sqlite3`,
    VIDEORC_USER_DATA_DIR: `${profileDir}/user-data`,
    VIDEORC_SECRETS_PATH: `${profileDir}/app-data/videorc-secrets.json`,
    VIDEORC_SECRET_STORE: 'json-file',
    VIDEORC_RECORDINGS_DIR: `${profileDir}/app-data/recordings`,
    ...QUIET,
    ...extra
  }
}

/**
 * The whole environment a backend (or an app that starts one) runs with: `base`
 * (the caller's own environment) with every profile override removed, then the
 * isolated profile's (`isolated`) or none, so the account's own profile is used
 * (`account`, a clean macOS user account only).
 */
export function backendEnv({ base = process.env, profileMode, profileDir, extra = {} }) {
  const env = { ...base }
  for (const key of PROFILE_OVERRIDE_KEYS) delete env[key]
  if (profileMode === 'isolated') {
    if (!profileDir) throw new Error('an isolated profile needs its folder')
    Object.assign(env, profileEnv(profileDir))
  } else if (profileMode === 'account') {
    Object.assign(env, QUIET)
  } else {
    throw new Error(`unknown profile mode ${JSON.stringify(profileMode)}`)
  }
  return { ...env, ...extra }
}

function abortError(signal) {
  return signal.reason instanceof Error ? signal.reason : new Error('aborted')
}

/**
 * Starts `binary` with exactly `env` (build it with `backendEnv`) and connects to
 * it. Whatever fails after the spawn (no READY line, a READY that is not JSON, a
 * socket that does not open, `signal` aborting) stops the child it started before
 * the promise rejects; a binary that cannot run (ENOENT, EACCES) rejects cleanly.
 */
export async function startBackend({
  binary,
  env,
  timeoutMs = 90_000,
  connectTimeoutMs = 15_000,
  stopTimeoutMs = 15_000,
  log = () => {},
  signal
}) {
  if (!env || typeof env !== 'object') throw new Error('startBackend needs the whole environment')
  if (signal?.aborted) throw abortError(signal)
  const child = spawn(binary, [], { env, stdio: ['ignore', 'pipe', 'pipe'] })
  const lines = []
  let exitInfo = null
  let spawnError = null
  const exited = new Promise((resolve) =>
    child.once('exit', (code, exitSignal) => {
      exitInfo = { code, signal: exitSignal }
      resolve(exitInfo)
    })
  )
  const closed = new Promise((resolve) =>
    child.once('close', (code, exitSignal) => resolve({ code, signal: exitSignal }))
  )
  // Without a listener a failed spawn is an uncaught 'error' event.
  const failedToSpawn = new Promise((resolve) =>
    child.once('error', (error) => {
      spawnError = error
      resolve(error)
    })
  )
  child.stderr.on('error', () => {})
  child.stdout.on('error', () => {})
  createInterface({ input: child.stderr }).on('line', (line) => lines.push(line))
  const sockets = []

  /** Ends this backend (the pid it started) and waits; never anything else. */
  const stop = async () => {
    for (const ws of sockets) {
      try {
        ws.close()
      } catch {
        // already closed
      }
    }
    if (exitInfo || spawnError || child.pid === undefined) return
    child.kill('SIGTERM')
    const done = await Promise.race([
      exited,
      new Promise((resolve) => setTimeout(() => resolve(null), stopTimeoutMs).unref())
    ])
    if (done === null && !exitInfo) {
      child.kill('SIGKILL')
      await exited
    }
  }

  try {
    const ready = await new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error(`${binary} printed no READY line in ${timeoutMs} ms`)),
        timeoutMs
      )
      const fail = (error) => {
        clearTimeout(timer)
        reject(error)
      }
      failedToSpawn.then((error) => fail(new Error(`could not start ${binary}: ${error.message}`)))
      // 'close' comes after the output is drained, so the last lines are in the message.
      closed.then(({ code, signal: exitSignal }) =>
        fail(
          new Error(
            `${binary} exited (${code ?? exitSignal}) before READY:\n${lines.slice(-8).join('\n')}`
          )
        )
      )
      signal?.addEventListener('abort', () => fail(abortError(signal)), { once: true })
      createInterface({ input: child.stdout }).on('line', (line) => {
        lines.push(line)
        if (!line.startsWith(READY_PREFIX)) return
        clearTimeout(timer)
        try {
          resolve(JSON.parse(line.slice(READY_PREFIX.length)))
        } catch (error) {
          reject(new Error(`${binary} printed a READY line that is not JSON: ${error.message}`))
        }
      })
    })
    log(`backend pid ${child.pid} ready on port ${ready.port}`)

    // Two connections, as the app has: the renderer's (settings, devices) and
    // Electron main's, which the backend restricts the account methods to. The
    // proof stands in for both.
    const connect = async (token) => {
      const ws = new WebSocket(
        `ws://${ready.host}:${ready.port}/ws?token=${encodeURIComponent(token)}`
      )
      sockets.push(ws)
      await new Promise((resolve, reject) => {
        const timer = setTimeout(
          () => reject(new Error(`the backend's socket did not open in ${connectTimeoutMs} ms`)),
          connectTimeoutMs
        )
        ws.addEventListener(
          'open',
          () => {
            clearTimeout(timer)
            resolve()
          },
          { once: true }
        )
        ws.addEventListener(
          'error',
          () => {
            clearTimeout(timer)
            reject(new Error('could not connect to the backend'))
          },
          { once: true }
        )
      })
      if (signal?.aborted) throw abortError(signal)
      return ws
    }
    const callOn = (ws, method, params, rpcTimeoutMs) =>
      new Promise((resolve, reject) => {
        const id = `proof-${Date.now()}-${Math.random().toString(16).slice(2)}`
        const timer = setTimeout(() => {
          ws.removeEventListener('message', onMessage)
          reject(new Error(`${method} timed out`))
        }, rpcTimeoutMs)
        const onMessage = (event) => {
          let message
          try {
            message = JSON.parse(event.data)
          } catch {
            return
          }
          if (message.id !== id) return
          clearTimeout(timer)
          ws.removeEventListener('message', onMessage)
          if (message.ok) resolve(message.payload)
          else reject(new Error(message.error?.message ?? `${method} failed`))
        }
        ws.addEventListener('message', onMessage)
        ws.send(JSON.stringify({ id, method, params }))
      })
    const renderer = await connect(ready.token)
    const main = await connect(ready.adminToken)
    return {
      pid: child.pid,
      rpc: (method, params = {}, rpcTimeoutMs = 30_000) =>
        callOn(renderer, method, params, rpcTimeoutMs),
      rpcMain: (method, params = {}, rpcTimeoutMs = 30_000) =>
        callOn(main, method, params, rpcTimeoutMs),
      stderrTail: () => lines.slice(-40),
      stop
    }
  } catch (error) {
    await stop()
    throw error
  }
}
