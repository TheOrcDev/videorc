import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { test } from 'node:test'

import { SMOKE_MODEL, smokeModelBytes, startFakeModelStorage } from './fake-model-storage.mjs'

const PATH = `${SMOKE_MODEL.id}/${SMOKE_MODEL.version}/${SMOKE_MODEL.file}`

test('makes the bytes the debug build expects', () => {
  const bytes = smokeModelBytes()
  assert.equal(bytes.length, SMOKE_MODEL.bytes)
  assert.equal(createHash('sha256').update(bytes).digest('hex'), SMOKE_MODEL.sha256)
})

test('serves a file, the rest of it, and nothing else', async () => {
  const file = Buffer.from('0123456789')
  const storage = await startFakeModelStorage({ files: { [PATH]: file } })
  try {
    const whole = await fetch(`${storage.origin}/${PATH}`)
    assert.equal(whole.status, 200)
    assert.equal(await whole.text(), '0123456789')

    const rest = await fetch(`${storage.origin}/${PATH}`, { headers: { range: 'bytes=4-' } })
    assert.equal(rest.status, 206)
    assert.equal(rest.headers.get('content-range'), 'bytes 4-9/10')
    assert.equal(await rest.text(), '456789')

    const past = await fetch(`${storage.origin}/${PATH}`, { headers: { range: 'bytes=10-' } })
    assert.equal(past.status, 416)
    assert.equal((await fetch(`${storage.origin}/constructor`)).status, 404)
    assert.deepEqual(
      storage.requests.map(({ range, status }) => [range, status]),
      [
        [null, 200],
        ['bytes=4-', 206],
        ['bytes=10-', 416],
        [null, 404]
      ]
    )
  } finally {
    await storage.close()
  }
})

test('cuts one answer, and tampers without changing the size', async () => {
  const file = Buffer.alloc(200_000, 7)
  const storage = await startFakeModelStorage({ files: { [PATH]: file } })
  try {
    storage.cutNextAnswerAfter(1_000)
    await assert.rejects(async () => {
      const cut = await fetch(`${storage.origin}/${PATH}`)
      await cut.arrayBuffer()
    })
    storage.setTamper(true)
    const tampered = Buffer.from(await (await fetch(`${storage.origin}/${PATH}`)).arrayBuffer())
    assert.equal(tampered.length, file.length)
    assert.notDeepEqual(tampered, file)
    storage.setTamper(false)
    const good = Buffer.from(await (await fetch(`${storage.origin}/${PATH}`)).arrayBuffer())
    assert.deepEqual(good, file)
  } finally {
    await storage.close()
  }
})
