import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash, generateKeyPairSync } from 'node:crypto'
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { SYMBOLS_MANIFEST_FILENAME, buildSymbolsManifest } from './gpui-release-symbols.mjs'
import {
  SYMBOLS_PRIVATE_KEY_ENV,
  SYMBOLS_PUBLIC_KEY_REPO_PATH,
  decryptSymbolsArchive,
  encryptSymbolsArchive,
  loadSymbolsPublicKey
} from './gpui-release-symbols-crypto.mjs'

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex')
const COMMIT = 'a'.repeat(40)

function writeThrowawayKeyPair(dir, prefix = 'key', modulusLength = 3072) {
  const { publicKey, privateKey } = generateKeyPairSync('rsa', {
    modulusLength,
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' }
  })
  const publicKeyPath = join(dir, `${prefix}-public.pem`)
  const privateKeyPath = join(dir, `${prefix}-private.pem`)
  writeFileSync(publicKeyPath, publicKey, 'utf8')
  writeFileSync(privateKeyPath, privateKey, { encoding: 'utf8', mode: 0o600 })
  return { publicKeyPath, privateKeyPath }
}

test('repo public key exists, never contains private key material, and validates', () => {
  const repoKeyPath = join(repoRoot, SYMBOLS_PUBLIC_KEY_REPO_PATH)
  assert.equal(existsSync(repoKeyPath), true, `missing ${SYMBOLS_PUBLIC_KEY_REPO_PATH}`)
  const pem = readFileSync(repoKeyPath, 'utf8')
  assert.doesNotMatch(pem, /PRIVATE\s+KEY/i, 'private key must never be committed to the repo')
  loadSymbolsPublicKey(repoKeyPath)
})

test('encrypt/decrypt round trip succeeds and refuses wrong key, tampered bytes, or manifest mismatch', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-sym-crypto-'))
  try {
    const keyA = writeThrowawayKeyPair(dir, 'a')
    const keyB = writeThrowawayKeyPair(dir, 'b')
    const plainBytes = Buffer.concat([
      Buffer.from('PK\x03\x04fake-windows-pdb-zip-header-'),
      Buffer.alloc(256 * 1024, 0x5a)
    ])
    const plainPath = join(dir, 'Videorc-0.39.12-win-x64-symbols.zip')
    const encPath = join(dir, 'Videorc-0.39.12-win-x64-symbols.zip.enc')
    writeFileSync(plainPath, plainBytes)

    // Missing or invalid public key must fail closed.
    await assert.rejects(
      () =>
        encryptSymbolsArchive({
          inputPath: plainPath,
          outputPath: encPath,
          publicKeyPath: join(dir, 'missing.pem')
        }),
      /public key not found/
    )
    const badPem = join(dir, 'bad.pem')
    writeFileSync(badPem, 'not a pem key')
    await assert.rejects(
      () =>
        encryptSymbolsArchive({
          inputPath: plainPath,
          outputPath: encPath,
          publicKeyPath: badPem
        }),
      /expected exactly one BEGIN PUBLIC KEY PEM block/
    )
    // Concatenated multi-block PEM or extra text before/after the block must be refused.
    const multiPem = join(dir, 'multi.pem')
    writeFileSync(
      multiPem,
      `${readFileSync(keyA.publicKeyPath, 'utf8')}\n${readFileSync(keyB.publicKeyPath, 'utf8')}`
    )
    const leadingTextPem = join(dir, 'leading.pem')
    writeFileSync(leadingTextPem, `note\n${readFileSync(keyA.publicKeyPath, 'utf8')}`)
    const trailingTextPem = join(dir, 'trailing.pem')
    writeFileSync(
      trailingTextPem,
      `${readFileSync(keyA.publicKeyPath, 'utf8')}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC\n`
    )
    for (const rejectPem of [multiPem, leadingTextPem, trailingTextPem]) {
      await assert.rejects(
        () =>
          encryptSymbolsArchive({
            inputPath: plainPath,
            outputPath: encPath,
            publicKeyPath: rejectPem
          }),
        /expected exactly one BEGIN PUBLIC KEY PEM block with no extra text/
      )
    }
    // A private key file passed to the public key loader MUST be refused.
    await assert.rejects(
      () =>
        encryptSymbolsArchive({
          inputPath: plainPath,
          outputPath: encPath,
          publicKeyPath: keyA.privateKeyPath
        }),
      /refusing private key material/
    )
    // Keys smaller than 3072-bit RSA must be refused.
    const weakKey = writeThrowawayKeyPair(dir, 'weak', 2048)
    await assert.rejects(
      () =>
        encryptSymbolsArchive({
          inputPath: plainPath,
          outputPath: encPath,
          publicKeyPath: weakKey.publicKeyPath
        }),
      /at least 3072-bit RSA/
    )
    assert.equal(existsSync(encPath), false)

    // Real encrypt with keyA public key.
    const enc = await encryptSymbolsArchive({
      inputPath: plainPath,
      outputPath: encPath,
      publicKeyPath: keyA.publicKeyPath
    })
    assert.equal(enc.plaintextSha256, sha256(plainBytes))
    assert.ok(existsSync(encPath))
    // Ciphertext must not contain plaintext payload.
    assert.equal(readFileSync(encPath).includes(Buffer.from('fake-windows-pdb-zip-header-')), false)

    // Real decrypt with keyA private key succeeds and matches byte-for-byte.
    const outPath = join(dir, 'decrypted.zip')
    const dec = await decryptSymbolsArchive({
      inputPath: encPath,
      outputPath: outPath,
      privateKeyPath: keyA.privateKeyPath,
      expectedSha256: enc.plaintextSha256,
      expectedSizeBytes: plainBytes.length
    })
    assert.equal(dec.sha256, enc.plaintextSha256)
    assert.deepEqual(readFileSync(outPath), plainBytes)

    // Wrong private key (keyB) must fail and leave no output behind.
    const wrongOut = join(dir, 'wrong-key.zip')
    await assert.rejects(
      () =>
        decryptSymbolsArchive({
          inputPath: encPath,
          outputPath: wrongOut,
          privateKeyPath: keyB.privateKeyPath
        }),
      /could not unwrap symbols archive key/
    )
    assert.equal(existsSync(wrongOut), false)
    assert.equal(existsSync(`${wrongOut}.partial`), false)

    // Tampering with ciphertext, header IV, or auth tag must fail GCM auth.
    const origEnc = readFileSync(encPath)
    for (const [label, offset] of [
      ['header-iv', 12],
      ['ciphertext', 500],
      ['auth-tag', origEnc.length - 1]
    ]) {
      const tampered = Buffer.from(origEnc)
      tampered[offset] ^= 0xff
      const tamperedPath = join(dir, `tampered-${label}.enc`)
      const tamperedOut = join(dir, `tampered-${label}.zip`)
      writeFileSync(tamperedPath, tampered)
      await assert.rejects(
        () =>
          decryptSymbolsArchive({
            inputPath: tamperedPath,
            outputPath: tamperedOut,
            privateKeyPath: keyA.privateKeyPath
          }),
        { message: /.+/ },
        label
      )
      assert.equal(existsSync(tamperedOut), false)
      assert.equal(existsSync(`${tamperedOut}.partial`), false)
    }

    // Valid ciphertext but wrong manifest digest must fail and leave no output.
    const badDigestOut = join(dir, 'bad-digest.zip')
    await assert.rejects(
      () =>
        decryptSymbolsArchive({
          inputPath: encPath,
          outputPath: badDigestOut,
          privateKeyPath: keyA.privateKeyPath,
          expectedSha256: 'f'.repeat(64)
        }),
      /SHA-256 mismatch/
    )
    assert.equal(existsSync(badDigestOut), false)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('CLI encrypt-gpui-symbols --delete-input -> decrypt-and-upload-gpui-symbols --fake-target end to end', () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-sym-cli-'))
  const targetDir = mkdtempSync(join(tmpdir(), 'videorc-sym-cli-target-'))
  try {
    const key = writeThrowawayKeyPair(dir, 'cli')
    const zipBytes = Buffer.from('PK\x03\x04windows-pdb-payload-end-to-end')
    const zipName = 'Videorc-0.39.12-win-x64-symbols.zip'
    const zipPath = join(dir, zipName)
    const encPath = `${zipPath}.enc`
    writeFileSync(zipPath, zipBytes)
    writeFileSync(`${zipPath}.sha256`, `${sha256(zipBytes)}  ${zipName}\n`)

    const manifest = buildSymbolsManifest({
      platform: 'windows',
      version: '0.39.12',
      sourceCommit: COMMIT,
      archive: zipName,
      archiveSha256: sha256(zipBytes),
      archiveSizeBytes: zipBytes.length,
      entries: [
        {
          binary: 'Videorc.exe',
          symbolFile: 'Videorc.pdb',
          idKind: 'pe-codeview-rsds',
          id: '111111112222333344445555555555551',
          sizeBytes: 100,
          sha256: sha256(Buffer.from('1'))
        },
        {
          binary: 'videorc-backend.exe',
          symbolFile: 'videorc_backend.pdb',
          idKind: 'pe-codeview-rsds',
          id: '222222223333444455556666666666661',
          sizeBytes: 100,
          sha256: sha256(Buffer.from('2'))
        },
        {
          binary: 'videorc-mcp.exe',
          symbolFile: 'videorc_mcp.pdb',
          idKind: 'pe-codeview-rsds',
          id: '333333334444555566667777777777771',
          sizeBytes: 100,
          sha256: sha256(Buffer.from('3'))
        }
      ]
    })
    const manifestPath = join(dir, SYMBOLS_MANIFEST_FILENAME)
    writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`)

    // 0. --check-key validates the public key and refuses private keys up front.
    const okKeyRun = spawnSync(
      process.execPath,
      [
        join(repoRoot, 'scripts/encrypt-gpui-symbols.mjs'),
        '--check-key',
        '--public-key',
        key.publicKeyPath
      ],
      { encoding: 'utf8' }
    )
    assert.equal(okKeyRun.status, 0, okKeyRun.stderr + okKeyRun.stdout)
    const badKeyRun = spawnSync(
      process.execPath,
      [
        join(repoRoot, 'scripts/encrypt-gpui-symbols.mjs'),
        '--check-key',
        '--public-key',
        key.privateKeyPath
      ],
      { encoding: 'utf8' }
    )
    assert.equal(badKeyRun.status, 1)
    assert.match(badKeyRun.stderr, /refusing private key material/)

    // 1. Encrypt and delete plaintext zip + sidecar (as gpui-build does).
    const encRun = spawnSync(
      process.execPath,
      [
        join(repoRoot, 'scripts/encrypt-gpui-symbols.mjs'),
        '--input',
        zipPath,
        '--output',
        encPath,
        '--public-key',
        key.publicKeyPath,
        '--delete-input'
      ],
      { encoding: 'utf8' }
    )
    assert.equal(encRun.status, 0, encRun.stderr + encRun.stdout)
    assert.equal(existsSync(encPath), true)
    assert.equal(existsSync(zipPath), false, 'plain zip must be deleted before artifact upload')
    assert.equal(existsSync(`${zipPath}.sha256`), false)

    // 2. Decrypt + verify SHA-256 + archive privately into fake origin using env var.
    const decUploadRun = spawnSync(
      process.execPath,
      [
        join(repoRoot, 'scripts/decrypt-and-upload-gpui-symbols.mjs'),
        '--platform',
        'windows',
        '--encrypted',
        encPath,
        '--manifest',
        manifestPath,
        '--release-id',
        '0.39.12-beta.1',
        '--source-commit',
        COMMIT,
        '--fake-target',
        targetDir
      ],
      {
        encoding: 'utf8',
        env: { PATH: process.env.PATH, [SYMBOLS_PRIVATE_KEY_ENV]: key.privateKeyPath }
      }
    )
    assert.equal(decUploadRun.status, 0, decUploadRun.stderr + decUploadRun.stdout)
    assert.match(decUploadRun.stdout, /FAKE TARGET: archived/)
    const archivedZip = join(targetDir, `symbols/windows/0.39.12-beta.1/${COMMIT}/${zipName}`)
    assert.deepEqual(readFileSync(archivedZip), zipBytes)

    // A manifest with path traversal in `archive` must be refused before decryption.
    const traversalManifestPath = join(dir, 'traversal-manifest.json')
    writeFileSync(
      traversalManifestPath,
      JSON.stringify({ ...manifest, archive: '../escape-win-x64-symbols.zip' })
    )
    const traversalRun = spawnSync(
      process.execPath,
      [
        join(repoRoot, 'scripts/decrypt-and-upload-gpui-symbols.mjs'),
        '--platform',
        'windows',
        '--encrypted',
        encPath,
        '--manifest',
        traversalManifestPath,
        '--release-id',
        '0.39.12-beta.1',
        '--source-commit',
        COMMIT,
        '--dry-run'
      ],
      {
        encoding: 'utf8',
        env: { PATH: process.env.PATH, [SYMBOLS_PRIVATE_KEY_ENV]: key.privateKeyPath }
      }
    )
    assert.equal(traversalRun.status, 1)
    assert.match(traversalRun.stderr, /unexpected windows symbols archive filename/)
    assert.equal(existsSync(join(dir, 'escape-win-x64-symbols.zip')), false)

    // Missing VIDEORC_SYMBOLS_PRIVATE_KEY_FILE refuses cleanly.
    const noKeyRun = spawnSync(
      process.execPath,
      [
        join(repoRoot, 'scripts/decrypt-and-upload-gpui-symbols.mjs'),
        '--platform',
        'windows',
        '--encrypted',
        encPath,
        '--manifest',
        manifestPath,
        '--release-id',
        '0.39.12-beta.1',
        '--source-commit',
        COMMIT,
        '--dry-run'
      ],
      { encoding: 'utf8', env: { PATH: process.env.PATH } }
    )
    assert.equal(noKeyRun.status, 1)
    assert.match(noKeyRun.stderr, /VIDEORC_SYMBOLS_PRIVATE_KEY_FILE/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
    rmSync(targetDir, { recursive: true, force: true })
  }
})

test(
  'withSignalCleanedTempDir removes plaintext temp folder on SIGTERM, SIGINT, and SIGHUP',
  {
    skip:
      process.platform === 'win32'
        ? 'POSIX signals terminate immediately on win32 without running handlers; decrypt-upload runs on macOS'
        : false
  },
  async () => {
    const cryptoUrl = pathToFileURL(
      join(repoRoot, 'scripts/lib/gpui-release-symbols-crypto.mjs')
    ).href
    for (const [signal, expectedCode] of [
      ['SIGTERM', 143],
      ['SIGINT', 130],
      ['SIGHUP', 129]
    ]) {
      const child = spawn(
        process.execPath,
        [
          '--input-type=module',
          '-e',
          `import { writeFileSync } from 'node:fs'; import { join } from 'node:path'; import { withSignalCleanedTempDir } from ${JSON.stringify(cryptoUrl)}; await withSignalCleanedTempDir('videorc-sym-sig-', async (dir) => { writeFileSync(join(dir, 'plain.zip.partial'), 'secret-pdb-bytes'); console.log(dir); await new Promise((resolve) => setTimeout(resolve, 30_000)); });`
        ],
        { stdio: ['ignore', 'pipe', 'pipe'] }
      )
      const tempDir = await new Promise((resolve, reject) => {
        let out = ''
        child.stdout.on('data', (chunk) => {
          out += chunk.toString('utf8')
          const line = out.trim()
          if (line) resolve(line)
        })
        child.on('error', reject)
        child.on('exit', (code) => reject(new Error(`child exited early (${code})`)))
      })
      assert.equal(existsSync(join(tempDir, 'plain.zip.partial')), true)
      child.kill(signal)
      const exitCode = await new Promise((resolve) => child.on('exit', resolve))
      assert.equal(exitCode, expectedCode, signal)
      assert.equal(existsSync(tempDir), false, `${signal} must delete temp directory`)
    }
  }
)
