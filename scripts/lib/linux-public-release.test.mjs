import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { after, describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import { createFakeS3Target } from './fake-s3-target.mjs'
import { buildLinuxAlphaReleaseManifest, formatSha256File } from './linux-alpha-release.mjs'
import {
  assertLinuxPublicKeys,
  buildLinuxPublicManifest,
  fetchLinuxCandidateAppImage,
  linuxAcceptanceRecordUrl,
  linuxPublicKeys,
  planLinuxPublicRelease,
  preflightLinuxPublicRelease,
  publishLinuxPublicRelease,
  readLinuxAcceptanceRecordAtCommit,
  readLinuxCandidate,
  summarizeLinuxPublicVerify,
  verifyLinuxPublicRelease
} from './linux-public-release.mjs'
import { readRemoteTextObject } from './windows-release-publication.mjs'

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const RELEASE_ID = '0.40.0-alpha.1'
const FILENAME = 'Videorc-0.40.0-linux-x64.AppImage'
const SOURCE_COMMIT = 'a'.repeat(40)
const APPIMAGE = Buffer.from('the GPUI AppImage the candidate workflow built')
const PREFIX = `candidates/linux-alpha/${RELEASE_ID}/${SOURCE_COMMIT}/gpui`
const PUBLIC = `releases/linux-alpha/${RELEASE_ID}`
const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex')
const scratchDirs = []
const scratch = () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-linux-public-test-'))
  scratchDirs.push(dir)
  return dir
}
after(() => {
  for (const dir of scratchDirs) rmSync(dir, { force: true, recursive: true })
})
const jsonText = (value) => `${JSON.stringify(value, null, 2)}\n`
const codeIs = (code) => (error) => {
  assert.equal(error.code, code, error.message)
  return true
}

function candidateManifest(overrides = {}) {
  return {
    ...buildLinuxAlphaReleaseManifest({
      app: 'gpui',
      artifactPath: `/release/${FILENAME}`,
      env: { VIDEORC_RELEASE_ID: RELEASE_ID },
      packageVersion: '0.40.0',
      releasedAt: '2026-12-10T10:00:00.000Z',
      sha256: sha256(APPIMAGE),
      sizeBytes: APPIMAGE.length,
      sourceCommit: SOURCE_COMMIT
    }),
    ...overrides
  }
}

function waiver(overrides = {}) {
  return {
    schemaVersion: 1,
    kind: 'videorc-linux-alpha-owner-waiver',
    status: 'OWNER_WAIVED',
    app: 'gpui',
    releaseId: RELEASE_ID,
    sourceCommit: SOURCE_COMMIT,
    candidateIdentity: `linux:gpui:${RELEASE_ID}:${SOURCE_COMMIT}:sha256:${sha256(APPIMAGE)}`,
    candidateStoragePrefix: PREFIX,
    artifact: { filename: FILENAME, sha256: sha256(APPIMAGE), sizeBytes: APPIMAGE.length },
    decidedAt: '2026-12-10T11:00:00.000Z',
    decidedBy: 'release-owner',
    basis: 'field-use-by-alpha-testers',
    physicalAcceptance: { performed: false },
    ...overrides
  }
}

// One object in a fake origin, laid out as fake-s3-target.mjs stores it.
function seed(root, objectKey, bytes, contentType = 'application/octet-stream') {
  const body = Buffer.from(bytes)
  const digest = sha256(body)
  mkdirSync(dirname(join(root, objectKey)), { recursive: true })
  writeFileSync(join(root, objectKey), body)
  mkdirSync(dirname(join(root, '.fake-s3', `${objectKey}.json`)), { recursive: true })
  writeFileSync(
    join(root, '.fake-s3', `${objectKey}.json`),
    jsonText({
      checksumSha256: Buffer.from(digest, 'hex').toString('base64'),
      contentDisposition: null,
      contentType,
      etag: `"${digest.slice(0, 32)}"`,
      sha256: digest,
      size: body.length
    })
  )
}

function seedCandidateSymbols(root, prefix, manifest, { artifactSha256 = manifest.sha256 } = {}) {
  const archiveName = `Videorc-${manifest.bundleVersion}-linux-x64-symbols.tar.gz`
  const archiveBytes = Buffer.from('fake linux symbols archive')
  const archiveSha = sha256(archiveBytes)
  const symManifest = {
    schemaVersion: 1,
    platform: 'linux',
    version: manifest.bundleVersion,
    sourceCommit: manifest.sourceCommit,
    artifactSha256,
    archive: archiveName,
    archiveSha256: archiveSha,
    archiveSizeBytes: archiveBytes.length,
    entries: ['Videorc', 'videorc-backend', 'videorc-mcp'].map((binary, idx) => ({
      binary,
      symbolFile: `symbols/${binary}.debug`,
      idKind: 'elf-gnu-build-id',
      id: `${idx + 1}`.repeat(40),
      sizeBytes: 100,
      sha256: sha256(Buffer.from(binary))
    }))
  }
  seed(root, `${prefix}/symbols/${archiveName}`, archiveBytes, 'application/gzip')
  seed(root, `${prefix}/symbols/symbols-manifest.json`, jsonText(symManifest), 'application/json')
}

function seedCandidate(
  root,
  { manifest = candidateManifest(), appImage = APPIMAGE, withSymbols = true } = {}
) {
  seed(root, `${PREFIX}/${FILENAME}`, appImage)
  seed(root, `${PREFIX}/${FILENAME}.sha256`, formatSha256File(manifest), 'text/plain')
  seed(root, `${PREFIX}/release.json`, jsonText(manifest), 'application/json')
  if (withSymbols) seedCandidateSymbols(root, PREFIX, manifest)
  return manifest
}

function fakeOrigin(name = 'neon') {
  const root = scratch()
  const fake = createFakeS3Target(root)
  return { fake, root, target: { name, config: fake.config } }
}

function gitRepo() {
  const dir = scratch()
  const run = (...args) => {
    const result = spawnSync('git', args, { cwd: dir, encoding: 'utf8' })
    assert.equal(result.status, 0, result.stderr)
    return result.stdout.trim()
  }
  run('init', '-q', '-b', 'main')
  run('config', 'user.email', 'test@example.invalid')
  run('config', 'user.name', 'test')
  run('config', 'commit.gpgsign', 'false')
  const commitRecord = (record, message = 'record') => {
    const track = record.releaseId?.includes('-beta.') ? 'linux-beta' : 'linux-alpha'
    const path = join(dir, 'docs/acceptance', track, `${record.releaseId ?? RELEASE_ID}.json`)
    mkdirSync(dirname(path), { recursive: true })
    writeFileSync(path, jsonText(record))
    run('add', '.')
    run('commit', '-q', '-m', message)
    return run('rev-parse', 'HEAD')
  }
  const commitOther = (message = 'unrelated') => {
    writeFileSync(join(dir, 'README.md'), `${message}\n`)
    run('add', '.')
    run('commit', '-q', '-m', message)
    return run('rev-parse', 'HEAD')
  }
  const removeRecord = () => {
    run('rm', '-q', join('docs/acceptance/linux-alpha', `${RELEASE_ID}.json`))
    run('commit', '-q', '-m', 'revert the record')
    return run('rev-parse', 'HEAD')
  }
  return { commitOther, commitRecord, dir, removeRecord, run }
}

// A Beta candidate (0.39.2 on): built as <V>-beta.N, stored under the same
// candidate root, published under releases/linux-beta/ on the owner's Beta waiver.
const BETA_ID = '0.40.0-beta.1'
const BETA_PREFIX = `candidates/linux-alpha/${BETA_ID}/${SOURCE_COMMIT}/gpui`
const BETA_PUBLIC = `releases/linux-beta/${BETA_ID}`
function betaCandidateManifest() {
  return buildLinuxAlphaReleaseManifest({
    app: 'gpui',
    artifactPath: `/release/${FILENAME}`,
    env: { VIDEORC_RELEASE_ID: BETA_ID },
    packageVersion: '0.40.0',
    releasedAt: '2026-12-10T10:00:00.000Z',
    sha256: sha256(APPIMAGE),
    sizeBytes: APPIMAGE.length,
    sourceCommit: SOURCE_COMMIT
  })
}
function betaWaiver(overrides = {}) {
  const { basis: _basis, kind: _kind, releaseId: _releaseId, ...rest } = waiver()
  return {
    ...rest,
    kind: 'videorc-linux-beta-owner-waiver',
    releaseId: BETA_ID,
    candidateIdentity: `linux:gpui:${BETA_ID}:${SOURCE_COMMIT}:sha256:${sha256(APPIMAGE)}`,
    candidateStoragePrefix: BETA_PREFIX,
    basis: 'owner-declared-stable',
    statement:
      "Linux 0.40.0 is a Beta on the release owner's waiver. No physical acceptance pass ran on the Tier 1 boxes.",
    ...overrides
  }
}
function seedBetaCandidate(root, { withSymbols = true } = {}) {
  const manifest = betaCandidateManifest()
  seed(root, `${BETA_PREFIX}/${FILENAME}`, APPIMAGE)
  seed(root, `${BETA_PREFIX}/${FILENAME}.sha256`, formatSha256File(manifest), 'text/plain')
  seed(root, `${BETA_PREFIX}/release.json`, jsonText(manifest), 'application/json')
  if (withSymbols) seedCandidateSymbols(root, BETA_PREFIX, manifest)
  return manifest
}

async function preparedPlan({ fake, root, target }) {
  const record = waiver()
  const recordCommit = 'b'.repeat(40)
  const { candidate, prefix, source } = await readLinuxCandidate({
    readText: readRemoteTextObject,
    releaseId: RELEASE_ID,
    sourceCommit: SOURCE_COMMIT,
    targets: [target],
    transportFor: () => fake.transport
  })
  const { acceptanceStatus, manifest } = buildLinuxPublicManifest({
    candidate,
    record,
    recordCommit
  })
  const appImage = await fetchLinuxCandidateAppImage({
    candidate,
    prefix,
    source,
    transport: fake.transport,
    workDir: join(root, '..', `${basename(root)}-work`)
  })
  return planLinuxPublicRelease({ acceptanceStatus, appImagePath: appImage.path, manifest })
}

describe('the public release.json', () => {
  it('is the candidate with the acceptance fields and stage release, in the same key order', () => {
    const candidate = candidateManifest()
    const recordCommit = 'c'.repeat(40)
    const { acceptanceStatus, manifest } = buildLinuxPublicManifest({
      candidate,
      record: waiver(),
      recordCommit
    })
    assert.equal(acceptanceStatus, 'waived')
    assert.deepEqual(Object.keys(manifest), Object.keys(candidate))
    assert.deepEqual(manifest, {
      ...candidate,
      acceptanceStatus: 'waived',
      acceptanceRecordUrl: `https://github.com/TheOrcDev/videorc/blob/${recordCommit}/docs/acceptance/linux-alpha/${RELEASE_ID}.json`,
      stage: 'release'
    })
    assert.equal(manifest.objectKey, `${PUBLIC}/${FILENAME}`)
  })

  it('rebuilds the published 0.39.1-alpha.1 release.json byte for byte', () => {
    // The stored candidate (evidence, 16 Dec 2026) and the committed waiver.
    const candidate = {
      product: 'Videorc',
      app: 'gpui',
      channel: 'alpha',
      releaseId: '0.39.1-alpha.1',
      displayVersion: '0.39.1 alpha 1',
      bundleVersion: '0.39.1',
      platform: 'linux',
      architecture: 'x64',
      filename: 'Videorc-0.39.1-linux-x64.AppImage',
      objectKey: 'releases/linux-alpha/0.39.1-alpha.1/Videorc-0.39.1-linux-x64.AppImage',
      sha256: '9591522ab0d07f46a9738373d4860434382ade2d06837da97e8a2fb4d7499cfb',
      sizeBytes: 199469560,
      minimumOS: 'Ubuntu 24.04 LTS or later',
      releasedAt: '2026-12-16T11:20:22.915Z',
      releaseNotesUrl: 'https://www.videorc.com/releases/0.39.1-alpha.1',
      knownIssuesUrl: 'https://www.videorc.com/linux-alpha',
      signingStatus: 'unsigned',
      acceptanceStatus: 'pending',
      acceptanceRecordUrl: null,
      sourceCommit: '0816f865385a3110a7a8028f1a85101a730b80ea',
      stage: 'candidate'
    }
    const record = JSON.parse(
      readFileSync(join(repoRoot, 'docs/acceptance/linux-alpha/0.39.1-alpha.1.json'), 'utf8')
    )
    const { manifest } = buildLinuxPublicManifest({
      candidate,
      record,
      recordCommit: '3f9307a87e3577c36baa4110a0fc8a357a4d14c0'
    })
    const text = jsonText(manifest)
    // releases/linux-alpha/0.39.1-alpha.1/release.json as published and read back.
    assert.equal(Buffer.byteLength(text), 984)
    assert.equal(sha256(text), 'a2aab3e1dff723ca454f1f5f6b67ec0f9d470eaed5452346a20ce3f4d0443cd6')
  })

  it('takes an owner waiver as waived and refuses a PASS record on an Alpha', () => {
    assert.equal(
      buildLinuxPublicManifest({
        candidate: candidateManifest(),
        record: waiver(),
        recordCommit: 'c'.repeat(40)
      }).acceptanceStatus,
      'waived'
    )
    const passRecord = {
      schemaVersion: 1,
      kind: 'videorc-linux-beta-acceptance',
      status: 'PASS',
      releaseId: RELEASE_ID,
      sourceCommit: SOURCE_COMMIT,
      candidateIdentity: `linux:${RELEASE_ID}:${SOURCE_COMMIT}:sha256:${sha256(APPIMAGE)}`,
      artifact: { filename: FILENAME, sha256: sha256(APPIMAGE), sizeBytes: APPIMAGE.length },
      releaseSequence: { kind: 'first-public-beta' },
      boxes: []
    }
    assert.throws(
      () =>
        buildLinuxPublicManifest({
          candidate: candidateManifest(),
          record: passRecord,
          recordCommit: 'c'.repeat(40)
        }),
      codeIs('acceptance-kind-mismatch')
    )
  })

  it('refuses a record that does not name this exact GPUI candidate', () => {
    const build =
      (record, candidate = candidateManifest()) =>
      () =>
        buildLinuxPublicManifest({ candidate, record, recordCommit: 'c'.repeat(40) })
    const { app: _app, ...electronShaped } = waiver()
    assert.throws(build(electronShaped), /candidateIdentity/)
    assert.throws(
      build(waiver({ artifact: { filename: FILENAME, sha256: 'd'.repeat(64) } })),
      /candidateIdentity|artifact/
    )
    assert.throws(build(waiver({ status: 'PASS' })), /status/)
    // A GPUI waiver must name the candidate's exact size.
    assert.throws(
      build(waiver({ artifact: { filename: FILENAME, sha256: sha256(APPIMAGE) } })),
      codeIs('record-size-mismatch')
    )
    assert.throws(
      build(
        waiver({
          artifact: { filename: FILENAME, sha256: sha256(APPIMAGE), sizeBytes: APPIMAGE.length + 1 }
        })
      ),
      /sizeBytes/
    )
    assert.throws(build(waiver({ physicalAcceptance: { performed: true } })), /performed/)
    assert.throws(build(waiver({ decidedAt: '2026-12-10T09:00:00.000Z' })), /predate/)
    assert.throws(
      build(waiver(), candidateManifest({ app: 'electron' })),
      codeIs('candidate-not-gpui')
    )
    // A release.json that is already the public one is not a candidate.
    assert.throws(
      build(
        waiver(),
        candidateManifest({
          acceptanceRecordUrl: linuxAcceptanceRecordUrl({
            releaseId: RELEASE_ID,
            recordCommit: 'c'.repeat(40)
          }),
          acceptanceStatus: 'waived',
          stage: 'release'
        })
      ),
      codeIs('candidate-not-pending')
    )
    assert.throws(
      () =>
        buildLinuxPublicManifest({
          candidate: candidateManifest(),
          record: waiver(),
          recordCommit: 'abc'
        }),
      codeIs('invalid-record-commit')
    )
  })

  it("publishes a Beta candidate on the owner's Beta waiver, stage public under linux-beta", () => {
    const candidate = betaCandidateManifest()
    const recordCommit = 'c'.repeat(40)
    const { acceptanceStatus, manifest } = buildLinuxPublicManifest({
      candidate,
      record: betaWaiver(),
      recordCommit
    })
    assert.equal(acceptanceStatus, 'waived')
    assert.deepEqual(manifest, {
      ...candidate,
      acceptanceStatus: 'waived',
      acceptanceRecordUrl: `https://github.com/TheOrcDev/videorc/blob/${recordCommit}/docs/acceptance/linux-beta/${BETA_ID}.json`,
      stage: 'public'
    })
    assert.equal(manifest.channel, 'beta')
    assert.equal(manifest.knownIssuesUrl, 'https://www.videorc.com/linux-beta')
    assert.deepEqual(linuxPublicKeys(manifest), {
      appimage: `${BETA_PUBLIC}/${FILENAME}`,
      sha256: `${BETA_PUBLIC}/${FILENAME}.sha256`,
      manifest: `${BETA_PUBLIC}/release.json`
    })
  })

  it('refuses an Alpha waiver, or a Beta waiver without its plain statement, on a Beta', () => {
    const candidate = betaCandidateManifest()
    const build = (record) =>
      buildLinuxPublicManifest({ candidate, record, recordCommit: 'c'.repeat(40) })
    assert.throws(
      () =>
        build(
          waiver({
            releaseId: BETA_ID,
            candidateIdentity: betaWaiver().candidateIdentity,
            candidateStoragePrefix: BETA_PREFIX
          })
        ),
      codeIs('acceptance-kind-mismatch')
    )
    assert.throws(
      () => build(betaWaiver({ statement: 'ok' })),
      codeIs('acceptance-statement-missing')
    )
    assert.throws(
      () => build(betaWaiver({ physicalAcceptance: { performed: true } })),
      codeIs('acceptance-physicalAcceptance.performed-mismatch')
    )
  })

  it('names only the three public keys, all create-only', () => {
    const keys = linuxPublicKeys({ releaseId: RELEASE_ID, filename: FILENAME })
    assert.deepEqual(keys, {
      appimage: `${PUBLIC}/${FILENAME}`,
      sha256: `${PUBLIC}/${FILENAME}.sha256`,
      manifest: `${PUBLIC}/release.json`
    })
    const meta = { releaseId: RELEASE_ID, filename: FILENAME }
    assert.throws(
      () => assertLinuxPublicKeys([{ objectKey: `${PREFIX}/${FILENAME}`, immutable: true }], meta),
      codeIs('linux-public-key-refused')
    )
    assert.throws(
      () => assertLinuxPublicKeys([{ objectKey: keys.manifest, immutable: false }], meta),
      codeIs('linux-public-not-immutable')
    )
    assert.throws(
      () =>
        linuxPublicKeys({ releaseId: RELEASE_ID, filename: 'Videorc-0.39.1-linux-x64.AppImage' }),
      codeIs('linux-public-filename-mismatch')
    )
    assert.throws(() => linuxPublicKeys({ releaseId: RELEASE_ID, filename: '../x.AppImage' }))
    assert.match(
      linuxAcceptanceRecordUrl({ releaseId: RELEASE_ID, recordCommit: 'e'.repeat(40) }),
      /\/blob\/e{40}\/docs\/acceptance\/linux-alpha\/0\.40\.0-alpha\.1\.json$/
    )
  })
})

describe('the record from git', () => {
  it('pins the newest merged commit that touched the record, or the one given', () => {
    const repo = gitRepo()
    const first = repo.commitRecord(waiver(), 'first')
    const second = repo.commitRecord(waiver({ decidedAt: '2026-12-10T12:00:00.000Z' }), 'second')
    const found = readLinuxAcceptanceRecordAtCommit({
      recordRef: 'main',
      releaseId: RELEASE_ID,
      repoRoot: repo.dir
    })
    assert.equal(found.recordCommit, second)
    assert.equal(found.record.decidedAt, '2026-12-10T12:00:00.000Z')
    // The record changed after `first`: pinning it would publish a superseded record.
    assert.throws(
      () =>
        readLinuxAcceptanceRecordAtCommit({
          recordCommit: first,
          recordRef: 'main',
          releaseId: RELEASE_ID,
          repoRoot: repo.dir
        }),
      codeIs('record-superseded')
    )
    // Later commits that leave the record alone keep the pinned commit valid.
    repo.commitOther()
    const pinned = readLinuxAcceptanceRecordAtCommit({
      recordCommit: second,
      recordRef: 'main',
      releaseId: RELEASE_ID,
      repoRoot: repo.dir
    })
    assert.equal(pinned.recordCommit, second)
    assert.equal(pinned.record.decidedAt, '2026-12-10T12:00:00.000Z')
  })

  it('refuses a record reverted on the ref and an empty or short commit', () => {
    const repo = gitRepo()
    const recorded = repo.commitRecord(waiver())
    for (const recordCommit of ['', '  ', recorded.slice(0, 9)]) {
      assert.throws(
        () =>
          readLinuxAcceptanceRecordAtCommit({
            recordCommit,
            recordRef: 'main',
            releaseId: RELEASE_ID,
            repoRoot: repo.dir
          }),
        codeIs('invalid-record-commit')
      )
    }
    repo.removeRecord()
    assert.throws(
      () =>
        readLinuxAcceptanceRecordAtCommit({
          recordCommit: recorded,
          recordRef: 'main',
          releaseId: RELEASE_ID,
          repoRoot: repo.dir
        }),
      codeIs('record-removed')
    )
  })

  it('refuses a commit that is not merged, a missing record and a missing ref', () => {
    const repo = gitRepo()
    repo.commitRecord(waiver())
    repo.run('checkout', '-q', '-b', 'side')
    const side = repo.commitRecord(waiver({ decidedAt: '2026-12-10T13:00:00.000Z' }), 'side')
    repo.run('checkout', '-q', 'main')
    assert.throws(
      () =>
        readLinuxAcceptanceRecordAtCommit({
          recordCommit: side,
          recordRef: 'main',
          releaseId: RELEASE_ID,
          repoRoot: repo.dir
        }),
      codeIs('record-commit-not-merged')
    )
    assert.throws(
      () =>
        readLinuxAcceptanceRecordAtCommit({
          recordRef: 'main',
          releaseId: '0.41.0-alpha.1',
          repoRoot: repo.dir
        }),
      codeIs('record-missing')
    )
    assert.throws(
      () =>
        readLinuxAcceptanceRecordAtCommit({
          recordRef: 'origin/main',
          releaseId: RELEASE_ID,
          repoRoot: repo.dir
        }),
      codeIs('record-ref-missing')
    )
  })
})

describe('the candidate', () => {
  it('is read from the origin that holds it and must agree everywhere', async () => {
    const neon = fakeOrigin('neon')
    const hetzner = fakeOrigin('hetzner')
    seedCandidate(neon.root)
    const transportFor = (target) =>
      target.name === 'neon' ? neon.fake.transport : hetzner.fake.transport
    const read = await readLinuxCandidate({
      readText: readRemoteTextObject,
      releaseId: RELEASE_ID,
      sourceCommit: SOURCE_COMMIT,
      targets: [hetzner.target, neon.target],
      transportFor
    })
    assert.equal(read.source.name, 'neon')
    assert.deepEqual(read.missing, ['hetzner'])

    seedCandidate(hetzner.root, {
      manifest: candidateManifest({ releasedAt: '2026-12-10T10:30:00.000Z' })
    })
    await assert.rejects(
      readLinuxCandidate({
        readText: readRemoteTextObject,
        releaseId: RELEASE_ID,
        sourceCommit: SOURCE_COMMIT,
        targets: [hetzner.target, neon.target],
        transportFor
      }),
      codeIs('candidate-origins-disagree')
    )
  })

  it('refuses a missing candidate or a sidecar that is not release.json', async () => {
    const origin = fakeOrigin()
    const args = {
      readText: readRemoteTextObject,
      releaseId: RELEASE_ID,
      sourceCommit: SOURCE_COMMIT,
      targets: [origin.target],
      transportFor: () => origin.fake.transport
    }
    await assert.rejects(readLinuxCandidate(args), codeIs('candidate-missing'))
    seedCandidate(origin.root)
    seed(origin.root, `${PREFIX}/${FILENAME}.sha256`, `${'0'.repeat(64)}  ${FILENAME}\n`)
    await assert.rejects(readLinuxCandidate(args), codeIs('candidate-sidecar-mismatch'))
  })

  it('checks the sidecar on every origin that holds the candidate, not only the source', async () => {
    const neon = fakeOrigin('neon')
    const hetzner = fakeOrigin('hetzner')
    seedCandidate(neon.root)
    seedCandidate(hetzner.root)
    seed(hetzner.root, `${PREFIX}/${FILENAME}.sha256`, `${'0'.repeat(64)}  ${FILENAME}\n`)
    await assert.rejects(
      readLinuxCandidate({
        readText: readRemoteTextObject,
        releaseId: RELEASE_ID,
        sourceCommit: SOURCE_COMMIT,
        targets: [hetzner.target, neon.target],
        transportFor: (target) =>
          target.name === 'neon' ? neon.fake.transport : hetzner.fake.transport
      }),
      (error) => {
        assert.equal(error.code, 'candidate-sidecar-mismatch')
        assert.match(error.message, / on hetzner /)
        return true
      }
    )
  })

  it('downloads only bytes that hash to release.json and never replaces a local file', async () => {
    const origin = fakeOrigin()
    const candidate = seedCandidate(origin.root, {
      appImage: Buffer.from('other bytes, same length!!!!!!!!!!!!!!!!!!!!!')
    })
    const workDir = scratch()
    const fetchIt = () =>
      fetchLinuxCandidateAppImage({
        candidate,
        prefix: PREFIX,
        source: origin.target,
        transport: origin.fake.transport,
        workDir
      })
    await assert.rejects(fetchIt(), codeIs('candidate-download-mismatch'))
    assert.equal(existsSync(join(workDir, FILENAME)), false)
    assert.equal(existsSync(join(workDir, `${FILENAME}.partial`)), false)

    seed(origin.root, `${PREFIX}/${FILENAME}`, APPIMAGE)
    assert.deepEqual(await fetchIt(), { path: join(workDir, FILENAME), reused: false })
    assert.deepEqual(readFileSync(join(workDir, FILENAME)), APPIMAGE)
    assert.equal((await fetchIt()).reused, true)

    writeFileSync(join(workDir, FILENAME), 'a different local file')
    await assert.rejects(fetchIt(), codeIs('local-appimage-differs'))
    assert.equal(readFileSync(join(workDir, FILENAME), 'utf8'), 'a different local file')
  })
})

describe('publication', () => {
  it('a dry run checks every key and writes nothing', async () => {
    const origin = fakeOrigin()
    seedCandidate(origin.root)
    const plan = await preparedPlan(origin)
    assert.deepEqual(
      plan.artifacts.map(({ label, objectKey }) => [label, objectKey]),
      [
        ['appimage', `${PUBLIC}/${FILENAME}`],
        ['sha256', `${PUBLIC}/${FILENAME}.sha256`],
        ['manifest', `${PUBLIC}/release.json`]
      ]
    )
    const states = await preflightLinuxPublicRelease({
      plan,
      targets: [origin.target],
      transportFor: () => origin.fake.transport
    })
    assert.deepEqual(
      states.map(({ state }) => state),
      ['missing', 'missing', 'missing']
    )
    assert.equal(existsSync(join(origin.root, PUBLIC)), false)
    assert.ok(origin.fake.requests.every(({ method }) => method === 'GET'))
  })

  it('copies create-only, reads back exactly, and a repeat run reuses', async () => {
    const neon = fakeOrigin('neon')
    const hetzner = fakeOrigin('hetzner')
    seedCandidate(neon.root)
    const plan = await preparedPlan(neon)
    const targets = [hetzner.target, neon.target]
    const transportFor = (target) =>
      target.name === 'neon' ? neon.fake.transport : hetzner.fake.transport
    const actions = []
    await publishLinuxPublicRelease({
      onPublished: ({ target, artifact, result }) =>
        actions.push(`${target} ${result.action} ${artifact.label}`),
      plan,
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    assert.deepEqual(actions, [
      'hetzner uploaded appimage',
      'hetzner uploaded sha256',
      'hetzner uploaded manifest',
      'neon uploaded appimage',
      'neon uploaded sha256',
      'neon uploaded manifest'
    ])
    for (const root of [neon.root, hetzner.root]) {
      assert.deepEqual(readFileSync(join(root, PUBLIC, FILENAME)), APPIMAGE)
      assert.equal(
        readFileSync(join(root, PUBLIC, `${FILENAME}.sha256`), 'utf8'),
        `${sha256(APPIMAGE)}  ${FILENAME}\n`
      )
      const published = readFileSync(join(root, PUBLIC, 'release.json'), 'utf8')
      assert.equal(published, plan.manifestText)
      assert.equal(JSON.parse(published).stage, 'release')
    }
    const puts = neon.fake.requests.filter(({ method }) => method === 'PUT')
    assert.ok(puts.every(({ key }) => key.startsWith(`${PUBLIC}/`)))

    const checks = await verifyLinuxPublicRelease({
      plan,
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    assert.equal(checks.length, 8)
    assert.ok(checks.every(({ state }) => state === 'identical'))

    actions.length = 0
    await publishLinuxPublicRelease({
      onPublished: ({ target, artifact, result }) =>
        actions.push(`${target} ${result.action} ${artifact.label}`),
      plan,
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    assert.ok(actions.every((line) => line.includes(' reused ')))
  })

  it('refuses to overwrite a public key that holds other bytes, writing nothing', async () => {
    const neon = fakeOrigin('neon')
    const hetzner = fakeOrigin('hetzner')
    seedCandidate(neon.root)
    seed(neon.root, `${PUBLIC}/release.json`, '{"someone":"else"}\n', 'application/json')
    const plan = await preparedPlan(neon)
    const transportFor = (target) =>
      target.name === 'neon' ? neon.fake.transport : hetzner.fake.transport
    await assert.rejects(
      publishLinuxPublicRelease({
        plan,
        readText: readRemoteTextObject,
        targets: [hetzner.target, neon.target],
        transportFor
      }),
      (error) => {
        assert.equal(error.code, 'linux-public-collision')
        assert.match(
          error.message,
          /\[neon\] releases\/linux-alpha\/0\.40\.0-alpha\.1\/release\.json/
        )
        return true
      }
    )
    assert.equal(existsSync(join(hetzner.root, PUBLIC)), false)
    assert.equal(existsSync(join(neon.root, PUBLIC, FILENAME)), false)
    assert.equal(
      readFileSync(join(neon.root, PUBLIC, 'release.json'), 'utf8'),
      '{"someone":"else"}\n'
    )
    assert.equal(
      [...neon.fake.requests, ...hetzner.fake.requests].filter(({ method }) => method === 'PUT')
        .length,
      0
    )
  })

  it('fails when release.json does not read back exactly as sent', async () => {
    const origin = fakeOrigin()
    seedCandidate(origin.root)
    const plan = await preparedPlan(origin)
    const tampered = async (args) => {
      const text = await readRemoteTextObject(args)
      return args.objectKey.endsWith('/release.json') && args.objectKey.startsWith(PUBLIC)
        ? text?.replace('"waived"', '"pass"')
        : text
    }
    await assert.rejects(
      publishLinuxPublicRelease({
        plan,
        readText: tampered,
        targets: [origin.target],
        transportFor: () => origin.fake.transport
      }),
      codeIs('linux-public-read-back-mismatch')
    )
    const checks = await verifyLinuxPublicRelease({
      plan,
      readText: tampered,
      targets: [origin.target],
      transportFor: () => origin.fake.transport
    })
    assert.equal(checks.at(-1).state, 'different')
  })

  it('refuses an AppImage on disk that is not the one release.json describes', async () => {
    const dir = scratch()
    const path = join(dir, FILENAME)
    writeFileSync(path, 'not the AppImage')
    const { acceptanceStatus, manifest } = buildLinuxPublicManifest({
      candidate: candidateManifest(),
      record: waiver(),
      recordCommit: 'c'.repeat(40)
    })
    await assert.rejects(
      planLinuxPublicRelease({ acceptanceStatus, appImagePath: path, manifest }),
      codeIs('local-appimage-differs')
    )
  })
})

describe('the verify verdict', () => {
  const ok = [{ objectKey: 'k', state: 'identical', target: 'neon' }]
  it('names every verified origin', () => {
    assert.equal(
      summarizeLinuxPublicVerify({ checks: ok, verified: ['hetzner', 'neon'] }),
      'VERIFY: every public object matches on hetzner, neon'
    )
  })
  it('fails when an origin was skipped, unless that is allowed, and then says so', () => {
    assert.throws(
      () => summarizeLinuxPublicVerify({ checks: ok, verified: ['hetzner'], skipped: ['neon'] }),
      codeIs('linux-public-verify-incomplete')
    )
    const line = summarizeLinuxPublicVerify({
      allowSkipped: true,
      checks: ok,
      skipped: ['neon'],
      verified: ['hetzner']
    })
    assert.match(line, /^VERIFY \(PARTIAL\): .* on hetzner; NOT verified on neon/)
    assert.doesNotMatch(line, /every origin/)
  })
  it('fails on any object that is not identical, or no origin at all', () => {
    assert.throws(
      () =>
        summarizeLinuxPublicVerify({
          checks: [...ok, { objectKey: 'k2', state: 'missing', target: 'neon' }],
          verified: ['neon']
        }),
      codeIs('linux-public-verify-failed')
    )
    assert.throws(
      () =>
        summarizeLinuxPublicVerify({
          checks: [],
          verified: [],
          skipped: ['neon'],
          allowSkipped: true
        }),
      codeIs('linux-public-verify-failed')
    )
  })
})

describe('pnpm release:publish:gpui:linux-download', () => {
  const script = join(repoRoot, 'scripts/publish-linux-public-release.mjs')
  const run = (...args) =>
    spawnSync(process.execPath, [script, ...args], {
      encoding: 'utf8',
      env: { PATH: process.env.PATH }
    })

  it('publishes into a fake origin and verifies it, end to end', () => {
    const repo = gitRepo()
    const recordCommit = repo.commitRecord(waiver())
    const origin = fakeOrigin()
    seedCandidate(origin.root)
    const common = [
      '--release-id',
      RELEASE_ID,
      '--repo',
      repo.dir,
      '--record-ref',
      'main',
      '--fake-target',
      origin.root,
      '--work-dir',
      join(scratch(), 'work')
    ]
    const published = run(...common)
    assert.equal(published.status, 0, published.stderr + published.stdout)
    assert.match(
      published.stdout,
      new RegExp(`record docs/acceptance/linux-alpha/${RELEASE_ID}\\.json at ${recordCommit}`)
    )
    assert.match(published.stdout, /FAKE TARGET: published/)
    assert.equal(
      JSON.parse(readFileSync(join(origin.root, PUBLIC, 'release.json'), 'utf8'))
        .acceptanceRecordUrl,
      `https://github.com/TheOrcDev/videorc/blob/${recordCommit}/docs/acceptance/linux-alpha/${RELEASE_ID}.json`
    )
    const verified = run(...common, '--verify')
    assert.equal(verified.status, 0, verified.stderr + verified.stdout)
    assert.match(verified.stdout, /VERIFY: every public object matches/)
  })

  it('publishes a Beta candidate under releases/linux-beta and verifies it, end to end', () => {
    const repo = gitRepo()
    const recordCommit = repo.commitRecord(betaWaiver())
    const origin = fakeOrigin()
    const candidate = seedBetaCandidate(origin.root)
    const common = [
      '--release-id',
      BETA_ID,
      '--repo',
      repo.dir,
      '--record-ref',
      'main',
      '--fake-target',
      origin.root,
      '--work-dir',
      join(scratch(), 'work')
    ]
    const published = run(...common)
    assert.equal(published.status, 0, published.stderr + published.stdout)
    assert.match(
      published.stdout,
      new RegExp(`record docs/acceptance/linux-beta/${BETA_ID}\\.json at ${recordCommit}`)
    )
    const manifest = JSON.parse(
      readFileSync(join(origin.root, BETA_PUBLIC, 'release.json'), 'utf8')
    )
    assert.equal(manifest.releaseId, BETA_ID)
    assert.equal(manifest.channel, 'beta')
    assert.equal(manifest.stage, 'public')
    assert.equal(manifest.acceptanceStatus, 'waived')
    assert.equal(manifest.sha256, candidate.sha256)
    assert.deepEqual(readFileSync(join(origin.root, BETA_PUBLIC, FILENAME)), APPIMAGE)
    assert.equal(existsSync(join(origin.root, 'releases/linux-alpha')), false)
    const verified = run(...common, '--verify')
    assert.equal(verified.status, 0, verified.stderr + verified.stdout)
    assert.match(verified.stdout, /VERIFY: every public object matches/)
  })

  it('--json prints only the public release.json on stdout, after the checks', () => {
    const repo = gitRepo()
    repo.commitRecord(waiver())
    const origin = fakeOrigin()
    seedCandidate(origin.root)
    const common = [
      '--release-id',
      RELEASE_ID,
      '--repo',
      repo.dir,
      '--record-ref',
      'main',
      '--fake-target',
      origin.root,
      '--work-dir',
      join(scratch(), 'work'),
      '--json'
    ]
    const published = run(...common)
    assert.equal(published.status, 0, published.stderr)
    const publishedText = readFileSync(join(origin.root, PUBLIC, 'release.json'), 'utf8')
    assert.equal(published.stdout, publishedText)
    assert.match(published.stderr, /FAKE TARGET: published/)
    const verified = run(...common, '--verify')
    assert.equal(verified.status, 0, verified.stderr)
    assert.equal(verified.stdout, publishedText)
    assert.match(verified.stderr, /VERIFY: every public object matches on fake:/)

    // A failed check prints no JSON at all.
    writeFileSync(join(origin.root, PUBLIC, `${FILENAME}.sha256`), 'tampered\n')
    const failed = run(...common, '--verify')
    assert.equal(failed.status, 1)
    assert.equal(failed.stdout, '')
  })

  it('refuses --fake-target when stored symbols are missing or bound to another AppImage', () => {
    const repo = gitRepo()
    repo.commitRecord(waiver())
    const missingOrigin = fakeOrigin()
    seedCandidate(missingOrigin.root, { withSymbols: false })
    const missing = run(
      '--release-id',
      RELEASE_ID,
      '--repo',
      repo.dir,
      '--record-ref',
      'main',
      '--fake-target',
      missingOrigin.root,
      '--work-dir',
      join(scratch(), 'work-missing')
    )
    assert.equal(missing.status, 1)
    assert.match(missing.stderr, /stored symbols manifest missing/)
    assert.equal(existsSync(join(missingOrigin.root, PUBLIC)), false)

    const mismatchOrigin = fakeOrigin()
    const manifest = seedCandidate(mismatchOrigin.root, { withSymbols: false })
    seedCandidateSymbols(mismatchOrigin.root, PREFIX, manifest, {
      artifactSha256: 'f'.repeat(64)
    })
    const mismatch = run(
      '--release-id',
      RELEASE_ID,
      '--repo',
      repo.dir,
      '--record-ref',
      'main',
      '--fake-target',
      mismatchOrigin.root,
      '--work-dir',
      join(scratch(), 'work-mismatch')
    )
    assert.equal(mismatch.status, 1)
    assert.match(mismatch.stderr, /artifact SHA-256 mismatch/)
    assert.equal(existsSync(join(mismatchOrigin.root, PUBLIC)), false)
  })

  it('fails closed on an empty flag value instead of falling back', () => {
    for (const flag of [
      '--fake-target',
      '--record-commit',
      '--work-dir',
      '--record-ref',
      '--repo'
    ]) {
      const result = run('--release-id', RELEASE_ID, flag, '')
      assert.equal(result.status, 1, flag)
      assert.match(result.stderr, new RegExp(`${flag} is empty`))
      assert.doesNotMatch(result.stdout + result.stderr, /origin|record docs/)
    }
    const blank = run('--release-id', RELEASE_ID, '--fake-target', '   ')
    assert.match(blank.stderr, /--fake-target is empty/)
  })

  it('refuses --upload without the matching confirmation, before reading anything', () => {
    const missing = run('--release-id', RELEASE_ID, '--upload')
    assert.equal(missing.status, 1)
    assert.match(missing.stderr, /--confirm-release-id \(missing\) is not 0\.40\.0-alpha\.1/)
    const wrong = run(
      '--release-id',
      RELEASE_ID,
      '--upload',
      '--confirm-release-id',
      '0.40.0-alpha.2'
    )
    assert.equal(wrong.status, 1)
    const mixed = run('--release-id', RELEASE_ID, '--upload', '--dry-run')
    assert.match(mixed.stderr, /different modes/)
  })
})
