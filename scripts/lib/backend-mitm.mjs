/**
 * The backend proxy's pure parts and its control client (the input
 * harness's state forcing, `scripts/backend-mitm.mjs`). The app is launched
 * with `--backend scripts/backend-mitm.mjs`; the proxy starts the real
 * backend, answers the app's `READY` with its own port, and forwards every
 * HTTP request and WebSocket frame both ways, except:
 *
 * - an override `{ ok: true, payload }` or `{ ok: false, error }` answers
 *   that RPC method itself (the backend never sees the request);
 * - an override `{ patch }` deep-merges into the backend's own successful
 *   reply (an empty list, a flag flipped);
 * - an override `{ delayMs }` holds the request that long before the
 *   backend sees it, so a loading state stays on screen (with `patch`, the
 *   patched reply comes late; with a reply, the proxy's own answer does, and
 *   the backend never sees the request);
 * - a pushed event `{ event, payload }` goes to every connected app socket,
 *   as if the backend sent it.
 *
 * Overrides are set over a local HTTP control port
 * (`VIDEORC_MITM_CONTROL_PORT`): `POST /overrides { set, clear? }`,
 * `POST /clear`, `POST /push-event { event, payload }`. Fake data only: the
 * proxy reaches nothing but the local backend.
 */
import http from 'node:http'

/** The longest an override may hold a request (a loading state's screenshot). */
export const MAX_DELAY_MS = 120_000

/** `patch` merged into `base`: objects deeply, anything else replaced. */
export function deepMerge(base, patch) {
  if (!patch || typeof patch !== 'object' || Array.isArray(patch)) return structuredClone(patch)
  if (!base || typeof base !== 'object' || Array.isArray(base)) return structuredClone(patch)
  const out = { ...base }
  for (const [key, value] of Object.entries(patch)) {
    out[key] =
      value && typeof value === 'object' && !Array.isArray(value)
        ? deepMerge(out[key], value)
        : structuredClone(value)
  }
  return out
}

/** Checks an override before it is stored: a reply, an error or a patch. */
export function validateOverride(method, spec) {
  if (typeof method !== 'string' || !/^[A-Za-z][\w.-]*$/.test(method)) {
    throw new Error(`An override names an RPC method: ${JSON.stringify(method)}`)
  }
  if (!spec || typeof spec !== 'object' || Array.isArray(spec)) {
    throw new Error(`${method}: an override is { ok, payload }, { ok: false, error } or { patch }`)
  }
  const kinds = ['patch' in spec, 'ok' in spec].filter(Boolean).length
  if (kinds > 1 || (kinds === 0 && !('delayMs' in spec))) {
    throw new Error(
      `${method}: an override is a reply (ok), a patch or a delay, not a reply and a patch`
    )
  }
  if ('ok' in spec && typeof spec.ok !== 'boolean')
    throw new Error(`${method}: ok is true or false`)
  if (
    'delayMs' in spec &&
    !(Number.isInteger(spec.delayMs) && spec.delayMs >= 0 && spec.delayMs <= MAX_DELAY_MS)
  ) {
    throw new Error(`${method}: delayMs is a whole number of ms up to ${MAX_DELAY_MS}`)
  }
  return spec
}

/**
 * What to do with one frame from the app: `{ reply, delayMs }` (an override
 * answers it, `delayMs` later), `{ forward, method }` (send it on; `method`
 * remembered for a patch).
 */
export function routeAppFrame(raw, overrides) {
  let message = null
  try {
    message = JSON.parse(raw)
  } catch {
    return { forward: raw, method: null }
  }
  if (!message || typeof message.id !== 'string' || typeof message.method !== 'string') {
    return { forward: raw, method: null }
  }
  const override = overrides.get(message.method)
  if (override && 'ok' in override) {
    return {
      reply: JSON.stringify(
        override.ok
          ? { id: message.id, ok: true, payload: override.payload ?? null }
          : {
              id: message.id,
              ok: false,
              error: override.error ?? { code: 'mitm-error', message: 'Injected failure.' }
            }
      ),
      delayMs: override.delayMs ?? 0,
      method: message.method
    }
  }
  return {
    forward: raw,
    method: message.method,
    id: message.id,
    delayMs: override?.delayMs ?? 0
  }
}

/** A backend reply with `method`'s patch merged in (only a successful one). */
export function patchBackendFrame(raw, method, overrides) {
  const override = method ? overrides.get(method) : null
  if (!override || !('patch' in override)) return raw
  let message = null
  try {
    message = JSON.parse(raw)
  } catch {
    return raw
  }
  if (!message?.ok) return raw
  return JSON.stringify({ ...message, payload: deepMerge(message.payload, override.patch) })
}

/** The control port's client: what the input harness's `force` sends. */
export function createMitmControl(port, { host = '127.0.0.1' } = {}) {
  const post = (path, body) =>
    new Promise((resolvePost, rejectPost) => {
      const payload = JSON.stringify(body ?? {})
      const request = http.request(
        {
          host,
          port,
          path,
          method: 'POST',
          headers: {
            'content-type': 'application/json',
            'content-length': Buffer.byteLength(payload)
          }
        },
        (response) => {
          const chunks = []
          response.on('data', (chunk) => chunks.push(chunk))
          response.on('end', () => {
            const text = Buffer.concat(chunks).toString('utf8')
            let answer = null
            try {
              answer = JSON.parse(text)
            } catch {
              answer = { text }
            }
            if (response.statusCode !== 200) {
              rejectPost(new Error(`backend-mitm ${path}: ${response.statusCode} ${text}`))
            } else resolvePost(answer)
          })
        }
      )
      request.on('error', rejectPost)
      request.end(payload)
    })
  return {
    set: (set, { clear = false } = {}) => post('/overrides', { clear, set }),
    clear: () => post('/clear', {}),
    push: (event, payload = null) => post('/push-event', { event, payload })
  }
}
