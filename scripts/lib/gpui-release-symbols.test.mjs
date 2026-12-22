import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'

import { createFakeS3Target } from './fake-s3-target.mjs'
import {
  SYMBOLS_MANIFEST_FILENAME,
  assertPrivateSymbolsObjectKey,
  assertSymbolsArchiveFilename,
  buildSymbolsManifest,
  parseElfGnuBuildIdFromReadelf,
  parseMachoUuidFromDwarfdump,
  parsePeCodeviewId,
  planPrivateSymbolsUpload,
  privateSymbolsPrefix,
  publishPrivateSymbols,
  scanFilesForBundledSecrets,
  sha256FileStream,
  verifyBinariesMatchSymbolsManifest,
  verifyPrivateSymbols
} from './gpui-release-symbols.mjs'

const COMMIT = 'a'.repeat(40)

function makeSyntheticPeWithRsds(guidBytes, age) {
  const buf = Buffer.alloc(0x400, 0)
  // DOS header
  buf.write('MZ', 0, 'ascii')
  const peOff = 0x80
  buf.writeUInt32LE(peOff, 0x3c)
  // PE signature + COFF header (1 section, optional header size 0xf0)
  buf.write('PE\0\0', peOff, 'ascii')
  buf.writeUInt16LE(1, peOff + 6)
  buf.writeUInt16LE(0xf0, peOff + 20)
  // Optional header PE32+ (magic 0x20b), DataDirectory[6] at optStart + 112 + 48
  const optStart = peOff + 24
  buf.writeUInt16LE(0x20b, optStart)
  const debugDirRva = 0x2000
  buf.writeUInt32LE(debugDirRva, optStart + 112 + 6 * 8)
  buf.writeUInt32LE(28, optStart + 112 + 6 * 8 + 4)
  // Section header 0 (.rdata): VirtualSize=0x200, VirtualAddress=0x2000, RawSize=0x200, RawPtr=0x200
  const secStart = optStart + 0xf0
  buf.write('.rdata', secStart, 'ascii')
  buf.writeUInt32LE(0x200, secStart + 8)
  buf.writeUInt32LE(0x2000, secStart + 12)
  buf.writeUInt32LE(0x200, secStart + 16)
  buf.writeUInt32LE(0x200, secStart + 20)
  // IMAGE_DEBUG_DIRECTORY at file offset 0x200 (Type=2 CodeView, SizeOfData=32, PointerToRawData=0x240)
  buf.writeUInt32LE(2, 0x200 + 12)
  buf.writeUInt32LE(32, 0x200 + 16)
  buf.writeUInt32LE(0x240, 0x200 + 24)
  // RSDS payload at file offset 0x240
  buf.write('RSDS', 0x240, 'ascii')
  guidBytes.copy(buf, 0x244)
  buf.writeUInt32LE(age, 0x254)
  return buf
}

test('parses ELF GNU Build ID, Mach-O UUID, and Windows PE CodeView RSDS IDs', () => {
  assert.equal(
    parseElfGnuBuildIdFromReadelf(
      'Displaying notes found in: .note.gnu.build-id\n  Build ID: BB806397AE74DA40A19B0F05ADE8479C7CFFAE0F\n'
    ),
    'bb806397ae74da40a19b0f05ade8479c7cffae0f'
  )
  assert.equal(parseElfGnuBuildIdFromReadelf('no build id'), null)

  assert.equal(
    parseMachoUuidFromDwarfdump(
      'UUID: 01234567-89ab-cdef-fedc-ba9876543210 (arm64) Videorc.app/Contents/MacOS/Videorc\n'
    ),
    '01234567-89AB-CDEF-FEDC-BA9876543210'
  )
  assert.equal(parseMachoUuidFromDwarfdump('no uuid'), null)

  // Mixed-endian Microsoft GUID bytes: 01234567-89ab-cdef-fedc-ba9876543210, age=1
  const guid = Buffer.from([
    0x67, 0x45, 0x23, 0x01, 0xab, 0x89, 0xef, 0xcd, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10
  ])
  const pe = makeSyntheticPeWithRsds(guid, 1)
  assert.equal(parsePeCodeviewId(pe), '0123456789ABCDEFFEDCBA98765432101')
  assert.equal(parsePeCodeviewId(Buffer.from('not a pe')), null)
})

test('scanFilesForBundledSecrets catches leaked OAuth values without printing them', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-sym-scan-'))
  try {
    const clean = join(dir, 'clean.pdb')
    const leaked = join(dir, 'leaked.pdb')
    writeFileSync(clean, 'ordinary debug symbols only')
    writeFileSync(leaked, 'prefix super-secret-kick-value suffix')
    const env = { VIDEORC_BUNDLED_KICK_CLIENT_SECRET: 'super-secret-kick-value' }

    const pass = await scanFilesForBundledSecrets({ files: [clean], env })
    assert.equal(pass.ok, true)
    assert.equal(pass.checkedEnvCount, 1)

    const fail = await scanFilesForBundledSecrets({ files: [clean, leaked], env })
    assert.equal(fail.ok, false)
    assert.equal(fail.findings.length, 1)
    assert.match(fail.findings[0], /leaked\.pdb.*VIDEORC_BUNDLED_KICK_CLIENT_SECRET/)
    assert.doesNotMatch(fail.findings[0], /super-secret-kick-value/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('assertPrivateSymbolsObjectKey isolates symbols strictly from public release lanes', () => {
  const scope = { platform: 'macos', releaseId: '0.39.11-beta.1', sourceCommit: COMMIT }
  assert.equal(privateSymbolsPrefix(scope), `symbols/macos/0.39.11-beta.1/${COMMIT}`)
  assert.doesNotThrow(() =>
    assertPrivateSymbolsObjectKey(
      `symbols/macos/0.39.11-beta.1/${COMMIT}/Videorc-0.39.11-mac-arm64-symbols.tar.gz`,
      scope
    )
  )
  for (const bad of [
    `releases/macos/0.39.11-beta.1/Videorc-0.39.11-mac-arm64.dmg`,
    `updates/gpui/macos/latest-mac.yml`,
    `changelog/changelog.json`,
    `symbols/macos/0.39.11-beta.1/${COMMIT}/release.json`,
    `symbols/macos/0.39.11-beta.1/${COMMIT}/Videorc.dmg`,
    `symbols/windows/0.39.11-beta.1/${COMMIT}/Videorc-0.39.11-win-x64-symbols.zip`,
    `symbols/macos/0.39.11-beta.1/${COMMIT}/../escape.tar.gz`
  ]) {
    assert.throws(() => assertPrivateSymbolsObjectKey(bad, scope), bad)
  }
  assert.throws(() => assertSymbolsArchiveFilename('macos', 'Videorc-0.39.11-mac-arm64.dmg'))
  assert.doesNotThrow(() =>
    assertSymbolsArchiveFilename('windows', 'Videorc-0.39.11-win-x64-symbols.zip')
  )
})

test('verifyBinariesMatchSymbolsManifest refuses missing or mismatched IDs', () => {
  const manifest = buildSymbolsManifest({
    platform: 'macos',
    version: '0.39.11',
    releaseId: '0.39.11-beta.1',
    sourceCommit: COMMIT,
    archive: 'Videorc-0.39.11-mac-arm64-symbols.tar.gz',
    archiveSha256: 'b'.repeat(64),
    archiveSizeBytes: 1024,
    entries: [
      {
        binary: 'Videorc',
        symbolFile: 'symbols/Videorc.dSYM/Contents/Resources/DWARF/Videorc',
        idKind: 'macho-uuid',
        id: '11111111-2222-3333-4444-555555555555',
        sizeBytes: 100,
        sha256: 'c'.repeat(64)
      },
      {
        binary: 'videorc-backend',
        symbolFile: 'symbols/videorc-backend.dSYM/Contents/Resources/DWARF/videorc-backend',
        idKind: 'macho-uuid',
        id: 'AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE',
        sizeBytes: 200,
        sha256: 'd'.repeat(64)
      },
      {
        binary: 'videorc-mcp',
        symbolFile: 'symbols/videorc-mcp.dSYM/Contents/Resources/DWARF/videorc-mcp',
        idKind: 'macho-uuid',
        id: '99999999-8888-7777-6666-555555555555',
        sizeBytes: 50,
        sha256: 'e'.repeat(64)
      }
    ]
  })

  const ok = verifyBinariesMatchSymbolsManifest({
    manifest,
    expectedPlatform: 'macos',
    expectedReleaseId: '0.39.11-beta.1',
    expectedSourceCommit: COMMIT,
    binaryIds: {
      Videorc: '11111111-2222-3333-4444-555555555555',
      'videorc-backend': 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',
      'videorc-mcp': '99999999-8888-7777-6666-555555555555'
    }
  })
  assert.equal(ok.ok, true)

  const mismatch = verifyBinariesMatchSymbolsManifest({
    manifest,
    expectedPlatform: 'macos',
    expectedReleaseId: '0.39.11-beta.1',
    expectedSourceCommit: COMMIT,
    binaryIds: {
      Videorc: '00000000-0000-0000-0000-000000000000',
      'videorc-backend': 'AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE',
      'videorc-mcp': null
    }
  })
  assert.equal(mismatch.ok, false)
  assert.equal(mismatch.problems.length, 2)
})

test('plans, uploads create-only, and verifies private symbols on a fake S3 target', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-sym-upload-'))
  const targetDir = mkdtempSync(join(tmpdir(), 'videorc-sym-fake-s3-'))
  try {
    const archivePath = join(dir, 'Videorc-0.39.11-mac-arm64-symbols.tar.gz')
    writeFileSync(archivePath, 'fake-dsym-tarball-bytes')
    const archiveSha = await sha256FileStream(archivePath)
    const manifest = buildSymbolsManifest({
      platform: 'macos',
      version: '0.39.11',
      archive: 'Videorc-0.39.11-mac-arm64-symbols.tar.gz',
      archiveSha256: archiveSha,
      archiveSizeBytes: Buffer.byteLength('fake-dsym-tarball-bytes'),
      entries: [
        {
          binary: 'Videorc',
          symbolFile: 'symbols/Videorc.dSYM/Contents/Resources/DWARF/Videorc',
          idKind: 'macho-uuid',
          id: '11111111-2222-3333-4444-555555555555',
          sizeBytes: 12,
          sha256: 'c'.repeat(64)
        }
      ]
    })
    writeFileSync(join(dir, SYMBOLS_MANIFEST_FILENAME), `${JSON.stringify(manifest, null, 2)}\n`)

    const plan = await planPrivateSymbolsUpload({
      platform: 'macos',
      filePath: archivePath,
      releaseId: '0.39.11-beta.1',
      sourceCommit: COMMIT
    })
    assert.equal(plan.artifacts.length, 3)
    assert.ok(
      plan.artifacts.every((a) => a.objectKey.startsWith(`symbols/macos/0.39.11-beta.1/${COMMIT}/`))
    )
    assert.ok(plan.artifacts.every((a) => a.immutable === true))

    const fake = createFakeS3Target(targetDir)
    const targets = [{ name: 'fake', config: fake.config }]
    const transportFor = () => fake.transport

    await publishPrivateSymbols({ plan, targets, transportFor })
    const verified = await verifyPrivateSymbols({ plan, targets, transportFor })
    assert.equal(verified.length, 3)
    assert.ok(verified.every((entry) => entry.state === 'identical'))

    // Idempotent repeat of identical bytes succeeds.
    await publishPrivateSymbols({ plan, targets, transportFor })
  } finally {
    rmSync(dir, { recursive: true, force: true })
    rmSync(targetDir, { recursive: true, force: true })
  }
})
