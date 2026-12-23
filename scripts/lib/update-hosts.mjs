// Whether videorc.app and videorc.com serve the same updates (W105).
//
// The app updates from videorc.app and falls back to videorc.com, which every
// install up to 0.39.13 still asks. The two must never disagree, and neither
// may send a request through the other: a network may block one by name.
// Public, signed-out GETs only. Storage addresses are never printed: they are
// presigned.
import { createHash } from 'node:crypto'

export const UPDATE_HOSTS = ['https://www.videorc.app', 'https://www.videorc.com']
const FEEDS = ['', 'mirror/', 'gpui/', 'mirror/gpui/'].flatMap((route) =>
  ['latest-mac.yml', 'latest.yml'].map((file) => ({ route, file }))
)
const isVideorcHost = (host) => /(^|\.)videorc\.(com|app)$/.test(host)

/** `{ status, sha256, bytes, text }` of a public path on one host. */
export async function readFrom(origin, path, { fetchImpl = fetch, keepText = false } = {}) {
  let target = new URL(path, origin)
  let response
  for (let hop = 0; ; hop += 1) {
    if (hop > 5) throw new Error(`${origin}${path}: too many redirects`)
    response = await fetchImpl(target, { redirect: 'manual', signal: AbortSignal.timeout(60_000) })
    const location = response.headers.get('location')
    if (response.status < 300 || response.status >= 400 || !location) break
    await response.body?.cancel?.()
    target = new URL(location, target)
    if (target.protocol !== 'https:') throw new Error(`${origin}${path}: redirected off HTTPS`)
    if (isVideorcHost(target.hostname) && target.origin !== origin) {
      throw new Error(`${origin}${path}: sent on to ${target.origin}`)
    }
  }
  const hash = createHash('sha256')
  const kept = []
  let bytes = 0
  for await (const chunk of response.body ?? []) {
    hash.update(chunk)
    bytes += chunk.byteLength
    if (keepText) kept.push(Buffer.from(chunk))
  }
  return {
    status: response.status,
    sha256: hash.digest('hex'),
    bytes,
    text: keepText ? Buffer.concat(kept).toString('utf8') : ''
  }
}

const feedFiles = (text) =>
  [...text.matchAll(/^\s*- url: (\S+)\s*$/gm)].map((match) =>
    match[1].replace(/^(['"])(.*)\1$/, '$2')
  )

/**
 * Compares every feed, the files it names and the changelog. `files: false`
 * skips the packages. Returns one row per path; a row that is not `ok` says why.
 */
export async function compareUpdateHosts({ files = true, fetchImpl = fetch } = {}) {
  const compare = async (path, { keepText = false, mayBeOff = false } = {}) => {
    try {
      const [app, com] = await Promise.all(
        UPDATE_HOSTS.map((origin) => readFrom(origin, path, { fetchImpl, keepText }))
      )
      const same = app.status === com.status && app.sha256 === com.sha256
      const published = (app.status === 200 && app.bytes > 0) || (mayBeOff && app.status === 404)
      const why = same
        ? published
          ? ''
          : `both answered ${app.status} with ${app.bytes} bytes`
        : `videorc.app ${app.status} ${app.sha256.slice(0, 12)}, videorc.com ${com.status} ${com.sha256.slice(0, 12)}`
      return {
        path,
        ok: same && published,
        status: app.status,
        bytes: app.bytes,
        why,
        text: app.text
      }
    } catch (error) {
      return { path, ok: false, status: 0, bytes: 0, why: error.message, text: '' }
    }
  }
  const rows = await Promise.all([
    ...FEEDS.map(({ route, file }) =>
      compare(`/api/updates/${route}${file}`, { keepText: true, mayBeOff: true })
    ),
    compare('/api/changelog')
  ])
  // One feed may be turned off for a rollback, never all of them.
  FEEDS.forEach((_, index) => {
    const allOff = rows.slice(0, FEEDS.length).every((row) => row.status === 404)
    if (allOff) rows[index] = { ...rows[index], ok: false, why: 'every feed is off' }
  })
  if (files) {
    const packages = new Set()
    FEEDS.forEach(({ route }, index) => {
      if (rows[index].status !== 200) return
      for (const name of feedFiles(rows[index].text)) {
        // Never downloaded by the app from the feed; the download page has it.
        if (!name.endsWith('.dmg')) packages.add(`/api/updates/${route}${name}`)
      }
    })
    const queue = [...packages]
    const worker = async () => {
      for (let path = queue.shift(); path; path = queue.shift()) {
        const row = await compare(path)
        rows.push(row)
      }
    }
    await Promise.all(Array.from({ length: 4 }, worker))
  }
  return rows.map(({ text: _text, ...row }) => row)
}
