import assert from 'node:assert/strict'
import http from 'node:http'
import test from 'node:test'

import {
  createMitmControl,
  deepMerge,
  patchBackendFrame,
  routeAppFrame,
  validateOverride
} from './backend-mitm.mjs'

test('deepMerge merges objects and replaces everything else', () => {
  const base = { a: { b: 1, c: [1, 2] }, d: 'x' }
  const merged = deepMerge(base, { a: { c: [], e: true }, d: null })
  assert.deepEqual(merged, { a: { b: 1, c: [], e: true }, d: null })
  assert.deepEqual(base, { a: { b: 1, c: [1, 2] }, d: 'x' }, 'the base is not changed')
  assert.deepEqual(deepMerge(null, { a: 1 }), { a: 1 })
  assert.deepEqual(deepMerge({ a: 1 }, [2]), [2])
})

test('an override is a reply, an error or a patch, and names a method', () => {
  assert.ok(validateOverride('streamTargets.list', { ok: true, payload: [] }))
  assert.ok(validateOverride('scheduled.list', { ok: false, error: { code: 'x', message: 'y' } }))
  assert.ok(validateOverride('studio.state', { patch: { phase: 'loading' } }))
  assert.throws(() => validateOverride('', { ok: true }), /RPC method/)
  assert.throws(() => validateOverride('a b', { ok: true }), /RPC method/)
  assert.throws(() => validateOverride('m', null), /override is/)
  assert.ok(validateOverride('scheduled.list', { delayMs: 5000 }))
  assert.ok(validateOverride('scheduled.list', { delayMs: 5000, patch: { items: [] } }))
  assert.throws(() => validateOverride('m', {}), /a reply \(ok\), a patch or a delay/)
  assert.throws(() => validateOverride('m', { ok: true, patch: {} }), /not a reply and a patch/)
  assert.throws(() => validateOverride('m', { delayMs: -1 }), /delayMs/)
  assert.throws(() => validateOverride('m', { delayMs: 1.5 }), /delayMs/)
  assert.throws(() => validateOverride('m', { ok: 'yes' }), /true or false/)
})

test('an app frame is answered by its reply override, else forwarded', () => {
  const overrides = new Map([
    ['scheduled.list', { ok: true, payload: [] }],
    ['streamTargets.validate', { ok: false }],
    ['studio.state', { patch: { phase: 'loading' } }]
  ])
  const frame = (method) => JSON.stringify({ id: `id-${method}`, method, params: {} })

  const empty = routeAppFrame(frame('scheduled.list'), overrides)
  assert.deepEqual(JSON.parse(empty.reply), { id: 'id-scheduled.list', ok: true, payload: [] })

  const failed = routeAppFrame(frame('streamTargets.validate'), overrides)
  assert.deepEqual(JSON.parse(failed.reply).error, {
    code: 'mitm-error',
    message: 'Injected failure.'
  })

  const patched = routeAppFrame(frame('studio.state'), overrides)
  assert.equal(patched.reply, undefined, 'a patch goes to the backend first')
  assert.equal(patched.method, 'studio.state')
  assert.equal(patched.id, 'id-studio.state')
  assert.equal(patched.delayMs, 0)

  const held = routeAppFrame(
    frame('scheduled.list'),
    new Map([['scheduled.list', { delayMs: 900 }]])
  )
  assert.equal(held.reply, undefined, 'a delay still goes to the backend')
  assert.equal(held.delayMs, 900)

  const lateRefusal = routeAppFrame(
    frame('session.stop'),
    new Map([['session.stop', { ok: false, delayMs: 700 }]])
  )
  assert.equal(JSON.parse(lateRefusal.reply).ok, false, 'a held reply is still the proxy’s own')
  assert.equal(lateRefusal.delayMs, 700)
  assert.equal(empty.delayMs, 0)

  assert.deepEqual(routeAppFrame('not json', overrides), { forward: 'not json', method: null })
  const event = JSON.stringify({ event: 'x' })
  assert.deepEqual(routeAppFrame(event, overrides), { forward: event, method: null })
})

test("a backend reply gets its method's patch, only when it succeeded", () => {
  const overrides = new Map([['studio.state', { patch: { phase: 'loading', status: { a: 1 } } }]])
  const ok = JSON.stringify({ id: '1', ok: true, payload: { phase: 'idle', status: { b: 2 } } })
  assert.deepEqual(JSON.parse(patchBackendFrame(ok, 'studio.state', overrides)).payload, {
    phase: 'loading',
    status: { a: 1, b: 2 }
  })
  const failed = JSON.stringify({ id: '1', ok: false, error: {} })
  assert.equal(patchBackendFrame(failed, 'studio.state', overrides), failed)
  assert.equal(patchBackendFrame(ok, 'other.method', overrides), ok)
  assert.equal(patchBackendFrame(ok, null, overrides), ok)
  assert.equal(patchBackendFrame('{', 'studio.state', overrides), '{')
})

test('the control client posts the overrides, the clear and the event', async (t) => {
  const seen = []
  const server = http.createServer(async (request, response) => {
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    seen.push({ path: request.url, body: JSON.parse(Buffer.concat(chunks).toString('utf8')) })
    if (request.url === '/bad') {
      response.writeHead(400)
      response.end('{"ok":false}')
      return
    }
    response.writeHead(200, { 'content-type': 'application/json' })
    response.end('{"ok":true}')
  })
  await new Promise((listening) => server.listen(0, '127.0.0.1', listening))
  t.after(() => server.close())
  const mitm = createMitmControl(server.address().port)
  assert.deepEqual(await mitm.set({ 'scheduled.list': { ok: true, payload: [] } }), { ok: true })
  await mitm.clear()
  await mitm.push('studio.notice', { title: 'x' })
  assert.deepEqual(seen, [
    {
      path: '/overrides',
      body: { clear: false, set: { 'scheduled.list': { ok: true, payload: [] } } }
    },
    { path: '/clear', body: {} },
    { path: '/push-event', body: { event: 'studio.notice', payload: { title: 'x' } } }
  ])
})
