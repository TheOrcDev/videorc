#!/usr/bin/env node
// The input harness's backend proxy (plan 260, Linux switch step 2): forces
// a state (an error, an empty list, a loading reply, a pushed event) without
// a real account or service. The GPUI app starts it in place of its backend:
//
//   Videorc --backend scripts/backend-mitm.mjs --workspace <repo>
//
// with VIDEORC_REAL_BACKEND (the real videorc-backend binary) and
// VIDEORC_MITM_CONTROL_PORT (the local control port) set. What it forwards
// and what it answers itself: `scripts/lib/backend-mitm.mjs`.
// VIDEORC_MITM_INIT_OVERRIDES (JSON `{ method: override }`) applies from the
// first frame, for a state the app reads at launch.

import { spawn } from 'node:child_process'
import http from 'node:http'
import readline from 'node:readline'

import { WebSocket, WebSocketServer } from 'ws'

import { patchBackendFrame, routeAppFrame, validateOverride } from './lib/backend-mitm.mjs'

const realBackend = process.env.VIDEORC_REAL_BACKEND
const controlPort = Number(process.env.VIDEORC_MITM_CONTROL_PORT || '0')
if (!realBackend) {
  console.error('[backend-mitm] VIDEORC_REAL_BACKEND names the real videorc-backend binary.')
  process.exit(2)
}

const overrides = new Map()
if (process.env.VIDEORC_MITM_INIT_OVERRIDES) {
  for (const [method, spec] of Object.entries(
    JSON.parse(process.env.VIDEORC_MITM_INIT_OVERRIDES)
  )) {
    overrides.set(method, validateOverride(method, spec))
  }
}
const appSockets = new Set()
const servers = []

// On Windows the proof starts this file as a NODE_OPTIONS preload (`parity-proof.mjs`); the backend must not
// inherit it.
if (process.env.NODE_OPTIONS?.includes('backend-mitm')) delete process.env.NODE_OPTIONS
const backend = spawn(realBackend, process.argv.slice(2), {
  env: process.env,
  // As the app starts the backend itself (`process.rs`: stdin null).
  stdio: ['ignore', 'pipe', 'inherit']
})

const closeServers = () => {
  for (const server of servers) server.close()
}
for (const signal of ['SIGTERM', 'SIGINT']) {
  process.on(signal, () => {
    backend.kill(signal)
    closeServers()
  })
}
backend.on('exit', (code, signal) => {
  closeServers()
  process.exit(signal ? 1 : (code ?? 0))
})

function proxySocket(appSocket, target, path) {
  appSockets.add(appSocket)
  const pending = new Map()
  const queued = []
  const upstream = new WebSocket(`ws://${target.host}:${target.port}${path}`)
  upstream.on('open', () => {
    for (const frame of queued.splice(0)) upstream.send(frame)
  })
  upstream.on('message', (data, isBinary) => {
    if (appSocket.readyState !== WebSocket.OPEN) return
    if (isBinary) return appSocket.send(data, { binary: true })
    const text = data.toString('utf8')
    let method = null
    try {
      const id = JSON.parse(text)?.id
      if (typeof id === 'string' && pending.has(id)) {
        method = pending.get(id)
        pending.delete(id)
      }
    } catch {}
    appSocket.send(patchBackendFrame(text, method, overrides))
  })
  appSocket.on('message', (data, isBinary) => {
    if (isBinary) {
      if (upstream.readyState === WebSocket.OPEN) upstream.send(data, { binary: true })
      return
    }
    const route = routeAppFrame(data.toString('utf8'), overrides)
    if (route.reply) {
      if (route.delayMs > 0) setTimeout(() => appSocket.send(route.reply), route.delayMs)
      else appSocket.send(route.reply)
      return
    }
    if (route.id) pending.set(route.id, route.method)
    const send = () => {
      if (upstream.readyState === WebSocket.OPEN) upstream.send(route.forward)
      else queued.push(route.forward)
    }
    if (route.delayMs > 0) setTimeout(send, route.delayMs)
    else send()
  })
  const close = () => {
    appSockets.delete(appSocket)
    upstream.close()
    appSocket.close()
  }
  for (const socket of [appSocket, upstream]) {
    socket.on('close', close)
    socket.on('error', close)
  }
}

async function startProxy(target) {
  const proxy = http.createServer((request, response) => {
    const forward = http.request(
      {
        host: target.host,
        port: target.port,
        path: request.url,
        method: request.method,
        headers: { ...request.headers, host: `${target.host}:${target.port}` }
      },
      (upstream) => {
        response.writeHead(upstream.statusCode ?? 502, upstream.headers)
        upstream.pipe(response)
      }
    )
    forward.on('error', (error) => {
      if (!response.headersSent) response.writeHead(502, { 'content-type': 'text/plain' })
      response.end(String(error.message))
    })
    request.pipe(forward)
  })
  const sockets = new WebSocketServer({ noServer: true })
  proxy.on('upgrade', (request, socket, head) => {
    sockets.handleUpgrade(request, socket, head, (appSocket) =>
      proxySocket(appSocket, target, request.url)
    )
  })
  servers.push(proxy)
  await new Promise((listening) => proxy.listen(0, target.host, listening))
  if (controlPort > 0) await startControl()
  return proxy.address().port
}

function reply(response, status, body) {
  response.writeHead(status, { 'content-type': 'application/json' })
  response.end(JSON.stringify(body))
}

async function startControl() {
  const control = http.createServer(async (request, response) => {
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    let body = {}
    try {
      body = chunks.length ? JSON.parse(Buffer.concat(chunks).toString('utf8')) : {}
    } catch {
      return reply(response, 400, { ok: false, error: 'The body is JSON.' })
    }
    if (request.method !== 'POST') return reply(response, 405, { ok: false })
    try {
      if (request.url === '/clear') {
        overrides.clear()
        return reply(response, 200, { ok: true, count: 0 })
      }
      if (request.url === '/overrides') {
        const next = new Map(body.clear ? [] : overrides)
        for (const [method, spec] of Object.entries(body.set ?? {})) {
          if (spec === null) next.delete(method)
          else next.set(method, validateOverride(method, spec))
        }
        overrides.clear()
        for (const [method, spec] of next) overrides.set(method, spec)
        return reply(response, 200, { ok: true, count: overrides.size })
      }
      if (request.url === '/push-event') {
        if (typeof body.event !== 'string') throw new Error('push-event names an event.')
        const frame = JSON.stringify({ event: body.event, payload: body.payload ?? null })
        let sent = 0
        for (const socket of appSockets) {
          if (socket.readyState === WebSocket.OPEN) {
            socket.send(frame)
            sent += 1
          }
        }
        return reply(response, 200, { ok: true, sent })
      }
      return reply(response, 404, { ok: false })
    } catch (error) {
      return reply(response, 400, { ok: false, error: String(error.message) })
    }
  })
  servers.push(control)
  await new Promise((listening) => control.listen(controlPort, '127.0.0.1', listening))
}

readline
  .createInterface({ input: backend.stdout, crlfDelay: Infinity })
  .on('line', async (line) => {
    if (!line.startsWith('READY ')) {
      process.stdout.write(`${line}\n`)
      return
    }
    try {
      const ready = JSON.parse(line.slice('READY '.length))
      ready.port = await startProxy({ host: ready.host || '127.0.0.1', port: ready.port })
      process.stdout.write(`READY ${JSON.stringify(ready)}\n`)
    } catch (error) {
      console.error('[backend-mitm] the proxy did not start:', error)
      backend.kill('SIGTERM')
      process.exit(1)
    }
  })
