import assert from 'node:assert/strict'
import { mkdtemp, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, it } from 'node:test'

import { buildLinuxUpdateFeedYml, sha256File, sha512File } from './linux-alpha-release.mjs'
import {
  assertPendingLinuxCandidateManifest,
  assertPrivateLinuxCandidateS3Config,
  buildLinuxCandidateStoragePlan,
  classifyLinuxCandidateObjectHead,
  LinuxReleaseCandidateError,
  linuxCandidateIdentity,
  linuxCandidatePrefix
} from './linux-release-candidate.mjs'

const sourceCommit = 'b'.repeat(40)
const filename = 'Videorc-0.10.0-linux-x64.AppImage'

async function seed() {
  const releaseDir = await mkdtemp(join(tmpdir(), 'videorc-linux-candidate-'))
  const appImagePath = join(releaseDir, filename)
  await writeFile(appImagePath, 'unsigned-appimage')
  const sha256 = await sha256File(appImagePath)
  const sha512 = await sha512File(appImagePath)
  const sizeBytes = Buffer.byteLength('unsigned-appimage')
  const manifest = {
    acceptanceRecordUrl: null,
    acceptanceStatus: 'pending',
    architecture: 'x64',
    bundleVersion: '0.10.0',
    channel: 'alpha',
    displayVersion: '0.10.0 alpha 1',
    filename,
    knownIssuesUrl: 'https://www.videorc.com/linux-alpha',
    minimumOS: 'Ubuntu 24.04 LTS or later',
    objectKey: `releases/linux-alpha/0.10.0-alpha.1/${filename}`,
    platform: 'linux',
    product: 'Videorc',
    releaseId: '0.10.0-alpha.1',
    releasedAt: '2026-09-25T00:00:00.000Z',
    releaseNotesUrl: 'https://www.videorc.com/releases/0.10.0-alpha.1',
    sha256,
    signingStatus: 'unsigned',
    sizeBytes,
    sourceCommit,
    stage: 'candidate'
  }
  const manifestPath = join(releaseDir, 'release.json')
  const ffmpegLicensePath = join(releaseDir, 'license.txt')
  const ffmpegSourcePath = join(releaseDir, 'source.txt')
  await writeFile(manifestPath, `${JSON.stringify(manifest)}\n`)
  await writeFile(join(releaseDir, `${filename}.sha256`), `${sha256}  ${filename}\n`)
  await writeFile(
    join(releaseDir, 'latest-linux.yml'),
    buildLinuxUpdateFeedYml({
      filename,
      releaseDate: '2026-09-25T00:00:00.000Z',
      sha512,
      sizeBytes,
      version: '0.10.0'
    })
  )
  await writeFile(ffmpegLicensePath, 'ffmpeg license')
  await writeFile(ffmpegSourcePath, 'ffmpeg source offer')
  return {
    ffmpegLicensePath,
    ffmpegSourcePath,
    manifest,
    manifestPath,
    releaseDir
  }
}

describe('Linux Alpha candidate storage', () => {
  it('plans only isolated linux-alpha candidate keys', async () => {
    const seeded = await seed()
    const plan = await buildLinuxCandidateStoragePlan(seeded)
    assert.equal(plan.prefix, `candidates/linux-alpha/0.10.0-alpha.1/${sourceCommit}`)
    assert.equal(
      plan.candidateIdentity,
      linuxCandidateIdentity({
        appImageSha256: seeded.manifest.sha256,
        releaseId: '0.10.0-alpha.1',
        sourceCommit
      })
    )
    assert.equal(
      linuxCandidatePrefix(seeded.manifest),
      `candidates/linux-alpha/0.10.0-alpha.1/${sourceCommit}`
    )
    const keys = plan.artifacts.map((artifact) => artifact.objectKey)
    assert.ok(keys.every((key) => key.startsWith(plan.prefix)))
    assert.ok(keys.every((key) => key.includes('linux-alpha')))
    assert.ok(keys.includes(`${plan.prefix}/latest-linux.yml`))
    for (const key of keys) {
      assert.doesNotMatch(
        key,
        /releases\/windows|releases\/macos|latest-mac\.yml|(^|\/)latest\.yml$/
      )
    }
  })

  it('isolates GPUI candidate prefix and identity from Electron at the same releaseId and commit', async () => {
    const seeded = await seed()
    const electronPlan = await buildLinuxCandidateStoragePlan(seeded)
    const gpuiManifest = { ...seeded.manifest, app: 'gpui' }
    await writeFile(seeded.manifestPath, `${JSON.stringify(gpuiManifest)}\n`)
    // Plan 280: GPUI candidates fail closed if their split symbols archive or
    // Build ID manifest is missing (Electron candidates do not need them).
    await assert.rejects(
      () => buildLinuxCandidateStoragePlan({ ...seeded, manifest: gpuiManifest }),
      (error) =>
        error instanceof LinuxReleaseCandidateError &&
        (error.code === 'missing-candidate-symbols' ||
          error.code === 'missing-candidate-symbols-manifest')
    )
    await writeFile(
      join(seeded.releaseDir, 'Videorc-0.10.0-linux-x64-symbols.tar.gz'),
      'debug-tarball'
    )
    await assert.rejects(
      () => buildLinuxCandidateStoragePlan({ ...seeded, manifest: gpuiManifest }),
      (error) =>
        error instanceof LinuxReleaseCandidateError &&
        error.code === 'missing-candidate-symbols-manifest'
    )
    await writeFile(join(seeded.releaseDir, 'symbols-manifest.json'), '{"schemaVersion":1}\n')
    const gpuiPlan = await buildLinuxCandidateStoragePlan({ ...seeded, manifest: gpuiManifest })

    assert.equal(electronPlan.prefix, `candidates/linux-alpha/0.10.0-alpha.1/${sourceCommit}`)
    assert.equal(gpuiPlan.prefix, `candidates/linux-alpha/0.10.0-alpha.1/${sourceCommit}/gpui`)
    assert.notEqual(gpuiPlan.prefix, electronPlan.prefix)
    assert.equal(
      gpuiPlan.candidateIdentity,
      `linux:gpui:0.10.0-alpha.1:${sourceCommit}:sha256:${seeded.manifest.sha256}`
    )
    assert.notEqual(gpuiPlan.candidateIdentity, electronPlan.candidateIdentity)
    assert.ok(
      gpuiPlan.artifacts.every((artifact) => artifact.objectKey.startsWith(`${gpuiPlan.prefix}/`))
    )
    const gpuiKeys = gpuiPlan.artifacts.map((artifact) => artifact.objectKey)
    assert.ok(
      gpuiKeys.includes(`${gpuiPlan.prefix}/symbols/Videorc-0.10.0-linux-x64-symbols.tar.gz`),
      'GPUI Linux candidate must permanently store its split symbols archive privately'
    )
    assert.ok(
      gpuiKeys.includes(`${gpuiPlan.prefix}/symbols/symbols-manifest.json`),
      'GPUI Linux candidate must store its symbols manifest privately'
    )
  })

  it('rejects a public or accepted candidate manifest', () => {
    const pending = {
      acceptanceRecordUrl: null,
      acceptanceStatus: 'pending',
      architecture: 'x64',
      bundleVersion: '0.10.0',
      channel: 'alpha',
      displayVersion: '0.10.0 alpha 1',
      filename,
      knownIssuesUrl: 'https://www.videorc.com/linux-alpha',
      minimumOS: 'Ubuntu 24.04 LTS or later',
      objectKey: `releases/linux-alpha/0.10.0-alpha.1/${filename}`,
      platform: 'linux',
      product: 'Videorc',
      releaseId: '0.10.0-alpha.1',
      releasedAt: '2026-09-25T00:00:00.000Z',
      releaseNotesUrl: 'https://www.videorc.com/releases/0.10.0-alpha.1',
      sha256: 'a'.repeat(64),
      signingStatus: 'unsigned',
      sizeBytes: 12,
      sourceCommit,
      stage: 'candidate'
    }
    assert.doesNotThrow(() => assertPendingLinuxCandidateManifest(pending))
    assert.throws(
      () => assertPendingLinuxCandidateManifest({ ...pending, stage: 'pilot' }),
      (error) =>
        error instanceof LinuxReleaseCandidateError && error.code === 'candidate-not-private'
    )
  })

  it('classifies identical heads and collisions', () => {
    const artifact = {
      objectKey: 'candidates/linux-alpha/x/y/z',
      sha256: 'ab'.repeat(32),
      sizeBytes: 8
    }
    const headers = (entries) => ({
      get(name) {
        return entries[name] ?? null
      }
    })
    assert.equal(
      classifyLinuxCandidateObjectHead({
        artifact,
        response: {
          headers: headers({
            'content-length': '8',
            'x-amz-meta-sha256': artifact.sha256
          }),
          ok: true,
          status: 200
        }
      }),
      'identical'
    )
    assert.equal(
      classifyLinuxCandidateObjectHead({
        artifact,
        response: { headers: headers({}), ok: false, status: 404 }
      }),
      'missing'
    )
    assert.throws(
      () =>
        classifyLinuxCandidateObjectHead({
          artifact,
          response: {
            headers: headers({
              'content-length': '8',
              'x-amz-meta-sha256': 'cd'.repeat(32)
            }),
            ok: true,
            status: 200
          }
        }),
      (error) =>
        error instanceof LinuxReleaseCandidateError && error.code === 'candidate-storage-collision'
    )
  })

  it('requires an HTTPS candidate endpoint', () => {
    assert.doesNotThrow(() =>
      assertPrivateLinuxCandidateS3Config({ endpointUrl: 'https://storage.example.test' })
    )
    assert.throws(
      () => assertPrivateLinuxCandidateS3Config({ endpointUrl: 'http://storage.example.test' }),
      (error) =>
        error instanceof LinuxReleaseCandidateError &&
        error.code === 'insecure-candidate-storage-endpoint'
    )
  })
})
