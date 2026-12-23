import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { compareUpdateHosts, readFrom, UPDATE_HOSTS } from './update-hosts.mjs'

const FEED = 'version: 1.2.3\nfiles:\n  - url: Videorc-1.2.3-win-x64.exe\n    size: 3\n'

/** Every feed and file, the same on both hosts, unless `answer` says otherwise. */
function site(answer = () => undefined) {
  return async (url) => {
    const special = answer(new URL(url))
    if (special) return special
    const { pathname } = new URL(url)
    return new Response(pathname.endsWith('.yml') ? FEED : `bytes of ${pathname}`)
  }
}
const failures = (rows) => rows.filter((row) => !row.ok)

describe('update hosts', () => {
  it('passes when both hosts serve the same feeds, files and changelog', async () => {
    const rows = await compareUpdateHosts({ fetchImpl: site() })
    assert.deepEqual(failures(rows), [])
    assert.equal(rows.length, 8 + 1 + 4)
  })

  it('names the path when one host serves another release', async () => {
    const rows = await compareUpdateHosts({
      fetchImpl: site((url) =>
        url.host === 'www.videorc.com' && url.pathname === '/api/updates/gpui/latest.yml'
          ? new Response(FEED.replace('1.2.3', '1.2.2'))
          : undefined
      )
    })
    assert.deepEqual(
      failures(rows).map((row) => row.path),
      ['/api/updates/gpui/latest.yml']
    )
  })

  it('refuses a hop from one videorc host to the other, and off HTTPS', async () => {
    const [app] = UPDATE_HOSTS
    for (const location of [
      'https://www.videorc.com/x',
      'https://videorc.com/x',
      'http://s3.test/x'
    ]) {
      const fetchImpl = async () => new Response(null, { status: 302, headers: { location } })
      await assert.rejects(readFrom(app, '/api/changelog', { fetchImpl }), /sent on to|off HTTPS/)
    }
  })

  it('follows a hop to storage and accepts a feed that is off on both hosts', async () => {
    const rows = await compareUpdateHosts({
      fetchImpl: site((url) => {
        if (url.pathname.endsWith('latest-mac.yml')) return new Response('off', { status: 404 })
        if (url.pathname.endsWith('.exe') && url.host !== 'storage.test') {
          return new Response(null, {
            status: 302,
            headers: { location: 'https://storage.test/a.exe' }
          })
        }
        return undefined
      })
    })
    assert.deepEqual(failures(rows), [])
  })

  it('fails on an empty answer, a missing changelog, or every feed off', async () => {
    const off = () => new Response('off', { status: 404 })
    const failing = async (answer) =>
      failures(await compareUpdateHosts({ files: false, fetchImpl: site(answer) })).map(
        (row) => row.path
      )
    assert.deepEqual(
      await failing((url) => (url.pathname === '/api/changelog' ? off() : undefined)),
      ['/api/changelog']
    )
    assert.equal((await failing(() => new Response(''))).length, 9)
    assert.equal(
      (await failing((url) => (url.pathname.endsWith('.yml') ? off() : undefined))).length,
      8
    )
  })

  it('checks a file whose name the feed quotes', async () => {
    const quoted = FEED.replace(/url: (\S+)/, "url: '$1'")
    const rows = await compareUpdateHosts({
      fetchImpl: site((url) => (url.pathname.endsWith('.yml') ? new Response(quoted) : undefined))
    })
    assert.ok(rows.some((row) => row.path === '/api/updates/gpui/Videorc-1.2.3-win-x64.exe'))
  })

  it('fails when a feed names a file that is not there, or both hosts fail', async () => {
    const missing = await compareUpdateHosts({
      fetchImpl: site((url) =>
        url.pathname.endsWith('.exe') ? new Response('no', { status: 404 }) : undefined
      )
    })
    assert.equal(failures(missing).length, 4)
    const down = await compareUpdateHosts({
      files: false,
      fetchImpl: async () => new Response('down', { status: 503 })
    })
    assert.equal(failures(down).length, 9)
  })
})
