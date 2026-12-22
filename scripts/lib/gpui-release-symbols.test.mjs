import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'

import { WINDOWS_PDB_BINARIES } from '../build-windows-symbols-manifest.mjs'
import { createFakeS3Target } from './fake-s3-target.mjs'
import {
  SYMBOLS_MANIFEST_FILENAME,
  assertPrivateSymbolsObjectKey,
  assertStoredSymbolsForPublish,
  assertSymbolsArchiveFilename,
  buildSymbolsManifest,
  parseElfGnuBuildIdFromReadelf,
  parseMachoUuidFromDwarfdump,
  parsePeCodeviewId,
  planPrivateSymbolsUpload,
  privateSymbolsPrefix,
  publishPrivateSymbols,
  releaseRequiresStoredSymbols,
  scanFilesForBundledSecrets,
  sha256FileStream,
  storedSymbolsPrefix,
  verifyBinariesMatchSymbolsManifest,
  verifyPrivateSymbols
} from './gpui-release-symbols.mjs'
import { RELEASE_BUNDLED_OAUTH_ENV } from './release-bundled-oauth.mjs'

const COMMIT = 'a'.repeat(40)
const OTHER_COMMIT = 'b'.repeat(40)

function makeSyntheticPeWithRsds(guidBytes, age) {
  const buf = Buffer.alloc(0x400, 0)
  buf.write('MZ', 0, 'ascii')
  const peOff = 0x80
  buf.writeUInt32LE(peOff, 0x3c)
  buf.write('PE\0\0', peOff, 'ascii')
  buf.writeUInt16LE(1, peOff + 6)
  buf.writeUInt16LE(0xf0, peOff + 20)
  const optStart = peOff + 24
  buf.writeUInt16LE(0x20b, optStart)
  const debugDirRva = 0x2000
  buf.writeUInt32LE(debugDirRva, optStart + 112 + 6 * 8)
  buf.writeUInt32LE(28, optStart + 112 + 6 * 8 + 4)
  const secStart = optStart + 0xf0
  buf.write('.rdata', secStart, 'ascii')
  buf.writeUInt32LE(0x200, secStart + 8)
  buf.writeUInt32LE(0x2000, secStart + 12)
  buf.writeUInt32LE(0x200, secStart + 16)
  buf.writeUInt32LE(0x200, secStart + 20)
  buf.writeUInt32LE(2, 0x200 + 12)
  buf.writeUInt32LE(32, 0x200 + 16)
  buf.writeUInt32LE(0x240, 0x200 + 24)
  buf.write('RSDS', 0x240, 'ascii')
  guidBytes.copy(buf, 0x244)
  buf.writeUInt32LE(age, 0x254)
  return buf
}

test('Windows PDB filenames use Cargo underscores for hyphenated binaries', () => {
  assert.deepEqual(WINDOWS_PDB_BINARIES, [
    { binary: 'Videorc.exe', pdb: 'Videorc.pdb' },
    { binary: 'videorc-backend.exe', pdb: 'videorc_backend.pdb' },
    { binary: 'videorc-mcp.exe', pdb: 'videorc_mcp.pdb' }
  ])
})

test('releaseRequiresStoredSymbols exempts 0.39.11 and older, enforces 0.39.12+', () => {
  assert.equal(releaseRequiresStoredSymbols('0.39.10'), false)
  assert.equal(releaseRequiresStoredSymbols('0.39.11'), false)
  assert.equal(releaseRequiresStoredSymbols('0.39.11-beta.1'), false)
  assert.equal(releaseRequiresStoredSymbols('0.39.12'), true)
  assert.equal(releaseRequiresStoredSymbols('0.39.12-beta.1'), true)
  assert.equal(releaseRequiresStoredSymbols('0.40.0'), true)
  assert.equal(releaseRequiresStoredSymbols('1.0.0'), true)
})

test('storedSymbolsPrefix uses the Linux candidate prefix for Linux and symbols/ for Mac & Windows', () => {
  assert.equal(
    storedSymbolsPrefix({ platform: 'linux', releaseId: '0.39.12-beta.1', sourceCommit: COMMIT }),
    `candidates/linux-alpha/0.39.12-beta.1/${COMMIT}/gpui/symbols`
  )
  assert.equal(
    storedSymbolsPrefix({ platform: 'macos', releaseId: '0.39.12-beta.1', sourceCommit: COMMIT }),
    `symbols/macos/0.39.12-beta.1/${COMMIT}`
  )
  assert.equal(
    storedSymbolsPrefix({ platform: 'windows', releaseId: '0.39.12-beta.1', sourceCommit: COMMIT }),
    `symbols/windows/0.39.12-beta.1/${COMMIT}`
  )
})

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

  const guid = Buffer.from([
    0x67, 0x45, 0x23, 0x01, 0xab, 0x89, 0xef, 0xcd, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10
  ])
  const pe = makeSyntheticPeWithRsds(guid, 1)
  assert.equal(parsePeCodeviewId(pe), '0123456789ABCDEFFEDCBA98765432101')
  assert.equal(parsePeCodeviewId(Buffer.from('not a pe')), null)
})

test('scanFilesForBundledSecrets catches leaked OAuth values and fails closed when requireAllOauthEnv lacks vars', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-sym-scan-'))
  try {
    const clean = join(dir, 'clean.pdb')
    const leaked = join(dir, 'leaked.pdb')
    writeFileSync(clean, 'ordinary debug symbols only')
    writeFileSync(leaked, 'prefix super-secret-kick-value suffix')

    // Missing OAuth env fails closed in release mode (never silently checkedEnvCount=0).
    const missingEnv = await scanFilesForBundledSecrets({
      files: [clean],
      env: {},
      requireAllOauthEnv: true
    })
    assert.equal(missingEnv.ok, false)
    assert.equal(missingEnv.checkedEnvCount, 0)
    assert.equal(missingEnv.findings.length, RELEASE_BUNDLED_OAUTH_ENV.length)

    const fullEnv = Object.fromEntries(
      RELEASE_BUNDLED_OAUTH_ENV.map((name) => [name, `secret-${name.toLowerCase()}`])
    )
    fullEnv.VIDEORC_BUNDLED_KICK_CLIENT_SECRET = 'super-secret-kick-value'

    const pass = await scanFilesForBundledSecrets({
      files: [clean],
      env: fullEnv,
      requireAllOauthEnv: true
    })
    assert.equal(pass.ok, true)
    assert.equal(pass.checkedEnvCount, RELEASE_BUNDLED_OAUTH_ENV.length)

    const fail = await scanFilesForBundledSecrets({
      files: [clean, leaked],
      env: fullEnv,
      requireAllOauthEnv: true
    })
    assert.equal(fail.ok, false)
    assert.equal(fail.findings.length, 1)
    assert.match(fail.findings[0], /leaked\.pdb.*VIDEORC_BUNDLED_KICK_CLIENT_SECRET/)
    assert.doesNotMatch(fail.findings[0], /super-secret-kick-value/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('assertPrivateSymbolsObjectKey isolates symbols strictly from public release lanes', () => {
  const scope = { platform: 'macos', releaseId: '0.39.12-beta.1', sourceCommit: COMMIT }
  assert.equal(privateSymbolsPrefix(scope), `symbols/macos/0.39.12-beta.1/${COMMIT}`)
  assert.doesNotThrow(() =>
    assertPrivateSymbolsObjectKey(
      `symbols/macos/0.39.12-beta.1/${COMMIT}/Videorc-0.39.12-mac-arm64-symbols.tar.gz`,
      scope
    )
  )
  for (const bad of [
    'releases/macos/0.39.12-beta.1/Videorc-0.39.12-mac-arm64.dmg',
    'updates/gpui/macos/latest-mac.yml',
    'changelog/changelog.json',
    `symbols/macos/0.39.12-beta.1/${COMMIT}/release.json`,
    `symbols/macos/0.39.12-beta.1/${COMMIT}/Videorc.dmg`,
    `symbols/windows/0.39.12-beta.1/${COMMIT}/Videorc-0.39.12-win-x64-symbols.zip`,
    `symbols/macos/0.39.12-beta.1/${COMMIT}/../escape.tar.gz`
  ]) {
    assert.throws(() => assertPrivateSymbolsObjectKey(bad, scope), bad)
  }
  assert.throws(() => assertSymbolsArchiveFilename('macos', 'Videorc-0.39.12-mac-arm64.dmg'))
  assert.doesNotThrow(() =>
    assertSymbolsArchiveFilename('windows', 'Videorc-0.39.12-win-x64-symbols.zip')
  )
})

test('verifyBinariesMatchSymbolsManifest refuses missing or mismatched IDs', () => {
  const manifest = buildSymbolsManifest({
    platform: 'macos',
    version: '0.39.12',
    releaseId: '0.39.12-beta.1',
    sourceCommit: COMMIT,
    archive: 'Videorc-0.39.12-mac-arm64-symbols.tar.gz',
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
    expectedVersion: '0.39.12',
    expectedReleaseId: '0.39.12-beta.1',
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
    expectedVersion: '0.39.12',
    expectedReleaseId: '0.39.12-beta.1',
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

test('plans, refuses mislabelled commit/version, uploads create-only, and enforces pre-publish gate', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-sym-upload-'))
  const targetDir = mkdtempSync(join(tmpdir(), 'videorc-sym-fake-s3-'))
  try {
    const archivePath = join(dir, 'Videorc-0.39.12-mac-arm64-symbols.tar.gz')
    writeFileSync(archivePath, 'fake-dsym-tarball-bytes')
    const archiveSha = await sha256FileStream(archivePath)
    const manifest = buildSymbolsManifest({
      platform: 'macos',
      version: '0.39.12',
      sourceCommit: COMMIT,
      archive: 'Videorc-0.39.12-mac-arm64-symbols.tar.gz',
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
        },
        {
          binary: 'videorc-backend',
          symbolFile: 'symbols/videorc-backend.dSYM/Contents/Resources/DWARF/videorc-backend',
          idKind: 'macho-uuid',
          id: '22222222-2222-3333-4444-555555555555',
          sizeBytes: 12,
          sha256: 'd'.repeat(64)
        },
        {
          binary: 'videorc-mcp',
          symbolFile: 'symbols/videorc-mcp.dSYM/Contents/Resources/DWARF/videorc-mcp',
          idKind: 'macho-uuid',
          id: '33333333-2222-3333-4444-555555555555',
          sizeBytes: 12,
          sha256: 'e'.repeat(64)
        }
      ]
    })
    writeFileSync(join(dir, SYMBOLS_MANIFEST_FILENAME), `${JSON.stringify(manifest, null, 2)}\n`)

    // Refuses mislabelled commit or releaseId version before uploading.
    await assert.rejects(
      () =>
        planPrivateSymbolsUpload({
          platform: 'macos',
          filePath: archivePath,
          releaseId: '0.39.12-beta.1',
          sourceCommit: OTHER_COMMIT
        }),
      /sourceCommit/
    )
    await assert.rejects(
      () =>
        planPrivateSymbolsUpload({
          platform: 'macos',
          filePath: archivePath,
          releaseId: '0.39.13-beta.1',
          sourceCommit: COMMIT
        }),
      /does not match --release-id/
    )

    const fake = createFakeS3Target(targetDir)
    const targets = [{ name: 'fake', config: fake.config }]
    const transportFor = () => fake.transport
    const binaryIds = {
      Videorc: '11111111-2222-3333-4444-555555555555',
      'videorc-backend': '22222222-2222-3333-4444-555555555555',
      'videorc-mcp': '33333333-2222-3333-4444-555555555555'
    }

    // 0.39.11 is exempted by version; 0.39.12 is refused before symbols are stored.
    const exempt = await assertStoredSymbolsForPublish({
      platform: 'macos',
      version: '0.39.11',
      releaseId: '0.39.11-beta.1',
      sourceCommit: COMMIT,
      binaryIds,
      targets,
      transportFor
    })
    assert.equal(exempt.required, false)

    await assert.rejects(
      () =>
        assertStoredSymbolsForPublish({
          platform: 'macos',
          version: '0.39.12',
          releaseId: '0.39.12-beta.1',
          sourceCommit: COMMIT,
          binaryIds,
          targets,
          transportFor
        }),
      /stored symbols manifest missing/
    )

    // After archiving symbols, matching IDs pass and mismatched IDs are refused.
    const plan = await planPrivateSymbolsUpload({
      platform: 'macos',
      filePath: archivePath,
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT
    })
    assert.equal(plan.artifacts.length, 3)
    assert.ok(
      plan.artifacts.every((a) => a.objectKey.startsWith(`symbols/macos/0.39.12-beta.1/${COMMIT}/`))
    )
    assert.ok(plan.artifacts.every((a) => a.immutable === true))

    await publishPrivateSymbols({ plan, targets, transportFor })
    const verified = await verifyPrivateSymbols({ plan, targets, transportFor })
    assert.equal(verified.length, 3)
    assert.ok(verified.every((entry) => entry.state === 'identical'))

    const gatedPass = await assertStoredSymbolsForPublish({
      platform: 'macos',
      version: '0.39.12',
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT,
      binaryIds,
      targets,
      transportFor
    })
    assert.equal(gatedPass.required, true)

    await assert.rejects(
      () =>
        assertStoredSymbolsForPublish({
          platform: 'macos',
          version: '0.39.12',
          releaseId: '0.39.12-beta.1',
          sourceCommit: COMMIT,
          binaryIds: { ...binaryIds, Videorc: '99999999-9999-9999-9999-999999999999' },
          targets,
          transportFor
        }),
      /ID mismatch/
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
    rmSync(targetDir, { recursive: true, force: true })
  }
})
