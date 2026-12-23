// A local stand-in for one release storage origin: an S3 transport that keeps
// objects in a folder. The GPUI uploader's `--fake-target` and its tests publish
// through the real `publishReleaseUploadPhases` (signed requests, conditional
// PUTs, read-back verification) into it, so the upload path is proven without
// credentials or a network. Never a release target.
//
// Objects land at `<root>/<objectKey>`, so the folder can be served as a feed
// (`updates/gpui/macos/latest-mac.yml` and its zip); what S3 keeps beside an
// object (type, SHA-256 metadata, checksum, ETag) goes in
// `<root>/.fake-s3/<objectKey>.json`.
//
// It behaves as the origins do where the uploader depends on it: GET answers
// 404 for a missing key; a PUT whose body does not match its signed
// x-amz-content-sha256 is refused (400); `if-none-match: *` on an existing key
// and an `if-match` with another ETag answer 412.
import { createHash } from 'node:crypto'
import {
  createReadStream,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { open } from 'node:fs/promises'
import { dirname, join, resolve, sep } from 'node:path'

export const FAKE_TARGET_HOST = 'fake-release-origin.invalid'

/** The config the uploader signs with for a fake target. Not a real credential. */
export function fakeTargetConfig() {
  return {
    accessKeyId: 'FAKE-TARGET',
    bucket: 'fake-target',
    endpointUrl: `https://${FAKE_TARGET_HOST}`,
    forcePathStyle: true,
    region: 'auto',
    secretAccessKey: 'fake-target-not-a-secret',
    sessionToken: null,
    tlsPolicy: { allowedIssuerOrganizations: ['Fake Target'], allowedSpkiSha256: [] }
  }
}

function lowerHeaders(headers = {}) {
  return Object.fromEntries(
    Object.entries(headers).map(([key, value]) => [key.toLowerCase(), String(value)])
  )
}

function respond(status, headers = {}, body = null) {
  return { body, headers: new Headers(headers), ok: status >= 200 && status < 300, status }
}

async function toBytesFile(body, path) {
  const hash = createHash('sha256')
  let size = 0
  const file = await open(path, 'w')
  try {
    const chunks =
      body instanceof Uint8Array
        ? [body]
        : body?.[Symbol.asyncIterator]
          ? body
          : [Buffer.from(body)]
    for await (const chunk of chunks) {
      const bytes = Buffer.from(chunk)
      hash.update(bytes)
      size += bytes.byteLength
      await file.write(bytes)
    }
  } finally {
    await file.close()
  }
  return { sha256: hash.digest('hex'), size }
}

/**
 * @param {string} root folder that holds the objects (created when missing)
 * @returns {{ config: object, transport: { request: Function, close: Function }, root: string, requests: object[] }}
 */
export function createFakeS3Target(root) {
  const base = resolve(root)
  mkdirSync(base, { recursive: true })
  const config = fakeTargetConfig()
  const requests = []

  const keyOf = (requestUrl) => {
    const url = new URL(requestUrl)
    if (url.host !== FAKE_TARGET_HOST)
      throw new Error(`the fake target got a request for ${url.host}`)
    const parts = url.pathname
      .split('/')
      .filter(Boolean)
      .map((part) => decodeURIComponent(part))
    if (parts[0] !== config.bucket) throw new Error(`the fake target has no bucket ${parts[0]}`)
    const key = parts.slice(1).join('/')
    const objectPath = resolve(base, key)
    if (!key || key.startsWith('.fake-s3') || !objectPath.startsWith(base + sep)) {
      throw new Error(`the fake target refuses key ${JSON.stringify(key)}`)
    }
    return { key, objectPath, metaPath: join(base, '.fake-s3', `${key}.json`) }
  }

  const readMeta = (metaPath) =>
    existsSync(metaPath) ? JSON.parse(readFileSync(metaPath, 'utf8')) : null

  const objectHeaders = (meta) => ({
    'content-length': String(meta.size),
    'content-type': meta.contentType,
    etag: meta.etag,
    // Absent on objects another uploader stored (the Linux candidate).
    ...(meta.checksumSha256 ? { 'x-amz-checksum-sha256': meta.checksumSha256 } : {}),
    ...(meta.sha256 ? { 'x-amz-meta-videorc-sha256': meta.sha256 } : {}),
    ...(meta.contentDisposition ? { 'content-disposition': meta.contentDisposition } : {})
  })

  async function request(requestUrl, init = {}) {
    const method = init.method ?? 'GET'
    const headers = lowerHeaders(init.headers)
    const { key, objectPath, metaPath } = keyOf(requestUrl)
    requests.push({ method, key })
    const meta = readMeta(metaPath)

    if (method === 'GET' || method === 'HEAD') {
      if (!meta || !existsSync(objectPath)) return respond(404)
      return respond(
        200,
        objectHeaders(meta),
        method === 'GET' ? createReadStream(objectPath) : null
      )
    }
    if (method !== 'PUT') return respond(405)

    if (headers['if-none-match'] === '*' && meta) return respond(412)
    if (headers['if-match']) {
      const want = headers['if-match'].replace(/^(?:W\/)?"(.*)"$/, '$1')
      const have = meta?.etag.replace(/^"(.*)"$/, '$1')
      if (!meta || want !== have) return respond(412)
    }
    mkdirSync(dirname(objectPath), { recursive: true })
    mkdirSync(dirname(metaPath), { recursive: true })
    const staging = `${objectPath}.fake-s3-upload`
    const written = await toBytesFile(init.body, staging)
    const declared = headers['x-amz-content-sha256']
    const length = headers['content-length']
    if (
      (declared && declared !== 'UNSIGNED-PAYLOAD' && declared !== written.sha256) ||
      (length !== undefined && Number(length) !== written.size)
    ) {
      rmSync(staging, { force: true })
      return respond(400)
    }
    renameSync(staging, objectPath)
    const next = {
      checksumSha256: Buffer.from(written.sha256, 'hex').toString('base64'),
      contentDisposition: headers['content-disposition'] ?? null,
      contentType: headers['content-type'] ?? 'application/octet-stream',
      etag: `"${written.sha256.slice(0, 32)}"`,
      sha256: headers['x-amz-meta-videorc-sha256'] ?? written.sha256,
      size: written.size
    }
    const metaStaging = `${metaPath}.tmp`
    writeFileSync(metaStaging, `${JSON.stringify(next, null, 2)}\n`)
    renameSync(metaStaging, metaPath)
    return respond(200, { etag: next.etag })
  }

  return { config, root: base, requests, transport: { close() {}, request } }
}
