// A model storage on this computer (plan 278 F3b), for the backend's debug-only
// VIDEORC_MODELS_BASE_URL. It serves `/<id>/<version>/<file>` with byte ranges,
// and the failures a real storage has: a connection cut half way, bytes that
// are not the file, a server that is gone. It records every request, so a smoke
// proves what the app asked for.

import { createServer } from 'node:http'

/** The debug build's smoke model (`smoke_model()` in model_store.rs). */
export const SMOKE_MODEL = {
  id: 'smoke',
  version: '2',
  file: 'smoke.bin',
  bytes: 3_000_000,
  sha256: 'a7442243d3a67ff9d20f4823a6c1531e5426e3126cedbd4acd2365a5e1965c19'
}

export function smokeModelBytes() {
  const bytes = Buffer.alloc(SMOKE_MODEL.bytes)
  for (let i = 0; i < bytes.length; i += 1) {
    bytes[i] = (i * 31 + Math.floor(i / 251)) % 251
  }
  return bytes
}

/**
 * @param {{files: Record<string, Buffer>, port?: number}} options `files` by
 *   `<id>/<version>/<file>`.
 */
export async function startFakeModelStorage({ files, port = 0 }) {
  let tamper = false
  /** Cut the next answer after this many bytes. */
  let cutNextAfter = null
  /** @type {{path: string, range: string|null, status: number}[]} */
  const requests = []

  const server = createServer((request, response) => {
    const path = (request.url ?? '/').replace(/^\//, '')
    const range = request.headers.range ?? null
    const answer = (status, headers, body) => {
      requests.push({ path, range, status })
      response.writeHead(status, { 'content-length': body.length, ...headers })
      if (cutNextAfter === null) {
        response.end(body)
        return
      }
      const sent = body.subarray(0, cutNextAfter)
      cutNextAfter = null
      // The whole length was promised: closing now is a cut connection.
      response.write(sent, () => response.destroy())
    }
    const file = Object.hasOwn(files, path) ? files[path] : null
    if (!file || request.method !== 'GET') {
      answer(404, { 'content-type': 'text/plain' }, Buffer.from('not found\n'))
      return
    }
    // The same length with the last byte changed: only the SHA-256 can tell.
    const bytes = tamper
      ? Buffer.concat([file.subarray(0, -1), Buffer.from([file[file.length - 1] ^ 0xff])])
      : file
    const type = { 'content-type': 'application/octet-stream', 'accept-ranges': 'bytes' }
    const from = range === null ? null : /^bytes=(\d+)-$/.exec(range)
    if (!from) {
      answer(200, type, bytes)
      return
    }
    const start = Number(from[1])
    if (start >= bytes.length) {
      answer(416, { 'content-range': `bytes */${bytes.length}` }, Buffer.alloc(0))
      return
    }
    answer(
      206,
      { ...type, 'content-range': `bytes ${start}-${bytes.length - 1}/${bytes.length}` },
      bytes.subarray(start)
    )
  })

  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', resolve)
  })
  const boundPort = server.address().port

  return {
    /** The value of VIDEORC_MODELS_BASE_URL. */
    origin: `http://127.0.0.1:${boundPort}`,
    port: boundPort,
    requests,
    setTamper: (value) => {
      tamper = value
    },
    cutNextAnswerAfter: (bytes) => {
      cutNextAfter = bytes
    },
    close: () =>
      new Promise((resolve) => {
        server.close(() => resolve())
        server.closeAllConnections()
      })
  }
}
