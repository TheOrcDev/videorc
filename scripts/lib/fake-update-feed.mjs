// A feed on this computer for rehearsing the updater (plan 260 S5.2).
//
// The GPUI app (VIDEORC_UPDATE_FEED_URL) and the bridge Electron build
// (VIDEORC_UPDATE_BRIDGE=1 plus the same variable) read a feed in
// electron-builder's shape (`latest-mac.yml` / `latest.yml` and the files they
// name). Both take only a loopback address. This serves that shape, with the
// size and SHA-512 the updater checks, and the failures a real feed has: nothing
// published (404), bytes that are not what the feed promised, a slow download.
// It records every request, so a rehearsal proves what the app asked for.

import { createHash } from 'node:crypto'
import { createServer } from 'node:http'

export const MACOS_FEED_FILE = 'latest-mac.yml'
export const WINDOWS_FEED_FILE = 'latest.yml'

/** SHA-512 of `bytes`, base64: the feed's digest. */
export function sha512Base64(bytes) {
  return createHash('sha512').update(bytes).digest('base64')
}

/**
 * The feed file electron-builder writes: `version`, `files` (url, sha512,
 * size), `path`, `sha512` and `releaseDate`. Exactly the shape
 * `videorc-updater`'s `parse_update_info` reads (a golden in its tests).
 *
 * @param {{version:string, files:{name:string, bytes:Buffer}[], path?:string, releaseDate?:string}} release
 */
export function updateInfoYaml({ version, files, path, releaseDate = '2026-11-28T12:00:00.000Z' }) {
  if (files.length === 0) throw new Error('a release names at least one file')
  const primary = path ?? files[0].name
  const entry = files.find((file) => file.name === primary)
  if (!entry) throw new Error(`path ${primary} is not one of the files`)
  const lines = [`version: ${version}`, 'files:']
  for (const file of files) {
    lines.push(
      `  - url: ${file.name}`,
      `    sha512: ${sha512Base64(file.bytes)}`,
      `    size: ${file.bytes.length}`
    )
  }
  lines.push(
    `path: ${primary}`,
    `sha512: ${sha512Base64(entry.bytes)}`,
    `releaseDate: '${releaseDate}'`
  )
  return `${lines.join('\n')}\n`
}

/**
 * Serves one release at a time on 127.0.0.1.
 *
 * @param {{port?:number}} [options]
 */
export async function startFakeUpdateFeed({ port = 0 } = {}) {
  /** @type {{version:string, files:{name:string, bytes:Buffer}[], path?:string}|null} */
  let release = null
  let tamper = false
  let downloadDelayMs = 0
  /** @type {{method:string, path:string, status:number, at:number}[]} */
  const requests = []

  const server = createServer((request, response) => {
    const path = decodeURIComponent((request.url ?? '/').split('?')[0]).replace(/^\//, '')
    const answer = (status, body, type = 'application/octet-stream') => {
      requests.push({ method: request.method ?? 'GET', path, status, at: Date.now() })
      response.writeHead(status, { 'content-type': type, 'content-length': body.length })
      response.end(request.method === 'HEAD' ? undefined : body)
    }
    if (!release) {
      answer(404, Buffer.from('no release is published\n'), 'text/plain')
      return
    }
    if (path === MACOS_FEED_FILE || path === WINDOWS_FEED_FILE) {
      answer(200, Buffer.from(updateInfoYaml(release)), 'text/yaml')
      return
    }
    const file = release.files.find((candidate) => candidate.name === path)
    if (!file) {
      answer(404, Buffer.from('not found\n'), 'text/plain')
      return
    }
    // Bytes that are not what the feed promised: the same length (so the size
    // check passes and only the digest can refuse them), one byte changed.
    const bytes = tamper
      ? Buffer.concat([Buffer.from([file.bytes[0] ^ 0xff]), file.bytes.subarray(1)])
      : file.bytes
    if (downloadDelayMs > 0) {
      setTimeout(() => answer(200, bytes), downloadDelayMs)
    } else {
      answer(200, bytes)
    }
  })

  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', resolve)
  })
  const address = server.address()
  const boundPort = typeof address === 'object' && address ? address.port : port

  return {
    /** The value of VIDEORC_UPDATE_FEED_URL. */
    url: `http://127.0.0.1:${boundPort}/`,
    port: boundPort,
    requests,
    /** Publish a release (replacing any earlier one). */
    publish(next) {
      release = next
      tamper = false
    },
    /** Nothing published: every address answers 404, as videorc.com does before the feed exists. */
    unpublish() {
      release = null
    },
    /** Serve different bytes from the ones the feed promised. */
    tamperDownloads(on = true) {
      tamper = on
    },
    /** Make each download answer after this many milliseconds. */
    slowDownloads(ms) {
      downloadDelayMs = ms
    },
    /** The requests for one path, in order. */
    requestsFor(path) {
      return requests.filter((request) => request.path === path)
    },
    close() {
      return new Promise((resolve) => {
        server.closeAllConnections?.()
        server.close(() => resolve())
      })
    }
  }
}
