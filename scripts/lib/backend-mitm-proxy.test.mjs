import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import readline from 'node:readline'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { WebSocket } from 'ws'

import { createMitmControl } from './backend-mitm.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
const proxyScript = join(repoRoot, 'scripts', 'backend-mitm.mjs')
const wsModule = join(repoRoot, 'node_modules', 'ws', 'index.js')

// A stand-in backend: a WebSocket server that answers every RPC with
// `{ echo: method, items: [1, 2] }`, then prints READY as the real one does.
const FAKE_BACKEND = `#!/usr/bin/env node
const { WebSocketServer } = require(${JSON.stringify(wsModule)})
const server = new WebSocketServer({ host: '127.0.0.1', port: 0 }, () => {
  process.stdout.write('READY ' + JSON.stringify({ host: '127.0.0.1', port: server.address().port }) + '\\n')
})
server.on('connection', (socket) => socket.on('message', (data) => {
  const message = JSON.parse(String(data))
  socket.send(JSON.stringify({ id: message.id, ok: true, payload: { echo: message.method, items: [1, 2] } }))
}))
process.on('SIGTERM', () => process.exit(0))
`

async function freePort() {
  return new Promise((done, fail) => {
    const server = net.createServer()
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => done(port))
    })
    server.on('error', fail)
  })
}

test(
  'the proxy forwards, answers overrides, patches, delays and pushes events',
  // The stand-in backend runs by its shebang, as the app spawns the proxy's.
  { skip: process.platform === 'win32' ? 'a shebang backend is POSIX only' : false },
  async (t) => {
    const dir = mkdtempSync(join(tmpdir(), 'backend-mitm-'))
    const backend = join(dir, 'fake-backend.cjs')
    writeFileSync(backend, FAKE_BACKEND)
    chmodSync(backend, 0o755)
    const controlPort = await freePort()
    const proxy = spawn(process.execPath, [proxyScript], {
      env: {
        ...process.env,
        VIDEORC_REAL_BACKEND: backend,
        VIDEORC_MITM_CONTROL_PORT: String(controlPort)
      },
      stdio: ['ignore', 'pipe', 'inherit']
    })
    t.after(() => {
      proxy.kill('SIGTERM')
      rmSync(dir, { recursive: true, force: true })
    })
    const ready = await new Promise((done, fail) => {
      proxy.once('exit', (code) => fail(new Error(`the proxy exited ${code}`)))
      readline.createInterface({ input: proxy.stdout }).on('line', (line) => {
        if (line.startsWith('READY ')) done(JSON.parse(line.slice(6)))
      })
    })
    const socket = new WebSocket(`ws://${ready.host}:${ready.port}/`)
    await new Promise((done, fail) => {
      socket.once('open', done)
      socket.once('error', fail)
    })
    t.after(() => socket.close())
    const frames = []
    const waiters = []
    socket.on('message', (data) => {
      const frame = JSON.parse(String(data))
      frames.push(frame)
      for (const waiter of waiters.splice(0)) waiter()
    })
    const next = (predicate) =>
      new Promise((done) => {
        const look = () => {
          const found = frames.find(predicate)
          if (found) done(found)
          else waiters.push(look)
        }
        look()
      })
    let n = 0
    const call = async (method) => {
      const id = `r${(n += 1)}`
      const sentAt = Date.now()
      socket.send(JSON.stringify({ id, method, params: {} }))
      const reply = await next((frame) => frame.id === id)
      return { reply, ms: Date.now() - sentAt }
    }

    assert.deepEqual((await call('a.list')).reply.payload, { echo: 'a.list', items: [1, 2] })

    const mitm = createMitmControl(controlPort)
    await mitm.set({
      'a.list': { ok: false, error: { code: 'x', message: 'nope' } },
      'b.list': { patch: { items: [] } },
      'c.list': { delayMs: 400 }
    })
    assert.deepEqual((await call('a.list')).reply, {
      id: 'r2',
      ok: false,
      error: { code: 'x', message: 'nope' }
    })
    assert.deepEqual((await call('b.list')).reply.payload, { echo: 'b.list', items: [] })
    const delayed = await call('c.list')
    assert.equal(delayed.reply.payload.echo, 'c.list')
    assert.ok(delayed.ms >= 350, `the reply came after ${delayed.ms} ms`)

    assert.deepEqual(await mitm.push('studio.notice', { title: 'hi' }), { ok: true, sent: 1 })
    assert.deepEqual(await next((frame) => frame.event === 'studio.notice'), {
      event: 'studio.notice',
      payload: { title: 'hi' }
    })

    await mitm.clear()
    assert.equal((await call('a.list')).reply.ok, true)
    await assert.rejects(mitm.set({ 'd.list': { what: 1 } }), /400/)
  }
)
