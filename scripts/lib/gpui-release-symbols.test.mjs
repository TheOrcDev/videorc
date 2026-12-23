import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { WINDOWS_PDB_BINARIES } from '../build-windows-symbols-manifest.mjs'
import { createFakeS3Target } from './fake-s3-target.mjs'
import {
  SYMBOLS_MANIFEST_FILENAME,
  assertPrivateSymbolsObjectKey,
  assertStoredSymbolsForPublish,
  assertSymbolsArchiveFilename,
  buildSymbolsManifest,
  inspectStoredSymbolsForDryRun,
  parseElfDebugLineSizeFromReadelf,
  parseElfGnuBuildIdFromReadelf,
  parseMachoDebugLineSizeFromOtool,
  parseMachoUuidFromDwarfdump,
  parseOwnSourceLocationFromAddr2line,
  parseOwnSourceLocationFromAtos,
  parseOwnTextSymbolFromNmLine,
  parsePeCodeviewId,
  planPrivateSymbolsUpload,
  privateSymbolsPrefix,
  publishPrivateSymbols,
  readPackagedBinaryIds,
  releaseRequiresStoredSymbols,
  scanFilesForBundledSecrets,
  selectEvenlySpaced,
  sha256FileStream,
  storedSymbolsPrefix,
  verifyBinariesMatchSymbolsManifest,
  verifyPrivateSymbols
} from './gpui-release-symbols.mjs'
import { writeGpuiWindowsCandidate } from './gpui-windows-release.mjs'
import { RELEASE_BUNDLED_OAUTH_ENV } from './release-bundled-oauth.mjs'

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex')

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

test('detects populated vs empty DWARF line tables on ELF and Mach-O', () => {
  const realReadelf = [
    '  [Nr] Name              Type            Address          Off    Size   ES Flg Lk Inf Al',
    '  [38] .debug_line       PROGBITS        0000000000000000 127a68b6 37a0c2e 00      0   0  1'
  ].join('\n')
  assert.equal(parseElfDebugLineSizeFromReadelf(realReadelf), 0x37a0c2e)
  assert.equal(
    parseElfDebugLineSizeFromReadelf(
      '  [38] .debug_line       NOBITS          0000000000000000 00000000 0000000 00      0   0  1'
    ),
    0
  )
  assert.equal(parseElfDebugLineSizeFromReadelf(''), 0)

  const realOtool = [
    'Section',
    '  sectname __text',
    '   segname __TEXT',
    '      size 0x0000000000001000',
    'Section',
    '  sectname __debug_line',
    '   segname __DWARF',
    '      addr 0x0000000105000000',
    '      size 0x00000000037a0c2e',
    '    offset 4096'
  ].join('\n')
  assert.equal(parseMachoDebugLineSizeFromOtool(realOtool), 0x37a0c2e)
  assert.equal(
    parseMachoDebugLineSizeFromOtool(
      'Section\n  sectname __debug_line\n   segname __DWARF\n      size 0x0000000000000000\n'
    ),
    0
  )
  assert.equal(
    parseMachoDebugLineSizeFromOtool(
      'Section\n  sectname __text\n   segname __TEXT\n      size 0x100\n'
    ),
    0
  )
})

test('own-crate symbol resolution accepts Videorc files:lines and rejects std-only or missing lines', () => {
  assert.deepEqual(
    parseOwnTextSymbolFromNmLine(
      '0000000100123456 t __ZN16videorc_app_core13app_crash_log17record_panic_info17h1234567890abcdefE',
      ['videorc_app_core']
    ),
    {
      addr: '0x0000000100123456',
      symbol: '__ZN16videorc_app_core13app_crash_log17record_panic_info17h1234567890abcdefE'
    }
  )
  assert.equal(
    parseOwnTextSymbolFromNmLine('0000000100123456 U _malloc', ['videorc_app_core']),
    null
  )
  assert.equal(
    parseOwnTextSymbolFromNmLine('0000000100123456 t __ZN3std9panicking10begin_panicE', [
      'videorc_app_core'
    ]),
    null
  )

  assert.equal(
    parseOwnSourceLocationFromAddr2line(
      'videorc_mcp::main\n/home/orcdev/projects/videorc/crates/videorc-backend/src/bin/videorc_mcp.rs:761\n'
    ),
    'crates/videorc-backend/src/bin/videorc_mcp.rs:761'
  )
  assert.equal(
    parseOwnSourceLocationFromAddr2line(
      'std::rt::lang_start\n/rustc/abc123/library/std/src/rt.rs:194\n??\n??:0\n'
    ),
    null
  )
  assert.equal(
    parseOwnSourceLocationFromAddr2line(
      'videorc_mcp::main\n/home/orcdev/projects/videorc/crates/videorc-backend/src/bin/videorc_mcp.rs:0\n'
    ),
    null
  )
  assert.equal(
    parseOwnSourceLocationFromAddr2line(
      'core_arch::x86::sse2\n/home/orcdev/.rustup/toolchains/stable/lib/rustlib/src/rust/library/stdarch/crates/core_arch/src/x86/sse2.rs:42\n'
    ),
    null
  )

  // Real Apple `atos -fullPath` lines from a macOS arm64 #3300 build (G9p61),
  // home folder redacted: app, mcp, std library, Cargo dep, and folded symbol.
  assert.equal(
    parseOwnSourceLocationFromAtos(
      '_RINCNCNvMNtNtNtCs8CRKCAiL8bI_7Videorc7screens6studio14talk_show_hostNtB7_16TalkShowRoomHost25send_studio_scene_to_rooms_00lEBd_ (in Videorc) (/Users/me/cloud-test/wt-perf-3300/apps/videorc/src/screens/studio/talk_show_host.rs:1505)\n'
    ),
    'apps/videorc/src/screens/studio/talk_show_host.rs:1505'
  )
  assert.equal(
    parseOwnSourceLocationFromAtos(
      '_RINvCsiFDc6pQ7i9k_11videorc_mcp5debugNtNtCsknDr5v74dwp_5alloc6string6StringEB2_ (in videorc-mcp) (/Users/me/cloud-test/wt-perf-3300/crates/videorc-backend/src/bin/videorc_mcp.rs:163)\n'
    ),
    'crates/videorc-backend/src/bin/videorc_mcp.rs:163'
  )
  assert.equal(
    parseOwnSourceLocationFromAtos(
      '_RINvMNtCsaHfKWZq67oM_4core3stre12trim_matchesNvMNtNtB5_4char7methodsc13is_whitespaceECsiFDc6pQ7i9k_11videorc_mcp (in videorc-mcp) (/Users/me/.rustup/toolchains/stable-aarch64-apple-darwin/lib/rustlib/src/rust/library/core/src/str/mod.rs:2382)\n'
    ),
    null
  )
  assert.equal(
    parseOwnSourceLocationFromAtos(
      '_RINvCs1zUqICsH9s3_6chrono6expectNtNtB2_10time_delta9TimeDeltaECsi192IM5rqRl_15videorc_backend (in videorc-backend) (/Users/me/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/chrono-0.4.44/src/lib.rs:714)\n'
    ),
    null
  )
  assert.equal(
    parseOwnSourceLocationFromAtos('<deduplicated_symbol> (in videorc-backend) + 0\n'),
    null
  )

  // Evenly spaced sampling strictly enforces `limit` and spans the full list.
  const many = Array.from({ length: 669 }, (_, i) => `0x${i.toString(16)}`)
  const sampled = selectEvenlySpaced(many, 128)
  assert.equal(sampled.length, 128)
  assert.equal(sampled[0], '0x0')
  assert.equal(sampled.at(-1), `0x${(668).toString(16)}`)
  assert.equal(selectEvenlySpaced(['0x1', '0x2'], 128).length, 2)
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
          releaseIdDefaulted: true,
          sourceCommit: COMMIT,
          binaryIds,
          targets,
          transportFor
        }),
      /stored symbols manifest missing.*pass --release-id 0\.39\.12-beta\.N for a later beta/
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

    // Judging absent headers by the bytes is for the Linux candidate alone.
    await assert.rejects(
      () =>
        assertStoredSymbolsForPublish({
          platform: 'macos',
          version: '0.39.12',
          releaseId: '0.39.12-beta.1',
          sourceCommit: COMMIT,
          binaryIds,
          targets,
          transportFor,
          inspect: async ({ artifact }) => ({
            state: 'different',
            contentType: artifact.contentType,
            metadataSha256: null,
            checksumSha256: null,
            sha256: artifact.sha256,
            sizeBytes: artifact.sizeBytes
          })
        }),
      /archive check failed on fake .*: different/
    )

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

    // Dry-run symbol inspection reports OK vs NOT READY without throwing.
    const dryOk = await inspectStoredSymbolsForDryRun({
      platform: 'macos',
      version: '0.39.12',
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT,
      binaryIds,
      targets,
      transportFor
    })
    assert.equal(dryOk.ok, true)
    assert.match(dryOk.summary, /^symbols: OK/)

    const dryBad = await inspectStoredSymbolsForDryRun({
      platform: 'macos',
      version: '0.39.12',
      releaseId: '0.39.12-beta.2',
      releaseIdDefaulted: false,
      sourceCommit: COMMIT,
      binaryIds,
      targets,
      transportFor
    })
    assert.equal(dryBad.ok, false)
    assert.match(dryBad.summary, /^symbols: NOT READY/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
    rmSync(targetDir, { recursive: true, force: true })
  }
})

test('Linux publisher gate verifies by build-time artifactSha256 without invoking readIds', async () => {
  const targetDir = mkdtempSync(join(tmpdir(), 'videorc-sym-linux-hash-'))
  try {
    const fake = createFakeS3Target(targetDir)
    const targets = [{ name: 'fake:origin', config: fake.config }]
    const transportFor = () => fake.transport
    const appSha = sha256(Buffer.from('linux appimage bytes'))
    const archiveBytes = Buffer.from('fake linux symbols')
    const archiveName = 'Videorc-0.39.12-linux-x64-symbols.tar.gz'
    const manifest = buildSymbolsManifest({
      platform: 'linux',
      version: '0.39.12',
      sourceCommit: COMMIT,
      artifactSha256: appSha,
      archive: archiveName,
      archiveSha256: sha256(archiveBytes),
      archiveSizeBytes: archiveBytes.length,
      entries: [
        {
          binary: 'Videorc',
          symbolFile: 'symbols/Videorc.debug',
          idKind: 'elf-gnu-build-id',
          id: '1'.repeat(40),
          sizeBytes: 10,
          sha256: sha256(Buffer.from('a'))
        },
        {
          binary: 'videorc-backend',
          symbolFile: 'symbols/videorc-backend.debug',
          idKind: 'elf-gnu-build-id',
          id: '2'.repeat(40),
          sizeBytes: 10,
          sha256: sha256(Buffer.from('b'))
        },
        {
          binary: 'videorc-mcp',
          symbolFile: 'symbols/videorc-mcp.debug',
          idKind: 'elf-gnu-build-id',
          id: '3'.repeat(40),
          sizeBytes: 10,
          sha256: sha256(Buffer.from('c'))
        }
      ]
    })
    const prefix = storedSymbolsPrefix({
      platform: 'linux',
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT
    })
    const seedFake = (objectKey, bytes, contentType, meta = {}) => {
      const buf = Buffer.from(bytes)
      const digest = sha256(buf)
      mkdirSync(dirname(join(targetDir, objectKey)), { recursive: true })
      writeFileSync(join(targetDir, objectKey), buf)
      mkdirSync(dirname(join(targetDir, '.fake-s3', `${objectKey}.json`)), { recursive: true })
      writeFileSync(
        join(targetDir, '.fake-s3', `${objectKey}.json`),
        JSON.stringify({
          checksumSha256: Buffer.from(digest, 'hex').toString('base64'),
          contentDisposition: null,
          contentType,
          etag: `"${digest.slice(0, 32)}"`,
          sha256: digest,
          size: buf.length,
          ...meta
        })
      )
    }
    seedFake(`${prefix}/${archiveName}`, archiveBytes, 'application/gzip')
    seedFake(
      `${prefix}/${SYMBOLS_MANIFEST_FILENAME}`,
      `${JSON.stringify(manifest, null, 2)}\n`,
      'application/json'
    )

    const pass = await assertStoredSymbolsForPublish({
      platform: 'linux',
      version: '0.39.12',
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT,
      artifactSha256: appSha,
      targets,
      transportFor,
      readIds: () => {
        throw new Error('must never unpack AppImage on Mac')
      }
    })
    assert.equal(pass.required, true)
    assert.equal(pass.artifactSha256, appSha)

    await assert.rejects(
      () =>
        assertStoredSymbolsForPublish({
          platform: 'linux',
          version: '0.39.12',
          releaseId: '0.39.12-beta.1',
          sourceCommit: COMMIT,
          artifactSha256: 'e'.repeat(64),
          targets,
          transportFor,
          readIds: () => {
            throw new Error('must never unpack AppImage on Mac')
          }
        }),
      /artifact SHA-256 mismatch/
    )

    // The CI candidate uploader stores neither videorc-sha256 metadata nor a
    // storage checksum (0.39.12's real envelope): the downloaded bytes decide.
    const gate = () =>
      assertStoredSymbolsForPublish({
        platform: 'linux',
        version: '0.39.12',
        releaseId: '0.39.12-beta.1',
        sourceCommit: COMMIT,
        artifactSha256: appSha,
        targets,
        transportFor
      })
    const archiveKey = `${prefix}/${archiveName}`
    const asCiStores = { sha256: null, checksumSha256: null }
    const changed = Buffer.from(archiveBytes)
    changed[0] ^= 1

    seedFake(archiveKey, archiveBytes, 'application/gzip', asCiStores)
    assert.equal((await gate()).required, true)

    const refused = [
      ['changed bytes', changed, 'application/gzip', asCiStores],
      ['a cut archive', archiveBytes.subarray(1), 'application/gzip', asCiStores],
      ['a longer archive', Buffer.concat([archiveBytes, changed]), 'application/gzip', asCiStores],
      ['another content type', archiveBytes, 'application/zip', asCiStores],
      [
        'wrong metadata',
        archiveBytes,
        'application/gzip',
        { ...asCiStores, sha256: 'f'.repeat(64) }
      ],
      [
        'a wrong checksum',
        archiveBytes,
        'application/gzip',
        { ...asCiStores, checksumSha256: Buffer.alloc(32, 1).toString('base64') }
      ]
    ]
    for (const [what, bytes, contentType, meta] of refused) {
      seedFake(archiveKey, bytes, contentType, meta)
      await assert.rejects(gate, /archive check failed on fake:origin .*: different/, what)
    }

    rmSync(join(targetDir, archiveKey))
    await assert.rejects(gate, /archive check failed on fake:origin .*: missing/)

    // A manifest that names a file in public release space is refused even when
    // that file holds the very bytes the manifest declares.
    const manifestKey = `${prefix}/${SYMBOLS_MANIFEST_FILENAME}`
    const publicKey = `releases/linux-beta/0.39.12-beta.1/${archiveName}`
    seedFake(publicKey, archiveBytes, 'application/gzip')
    const toRoot = '../'.repeat(prefix.split('/').length)
    for (const name of [
      `${toRoot}${publicKey}`,
      publicKey,
      'Videorc-0.39.12-linux-x64.AppImage',
      undefined
    ]) {
      seedFake(manifestKey, JSON.stringify({ ...manifest, archive: name }), 'application/json')
      await assert.rejects(gate, /unexpected linux symbols archive filename/, String(name))
    }

    rmSync(join(targetDir, manifestKey))
    await assert.rejects(gate, /stored symbols manifest missing/)
  } finally {
    rmSync(targetDir, { recursive: true, force: true })
  }
})

test('Windows candidate writes signed binaryIds in release.json and upload --fake-target enforces stored symbols without 7za', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-win-sym-gate-'))
  const targetDir = mkdtempSync(join(tmpdir(), 'videorc-win-sym-fake-'))
  const hookDir = mkdtempSync(join(tmpdir(), 'videorc-win-sym-hook-'))
  try {
    // Passing an NSIS .exe directly to readPackagedBinaryIds refuses clearly (no 7za).
    const installerPath = join(dir, 'Videorc-0.39.12-win-x64.exe')
    const installerPe = makeSyntheticPeWithRsds(
      Buffer.from('00112233445566778899aabbccddeeff', 'hex'),
      1
    )
    writeFileSync(installerPath, installerPe)
    assert.throws(
      () => readPackagedBinaryIds('windows', installerPath),
      /cannot unpack Windows NSIS installer/
    )

    const stagedDir = join(dir, 'win-unpacked')
    mkdirSync(stagedDir, { recursive: true })
    const guids = {
      'Videorc.exe': Buffer.from('11111111222233334444555555555555', 'hex'),
      'videorc-backend.exe': Buffer.from('22222222333344445555666666666666', 'hex'),
      'videorc-mcp.exe': Buffer.from('33333333444455556666777777777777', 'hex')
    }
    for (const [name, guid] of Object.entries(guids)) {
      writeFileSync(join(stagedDir, name), makeSyntheticPeWithRsds(guid, 1))
    }
    const signedRecord = {
      schemaVersion: 1,
      kind: 'videorc.gpui-windows-signed-installer',
      version: '0.39.12',
      sourceCommit: COMMIT,
      workflowRunId: '1',
      installer: 'Videorc-0.39.12-win-x64.exe',
      installerSha256: sha256(installerPe),
      installerSize: installerPe.byteLength,
      authenticode: 'Valid',
      signerSubject: 'CN=Uros Miric, O=Uros Miric',
      productVersion: '0.39.12.0',
      updaterCheck: 'pass'
    }
    writeFileSync(join(dir, 'gpui-signed-installer.json'), JSON.stringify(signedRecord, null, 2))
    writeFileSync(
      join(dir, 'gpui-unsigned-staging.json'),
      JSON.stringify({
        schemaVersion: 1,
        kind: 'videorc.gpui-windows-unsigned-staging',
        version: '0.39.12',
        sourceCommit: COMMIT,
        workflowRunId: '1',
        files: []
      })
    )
    const { manifest } = await writeGpuiWindowsCandidate({
      dir,
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT,
      publisherName: 'Uros Miric',
      releasedAt: '2026-12-22T01:00:00.000Z',
      stagedDir
    })
    assert.ok(manifest.binaryIds)
    assert.equal(Object.keys(manifest.binaryIds).length, 3)

    // The synthetic PE fixture is unsigned; on Windows the uploader re-reads
    // Authenticode through PowerShell and rightly refuses it. Mirror
    // gpui-windows-release.test.mjs by swapping only the Authenticode probe
    // inside the test child via a Node module hook (never in product scripts).
    const stubPath = join(hookDir, 'authenticode-stub.mjs')
    writeFileSync(
      stubPath,
      `export const readAuthenticodeSignature = () => (${JSON.stringify({
        status: 'Valid',
        publisher: 'Uros Miric',
        timestampPresent: true
      })})\n`
    )
    const hooksPath = join(hookDir, 'authenticode-hooks.mjs')
    writeFileSync(
      hooksPath,
      [
        "import { registerHooks } from 'node:module'",
        'registerHooks({',
        '  resolve(specifier, context, nextResolve) {',
        "    if (specifier === './windows-authenticode.mjs' && context.parentURL?.endsWith('/scripts/lib/gpui-windows-release.mjs')) {",
        `      return { url: ${JSON.stringify(pathToFileURL(stubPath).href)}, shortCircuit: true }`,
        '    }',
        '    return nextResolve(specifier, context)',
        '  }',
        '})',
        ''
      ].join('\n')
    )
    const childEnv = Object.fromEntries(
      Object.entries(process.env).filter(
        ([key]) =>
          !key.startsWith('VIDEORC_RELEASE_UPLOAD_') && !key.startsWith('VIDEORC_DOWNLOAD_')
      )
    )

    const uploadScript = join(repoRoot, 'scripts/upload-gpui-macos-release.mjs')
    const runUpload = (...args) =>
      spawnSync(
        process.execPath,
        [
          '--import',
          pathToFileURL(hooksPath).href,
          uploadScript,
          '--platform',
          'windows',
          '--dir',
          dir,
          ...args
        ],
        {
          encoding: 'utf8',
          env: childEnv
        }
      )

    // Dry run reports symbols requirement cleanly.
    const dry = runUpload()
    assert.equal(dry.status, 0, dry.stderr + dry.stdout)
    assert.match(dry.stdout, /symbols: required for 0\.39\.12/)

    // --fake-target refuses before writing when symbols are missing.
    const refused = runUpload('--fake-target', targetDir)
    assert.equal(refused.status, 1)
    assert.match(refused.stderr, /stored symbols manifest missing/)
    assert.equal(existsSync(join(targetDir, 'updates')), false)

    // Archive matching Windows symbols into the same fake origin, then --fake-target passes.
    const symArchivePath = join(dir, 'Videorc-0.39.12-win-x64-symbols.zip')
    const symArchiveBytes = Buffer.from('fake win pdb zip')
    writeFileSync(symArchivePath, symArchiveBytes)
    const symManifest = buildSymbolsManifest({
      platform: 'windows',
      version: '0.39.12',
      sourceCommit: COMMIT,
      archive: 'Videorc-0.39.12-win-x64-symbols.zip',
      archiveSha256: sha256(symArchiveBytes),
      archiveSizeBytes: symArchiveBytes.length,
      entries: [
        {
          binary: 'Videorc.exe',
          symbolFile: 'Videorc.pdb',
          idKind: 'pe-codeview-rsds',
          id: manifest.binaryIds['Videorc.exe'],
          sizeBytes: 100,
          sha256: sha256(Buffer.from('p1'))
        },
        {
          binary: 'videorc-backend.exe',
          symbolFile: 'videorc_backend.pdb',
          idKind: 'pe-codeview-rsds',
          id: manifest.binaryIds['videorc-backend.exe'],
          sizeBytes: 100,
          sha256: sha256(Buffer.from('p2'))
        },
        {
          binary: 'videorc-mcp.exe',
          symbolFile: 'videorc_mcp.pdb',
          idKind: 'pe-codeview-rsds',
          id: manifest.binaryIds['videorc-mcp.exe'],
          sizeBytes: 100,
          sha256: sha256(Buffer.from('p3'))
        }
      ]
    })
    writeFileSync(join(dir, SYMBOLS_MANIFEST_FILENAME), `${JSON.stringify(symManifest, null, 2)}\n`)
    const fake = createFakeS3Target(targetDir)
    const symPlan = await planPrivateSymbolsUpload({
      platform: 'windows',
      filePath: symArchivePath,
      releaseId: '0.39.12-beta.1',
      sourceCommit: COMMIT
    })
    await publishPrivateSymbols({
      plan: symPlan,
      targets: [{ name: 'fake:origin', config: fake.config }],
      transportFor: () => fake.transport
    })

    const passed = runUpload('--fake-target', targetDir)
    assert.equal(passed.status, 0, passed.stderr + passed.stdout)
    assert.match(passed.stdout, /verified stored private symbols.*3 binaries match/)
    assert.match(passed.stdout, /FAKE TARGET: published/)

    // Manual release:symbols:verify works with --release-manifest without unpacking the NSIS .exe.
    const verifyScript = join(repoRoot, 'scripts/verify-gpui-symbols.mjs')
    const verified = spawnSync(
      process.execPath,
      [
        verifyScript,
        '--platform',
        'windows',
        '--release-manifest',
        join(dir, 'release.json'),
        '--release-id',
        '0.39.12-beta.1',
        '--source-commit',
        COMMIT,
        '--fake-target',
        targetDir
      ],
      { encoding: 'utf8', env: childEnv }
    )
    assert.equal(verified.status, 0, verified.stderr + verified.stdout)
    assert.match(verified.stdout, /PASS/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
    rmSync(targetDir, { recursive: true, force: true })
    rmSync(hookDir, { recursive: true, force: true })
  }
})
