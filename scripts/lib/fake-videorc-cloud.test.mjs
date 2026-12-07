import assert from 'node:assert/strict'
import { test } from 'node:test'

import { startFakeVideorcCloud } from './fake-videorc-cloud.mjs'

const account = { name: 'Test', email: 'test@example.invalid', token: 'tok-1' }

test('the desktop exchange answers a session and the account, and is recorded', async () => {
  const cloud = await startFakeVideorcCloud(account)
  try {
    const response = await fetch(`${cloud.url}/api/desktop/session/verify`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ code: 'c', state: 's', verifier: 'v' })
    })
    assert.equal(response.status, 200)
    assert.deepEqual(await response.json(), {
      session: { token: 'tok-1' },
      user: { name: 'Test', email: 'test@example.invalid', image: null }
    })
    assert.equal(cloud.requestsFor('/api/desktop/session/verify').length, 1)
  } finally {
    await cloud.close()
  }
})

test('get-session knows the token and treats any other as signed out', async () => {
  const cloud = await startFakeVideorcCloud(account)
  try {
    const known = await fetch(`${cloud.url}/api/auth/get-session`, {
      headers: { authorization: 'Bearer tok-1' }
    })
    assert.equal((await known.json()).user.email, 'test@example.invalid')
    const unknown = await fetch(`${cloud.url}/api/auth/get-session`, {
      headers: { authorization: 'Bearer nope' }
    })
    assert.equal(await unknown.json(), null)
    assert.deepEqual(
      cloud.requests.map((request) => request.authenticated),
      [true, false]
    )
  } finally {
    await cloud.close()
  }
})

test('every other path is a 404, never an invented answer', async () => {
  const cloud = await startFakeVideorcCloud(account)
  try {
    assert.equal((await fetch(`${cloud.url}/api/ai/capabilities`)).status, 404)
    assert.equal((await fetch(`${cloud.url}/api/desktop/session/verify`)).status, 404)
  } finally {
    await cloud.close()
  }
})
