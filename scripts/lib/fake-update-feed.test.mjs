import assert from 'node:assert/strict'
import { test } from 'node:test'

import { sha512Base64, startFakeUpdateFeed, updateInfoYaml } from './fake-update-feed.mjs'

const BYTES = Buffer.from('a pretend app archive')

test('the feed file has electron-builder’s shape, with the digest and size of the bytes', () => {
  const yaml = updateInfoYaml({
    version: '0.9.0',
    files: [{ name: 'Videorc-0.9.0-mac-arm64.zip', bytes: BYTES }],
    releaseDate: '2026-11-28T12:00:00.000Z'
  })
  assert.equal(
    yaml,
    [
      'version: 0.9.0',
      'files:',
      '  - url: Videorc-0.9.0-mac-arm64.zip',
      `    sha512: ${sha512Base64(BYTES)}`,
      `    size: ${BYTES.length}`,
      'path: Videorc-0.9.0-mac-arm64.zip',
      `sha512: ${sha512Base64(BYTES)}`,
      "releaseDate: '2026-11-28T12:00:00.000Z'",
      ''
    ].join('\n')
  )
  // A SHA-512 is 64 bytes; the updater refuses anything else.
  assert.equal(Buffer.from(sha512Base64(BYTES), 'base64').length, 64)
})

test('the golden is the one the Rust updater parses (feed.rs)', async () => {
  const { readFileSync } = await import('node:fs')
  const rust = readFileSync(
    new URL('../../crates/videorc-updater/src/feed.rs', import.meta.url),
    'utf8'
  )
  assert.ok(
    rust.includes('RELEASE_NOTES_FREE_GOLDEN_FROM_FAKE_FEED'),
    'feed.rs must hold the fake feed golden (a test that parses exactly what this generator writes)'
  )
  const golden = updateInfoYaml({
    version: '9.9.9',
    files: [{ name: 'Videorc-9.9.9-mac-arm64.zip', bytes: Buffer.from('golden bytes') }],
    releaseDate: '2026-11-28T12:00:00.000Z'
  })
  for (const line of golden.trimEnd().split('\n')) {
    assert.ok(rust.includes(line), `feed.rs golden lacks: ${line}`)
  }
})

test('a path that is not one of the files is refused', () => {
  assert.throws(
    () =>
      updateInfoYaml({
        version: '1.0.0',
        files: [{ name: 'a.zip', bytes: BYTES }],
        path: 'b.zip'
      }),
    /not one of the files/
  )
  assert.throws(() => updateInfoYaml({ version: '1.0.0', files: [] }), /at least one file/)
})

test('serves the feed and the file, and records what was asked for', async () => {
  const feed = await startFakeUpdateFeed()
  try {
    feed.publish({
      version: '0.9.0',
      files: [{ name: 'Videorc-0.9.0-mac-arm64.zip', bytes: BYTES }]
    })
    const yml = await fetch(`${feed.url}latest-mac.yml`)
    assert.equal(yml.status, 200)
    assert.match(await yml.text(), /^version: 0\.9\.0\n/)
    const file = await fetch(`${feed.url}Videorc-0.9.0-mac-arm64.zip`)
    assert.equal(file.status, 200)
    assert.deepEqual(Buffer.from(await file.arrayBuffer()), BYTES)
    assert.equal((await fetch(`${feed.url}nope.zip`)).status, 404)
    assert.deepEqual(
      feed.requests.map((request) => [request.path, request.status]),
      [
        ['latest-mac.yml', 200],
        ['Videorc-0.9.0-mac-arm64.zip', 200],
        ['nope.zip', 404]
      ]
    )
    assert.equal(feed.requestsFor('latest-mac.yml').length, 1)
  } finally {
    await feed.close()
  }
})

test('nothing published answers 404 everywhere, as videorc.com does before the feed exists', async () => {
  const feed = await startFakeUpdateFeed()
  try {
    assert.equal((await fetch(`${feed.url}latest-mac.yml`)).status, 404)
    assert.equal((await fetch(`${feed.url}latest.yml`)).status, 404)
  } finally {
    await feed.close()
  }
})

test('tampered downloads keep the length and change the digest', async () => {
  const feed = await startFakeUpdateFeed()
  try {
    feed.publish({ version: '0.9.0', files: [{ name: 'u.zip', bytes: BYTES }] })
    feed.tamperDownloads()
    const served = Buffer.from(await (await fetch(`${feed.url}u.zip`)).arrayBuffer())
    assert.equal(served.length, BYTES.length)
    assert.notEqual(sha512Base64(served), sha512Base64(BYTES))
    // Publishing again clears it.
    feed.publish({ version: '0.9.1', files: [{ name: 'u.zip', bytes: BYTES }] })
    const clean = Buffer.from(await (await fetch(`${feed.url}u.zip`)).arrayBuffer())
    assert.equal(sha512Base64(clean), sha512Base64(BYTES))
  } finally {
    await feed.close()
  }
})
