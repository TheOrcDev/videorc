// A Videorc backend binary run on its own, on a profile the caller names, and
// spoken to over the same WebSocket the apps use. It prints
// `READY {host, port, token, ...}` when it is up (`backend_bootstrap`). Both
// apps (Electron's and the GPUI app's) start this one binary and read the same
// profile, so what one wrote the other must read: that is what the crossover
// proof compares.
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'

const READY_PREFIX = 'READY '

/** The environment that points a backend at one profile folder and nothing else. */
export function profileEnv(profileDir, extra = {}) {
  return {
    VIDEORC_APP_DATA_DIR: `${profileDir}/app-data`,
    VIDEORC_DATABASE_PATH: `${profileDir}/app-data/videorc.sqlite3`,
    VIDEORC_USER_DATA_DIR: `${profileDir}/user-data`,
    // Nothing a proof does is a real install's usage or a stream's email.
    VIDEORC_USAGE_STATS: '0',
    VIDEORC_STREAM_REPORT_EMAIL: '0',
    VIDEORC_LIVE_STATUS: '0',
    ...extra
  }
}

export async function startBackend({ binary, env, timeoutMs = 90_000, log = () => {} }) {
  const child = spawn(binary, [], {
    env: { ...process.env, ...env },
    stdio: ['ignore', 'pipe', 'pipe']
  })
  const lines = []
  createInterface({ input: child.stderr }).on('line', (line) => lines.push(line))
  const exited = new Promise((resolve) =>
    child.once('exit', (code, signal) => resolve({ code, signal }))
  )
  const ready = await new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`${binary} printed no READY line in ${timeoutMs} ms`)),
      timeoutMs
    )
    exited.then(({ code, signal }) => {
      clearTimeout(timer)
      reject(
        new Error(
          `${binary} exited (${code ?? signal}) before READY:\n${lines.slice(-8).join('\n')}`
        )
      )
    })
    createInterface({ input: child.stdout }).on('line', (line) => {
      lines.push(line)
      if (!line.startsWith(READY_PREFIX)) return
      clearTimeout(timer)
      try {
        resolve(JSON.parse(line.slice(READY_PREFIX.length)))
      } catch (error) {
        reject(error)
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
    await new Promise((resolve, reject) => {
      ws.addEventListener('open', resolve, { once: true })
      ws.addEventListener('error', () => reject(new Error('could not connect to the backend')), {
        once: true
      })
    })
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
  const rpc = (method, params = {}, rpcTimeoutMs = 30_000) =>
    callOn(renderer, method, params, rpcTimeoutMs)
  const rpcMain = (method, params = {}, rpcTimeoutMs = 30_000) =>
    callOn(main, method, params, rpcTimeoutMs)

  return {
    pid: child.pid,
    rpc,
    rpcMain,
    stderrTail: () => lines.slice(-40),
    /** Ends this backend (the pid it started) and waits; never anything else. */
    async stop() {
      for (const ws of [renderer, main]) {
        try {
          ws.close()
        } catch {
          // already closed
        }
      }
      child.kill('SIGTERM')
      const done = await Promise.race([
        exited,
        new Promise((resolve) => setTimeout(() => resolve(null), 15_000))
      ])
      if (done === null) {
        child.kill('SIGKILL')
        await exited
      }
    }
  }
}
