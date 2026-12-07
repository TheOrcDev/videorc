// A videorc.com on 127.0.0.1 with the two endpoints a desktop sign-in uses: the
// backend's `account.complete_sign_in` exchanges its code at
// POST /api/desktop/session/verify, and later checks the session with a Bearer
// GET /api/auth/get-session (`videorc_api.rs`). Only a DEBUG backend honours
// VIDEORC_API_BASE_URL; a release backend is pinned to the real service, so a
// run on release builds cannot use this and signs in a real test account instead.
// Every other path answers 404 so nothing is silently invented.
import { createServer } from 'node:http'

export async function startFakeVideorcCloud({ name, email, token, port = 0 }) {
  const requests = []
  const server = createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1')
    const bearer = /^Bearer (.+)$/.exec(request.headers.authorization ?? '')?.[1] ?? null
    const send = (status, body) => {
      requests.push({
        method: request.method,
        path: url.pathname,
        status,
        authenticated: bearer === token
      })
      response.writeHead(status, { 'content-type': 'application/json' })
      response.end(JSON.stringify(body))
    }
    const user = { name, email, image: null }
    if (request.method === 'POST' && url.pathname === '/api/desktop/session/verify') {
      request.resume()
      request.on('end', () => send(200, { session: { token }, user }))
      return
    }
    if (request.method === 'GET' && url.pathname === '/api/auth/get-session') {
      send(200, bearer === token ? { session: { token }, user } : null)
      return
    }
    request.resume()
    send(404, {})
  })
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', resolve)
  })
  const base = `http://127.0.0.1:${server.address().port}`
  return {
    url: base,
    requests,
    requestsFor: (path) => requests.filter((request) => request.path === path),
    close: () =>
      new Promise((resolve) => {
        server.closeAllConnections?.()
        server.close(() => resolve())
      })
  }
}
