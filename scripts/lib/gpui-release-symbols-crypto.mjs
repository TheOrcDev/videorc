// Plan 280: streaming hybrid public-key encryption for short-lived Windows
// debug symbol handoff artifacts (`Videorc-<V>-win-x64-symbols.zip.enc`).
//
// Envelope format (`VRCENC01`, zero external dependencies — Node `node:crypto`):
//   [0..8]               ASCII magic "VRCENC01"
//   [8..10]              uint16BE wrappedKeyLength (L, 256..1024 bytes)
//   [10..22]             12-byte random AES-256-GCM IV
//   [22..22+L]           RSA-OAEP (SHA-256) wrapped 32-byte random AES-256 key
//   [22+L..size-16]      AES-256-GCM ciphertext (header [0..22+L] bound as AAD)
//   [size-16..size]      16-byte AES-256-GCM authentication tag
//
// The public key lives in the repo (`config/release-windows-symbols-public.pem`);
// the private key stays only on the release Mac and is passed via the
// `VIDEORC_SYMBOLS_PRIVATE_KEY_FILE` environment variable (never in GitHub,
// repo, logs, or CLI arguments).

import {
  constants,
  createCipheriv,
  createDecipheriv,
  createHash,
  createPrivateKey,
  createPublicKey,
  privateDecrypt,
  publicEncrypt,
  randomBytes
} from 'node:crypto'
import {
  closeSync,
  createReadStream,
  createWriteStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readSync,
  renameSync,
  rmSync,
  statSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { pipeline } from 'node:stream/promises'

export const SYMBOLS_ENVELOPE_MAGIC = Buffer.from('VRCENC01', 'ascii')
export const SYMBOLS_PUBLIC_KEY_REPO_PATH = 'config/release-windows-symbols-public.pem'
export const SYMBOLS_PRIVATE_KEY_ENV = 'VIDEORC_SYMBOLS_PRIVATE_KEY_FILE'

const HEADER_FIXED_BYTES = 8 + 2 + 12 // magic + wrappedKeyLen + iv
const AES_KEY_BYTES = 32
const GCM_IV_BYTES = 12
const GCM_TAG_BYTES = 16
const MIN_RSA_MODULUS_BITS = 3072
const MIN_WRAPPED_KEY_BYTES = 384
const MAX_WRAPPED_KEY_BYTES = 1024

export function loadSymbolsPublicKey(publicKeyPath) {
  if (!publicKeyPath || !existsSync(publicKeyPath)) {
    throw new Error(
      `Windows symbols public key not found at ${publicKeyPath ?? '(missing)'}; refusing to proceed without encryption`
    )
  }
  const pem = readFileSync(publicKeyPath, 'utf8')
  if (/PRIVATE\s+KEY/i.test(pem)) {
    throw new Error(
      `refusing private key material at public key path ${publicKeyPath} (a private key must never be stored in the repo)`
    )
  }
  const trimmed = pem.trim()
  if (
    !/^-----BEGIN PUBLIC KEY-----\r?\n(?:[A-Za-z0-9+/]{1,76}\r?\n)*[A-Za-z0-9+/]{1,76}={0,2}\r?\n-----END PUBLIC KEY-----$/.test(
      trimmed
    )
  ) {
    throw new Error(
      `expected exactly one BEGIN PUBLIC KEY PEM block with no extra text at ${publicKeyPath}`
    )
  }
  let key
  try {
    key = createPublicKey(pem)
  } catch (error) {
    throw new Error(
      `invalid Windows symbols public key at ${publicKeyPath}: ${error instanceof Error ? error.message : error}`
    )
  }
  if (key.asymmetricKeyType !== 'rsa') {
    throw new Error(`Windows symbols public key must be RSA (got ${String(key.asymmetricKeyType)})`)
  }
  const bits = key.asymmetricKeyDetails?.modulusLength ?? 0
  if (bits < MIN_RSA_MODULUS_BITS) {
    throw new Error(
      `Windows symbols public key must be at least ${MIN_RSA_MODULUS_BITS}-bit RSA (got ${bits})`
    )
  }
  return key
}

export function loadSymbolsPrivateKey(privateKeyPath) {
  if (!privateKeyPath || !existsSync(privateKeyPath)) {
    throw new Error(
      `symbols private key file not found (set ${SYMBOLS_PRIVATE_KEY_ENV} to the release Mac private key path)`
    )
  }
  const pem = readFileSync(privateKeyPath, 'utf8')
  let key
  try {
    key = createPrivateKey(pem)
  } catch (error) {
    throw new Error(
      `invalid symbols private key: ${error instanceof Error ? error.message : error}`
    )
  }
  if (key.asymmetricKeyType !== 'rsa') {
    throw new Error(`symbols private key must be RSA (got ${String(key.asymmetricKeyType)})`)
  }
  return key
}

/**
 * Streams `inputPath` into `outputPath` encrypted with a fresh random
 * AES-256-GCM key wrapped under `publicKeyPath` (RSA-OAEP SHA-256).
 * Writes atomically via `.partial` and computes both plaintext and ciphertext
 * SHA-256 digests in one pass.
 */
export async function encryptSymbolsArchive({ inputPath, outputPath, publicKeyPath }) {
  if (!inputPath || !existsSync(inputPath)) {
    throw new Error(`symbols archive not found: ${inputPath}`)
  }
  const inputSize = statSync(inputPath).size
  if (inputSize <= 0) {
    throw new Error(`symbols archive is empty: ${inputPath}`)
  }
  const publicKey = loadSymbolsPublicKey(publicKeyPath)
  const dek = randomBytes(AES_KEY_BYTES)
  const iv = randomBytes(GCM_IV_BYTES)
  const wrappedKey = publicEncrypt(
    {
      key: publicKey,
      padding: constants.RSA_PKCS1_OAEP_PADDING,
      oaepHash: 'sha256'
    },
    dek
  )
  const header = Buffer.alloc(HEADER_FIXED_BYTES + wrappedKey.length)
  SYMBOLS_ENVELOPE_MAGIC.copy(header, 0)
  header.writeUInt16BE(wrappedKey.length, 8)
  iv.copy(header, 10)
  wrappedKey.copy(header, HEADER_FIXED_BYTES)

  mkdirSync(dirname(outputPath), { recursive: true })
  const partialPath = `${outputPath}.partial`
  rmSync(partialPath, { force: true })

  const cipher = createCipheriv('aes-256-gcm', dek, iv)
  cipher.setAAD(header)
  const plainHash = createHash('sha256')
  const encHash = createHash('sha256')
  encHash.update(header)

  const out = createWriteStream(partialPath)
  try {
    await new Promise((resolve, reject) => {
      out.write(header, (err) => (err ? reject(err) : resolve()))
    })
    const input = createReadStream(inputPath)
    input.on('data', (chunk) => plainHash.update(chunk))
    cipher.on('data', (chunk) => encHash.update(chunk))
    await pipeline(
      input,
      cipher,
      async function* (source) {
        for await (const chunk of source) {
          yield chunk
        }
        const tag = cipher.getAuthTag()
        encHash.update(tag)
        yield tag
      },
      out
    )
    renameSync(partialPath, outputPath)
    return {
      outputPath,
      inputSizeBytes: inputSize,
      outputSizeBytes: statSync(outputPath).size,
      plaintextSha256: plainHash.digest('hex'),
      encryptedSha256: encHash.digest('hex')
    }
  } catch (error) {
    rmSync(partialPath, { force: true })
    throw error
  } finally {
    dek.fill(0)
  }
}

function readExactBytes(fd, length, position) {
  const buf = Buffer.alloc(length)
  let offset = 0
  while (offset < length) {
    const read = readSync(fd, buf, offset, length - offset, position + offset)
    if (read <= 0) {
      throw new Error('encrypted symbols archive is truncated')
    }
    offset += read
  }
  return buf
}

/**
 * Streams decryption of an encrypted symbols archive (`VRCENC01`) using
 * `privateKeyPath`. Verifies the GCM auth tag (bound to header AAD) and,
 * when provided, verifies `expectedSha256` and `expectedSizeBytes` against
 * the decrypted plaintext before moving the file into place. On any failure
 * (wrong key, tampered header/ciphertext/tag, digest mismatch), deletes the
 * partial output and throws.
 */
export async function decryptSymbolsArchive({
  inputPath,
  outputPath,
  privateKeyPath,
  expectedSha256 = null,
  expectedSizeBytes = null
}) {
  if (!inputPath || !existsSync(inputPath)) {
    throw new Error(`encrypted symbols archive not found: ${inputPath}`)
  }
  const totalSize = statSync(inputPath).size
  if (totalSize < HEADER_FIXED_BYTES + MIN_WRAPPED_KEY_BYTES + GCM_TAG_BYTES + 1) {
    throw new Error(`encrypted symbols archive is too small to be valid (${totalSize} bytes)`)
  }
  const privateKey = loadSymbolsPrivateKey(privateKeyPath)

  let header
  let iv
  let wrappedKey
  let authTag
  let ciphertextStart
  let ciphertextEnd
  const fd = openSync(inputPath, 'r')
  try {
    const fixed = readExactBytes(fd, HEADER_FIXED_BYTES, 0)
    if (!fixed.subarray(0, 8).equals(SYMBOLS_ENVELOPE_MAGIC)) {
      throw new Error('encrypted symbols archive has invalid header magic (expected VRCENC01)')
    }
    const wrappedKeyLen = fixed.readUInt16BE(8)
    if (wrappedKeyLen < MIN_WRAPPED_KEY_BYTES || wrappedKeyLen > MAX_WRAPPED_KEY_BYTES) {
      throw new Error(`encrypted symbols archive has invalid wrapped key length (${wrappedKeyLen})`)
    }
    ciphertextStart = HEADER_FIXED_BYTES + wrappedKeyLen
    ciphertextEnd = totalSize - GCM_TAG_BYTES
    if (ciphertextEnd <= ciphertextStart) {
      throw new Error('encrypted symbols archive has empty ciphertext')
    }
    iv = fixed.subarray(10, HEADER_FIXED_BYTES)
    wrappedKey = readExactBytes(fd, wrappedKeyLen, HEADER_FIXED_BYTES)
    header = Buffer.concat([fixed, wrappedKey])
    authTag = readExactBytes(fd, GCM_TAG_BYTES, ciphertextEnd)
  } finally {
    closeSync(fd)
  }

  let dek
  try {
    dek = privateDecrypt(
      {
        key: privateKey,
        padding: constants.RSA_PKCS1_OAEP_PADDING,
        oaepHash: 'sha256'
      },
      wrappedKey
    )
  } catch {
    throw new Error('could not unwrap symbols archive key (wrong private key or corrupt header)')
  }
  if (dek.length !== AES_KEY_BYTES) {
    dek.fill(0)
    throw new Error(`unwrapped symbols key has unexpected length (${dek.length} bytes)`)
  }

  mkdirSync(dirname(outputPath), { recursive: true })
  const partialPath = `${outputPath}.partial`
  rmSync(partialPath, { force: true })

  const decipher = createDecipheriv('aes-256-gcm', dek, iv)
  decipher.setAAD(header)
  decipher.setAuthTag(authTag)
  const plainHash = createHash('sha256')
  let plainBytes = 0

  try {
    const ciphertextStream = createReadStream(inputPath, {
      start: ciphertextStart,
      end: ciphertextEnd - 1
    })
    const out = createWriteStream(partialPath)
    await pipeline(
      ciphertextStream,
      decipher,
      async function* (source) {
        for await (const chunk of source) {
          plainHash.update(chunk)
          plainBytes += chunk.length
          yield chunk
        }
      },
      out
    )
    const actualSha256 = plainHash.digest('hex')
    if (expectedSha256 && actualSha256 !== expectedSha256.toLowerCase()) {
      throw new Error(
        `decrypted symbols archive SHA-256 mismatch: got ${actualSha256}, manifest expects ${expectedSha256}`
      )
    }
    if (expectedSizeBytes !== null && plainBytes !== expectedSizeBytes) {
      throw new Error(
        `decrypted symbols archive size mismatch: got ${plainBytes}, manifest expects ${expectedSizeBytes}`
      )
    }
    renameSync(partialPath, outputPath)
    return {
      outputPath,
      sha256: actualSha256,
      sizeBytes: plainBytes
    }
  } catch (error) {
    rmSync(partialPath, { force: true })
    throw error
  } finally {
    dek.fill(0)
  }
}

/**
 * Creates a temporary directory and removes it on normal completion, errors,
 * `SIGINT` (Ctrl-C), `SIGTERM`, and `SIGHUP` (closed terminal) so interrupted
 * decryptions never leave plaintext symbol archives behind.
 */
export async function withSignalCleanedTempDir(prefix, fn) {
  const dir = mkdtempSync(join(tmpdir(), prefix))
  const cleanup = () => {
    try {
      rmSync(dir, { recursive: true, force: true })
    } catch {
      // Best-effort cleanup on exit/signal.
    }
  }
  const onSigint = () => {
    cleanup()
    process.exit(130)
  }
  const onSigterm = () => {
    cleanup()
    process.exit(143)
  }
  const onSighup = () => {
    cleanup()
    process.exit(129)
  }
  process.once('SIGINT', onSigint)
  process.once('SIGTERM', onSigterm)
  process.once('SIGHUP', onSighup)
  try {
    return await fn(dir)
  } finally {
    process.removeListener('SIGINT', onSigint)
    process.removeListener('SIGTERM', onSigterm)
    process.removeListener('SIGHUP', onSighup)
    cleanup()
  }
}
