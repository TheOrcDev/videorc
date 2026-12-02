// A feed on this computer for rehearsing the updater (plan 260 S5.2).
//
// The GPUI app (VIDEORC_UPDATE_FEED_URL) and the bridge Electron build (given
// the same variable) read a feed in electron-builder's shape (`latest-mac.yml` / `latest.yml` and the files they
// name). Both take only a loopback address. This serves that shape, with the
// size and SHA-512 the updater checks, and the failures a real feed has: nothing
// published (404), bytes that are not what the feed promised, a slow download.
// It records every request, so a rehearsal proves what the app asked for.

import { readdirSync, readFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { join } from 'node:path'

import {
  MACOS_FEED_FILE,
  WINDOWS_FEED_FILE,
  sha512Base64,
  updateInfoYaml
} from './gpui-update-feed.mjs'

// The format is written in one place, the generator the release uses
// (`gpui-update-feed.mjs`); this server only serves what it wrote.
export { MACOS_FEED_FILE, WINDOWS_FEED_FILE, sha512Base64, updateInfoYaml }

/**
 * Serves one release at a time on 127.0.0.1.
 *
 * @param {{port?:number}} [options]
 */
export async function startFakeUpdateFeed({ port = 0 } = {}) {
  /** @type {{version:string, files:{name:string, bytes:Buffer}[], path?:string, feedYaml?:string}|null} */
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
      answer(200, Buffer.from(release.feedYaml ?? updateInfoYaml(release)), 'text/yaml')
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
    /**
     * Publish a folder the generator wrote (`scripts/make-gpui-update-feed.mjs`):
     * its feed file is served exactly as written, and every other file in it is a
     * download. Replaces any earlier release.
     */
    publishDir(dir) {
      const names = readdirSync(dir)
      const feedName = [MACOS_FEED_FILE, WINDOWS_FEED_FILE].find((name) => names.includes(name))
      if (!feedName) throw new Error(`${dir} holds no ${MACOS_FEED_FILE} or ${WINDOWS_FEED_FILE}`)
      const feedYaml = readFileSync(join(dir, feedName), 'utf8')
      const version = /^version: (.+)$/m.exec(feedYaml)?.[1]
      if (!version) throw new Error(`${feedName} names no version`)
      release = {
        version,
        feedYaml,
        files: names
          .filter((name) => name !== feedName)
          .map((name) => ({ name, bytes: readFileSync(join(dir, name)) }))
      }
      tamper = false
      return { version, feedName }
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
