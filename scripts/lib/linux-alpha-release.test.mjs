import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import { load as loadYaml } from 'js-yaml'

import {
  assertIsolatedLinuxObjectKey,
  assertLinuxAlphaReleaseManifest,
  assertLinuxAppImageArtifactNameTemplate,
  assertLinuxAppImageFilename,
  buildLinuxAlphaReleaseManifest,
  buildLinuxUpdateFeedYml,
  findLatestLinuxAppImage,
  LinuxAlphaReleaseError,
  linuxAlphaAppImageFilename,
  parseLinuxAlphaReleaseId,
  parseLinuxUpdateFeed,
  updateFeedArtifactNameFromYml,
  updateFeedSha512FromYml,
  updateFeedVersionFromYml
} from './linux-alpha-release.mjs'

const sourceCommit = 'a'.repeat(40)
const sha256 = 'b'.repeat(64)
const sha512 = Buffer.from('c'.repeat(64), 'hex').toString('base64')

function buildManifest(env = {}) {
  return buildLinuxAlphaReleaseManifest({
    artifactPath: '/tmp/Videorc-0.10.0-linux-x64.AppImage',
    env,
    packageVersion: '0.10.0',
    sha256,
    sizeBytes: 180_000_000,
    sourceCommit
  })
}

describe('Linux alpha release manifest', () => {
  it('emits the isolated unsigned candidate contract', () => {
    const manifest = buildManifest()
    assert.match(manifest.releasedAt, /^\d{4}-\d{2}-\d{2}T/)
    assert.deepEqual(
      { ...manifest, releasedAt: '<timestamp>' },
      {
        acceptanceRecordUrl: null,
        acceptanceStatus: 'pending',
        app: 'electron',
        architecture: 'x64',
        bundleVersion: '0.10.0',
        channel: 'alpha',
        displayVersion: '0.10.0 alpha 1',
        filename: 'Videorc-0.10.0-linux-x64.AppImage',
        knownIssuesUrl: 'https://www.videorc.com/linux-alpha',
        minimumOS: 'Ubuntu 24.04 LTS or later',
        objectKey: 'releases/linux-alpha/0.10.0-alpha.1/Videorc-0.10.0-linux-x64.AppImage',
        platform: 'linux',
        product: 'Videorc',
        releaseId: '0.10.0-alpha.1',
        releasedAt: '<timestamp>',
        releaseNotesUrl: 'https://www.videorc.com/releases/0.10.0-alpha.1',
        sha256,
        signingStatus: 'unsigned',
        sizeBytes: 180_000_000,
        sourceCommit,
        stage: 'candidate'
      }
    )
  })

  it('records app=gpui in release.json and rejects invalid apps', () => {
    const manifest = buildLinuxAlphaReleaseManifest({
      app: 'gpui',
      artifactPath: '/tmp/Videorc-0.10.0-linux-x64.AppImage',
      env: {},
      packageVersion: '0.10.0',
      sha256,
      sizeBytes: 180_000_000,
      sourceCommit
    })
    assert.equal(manifest.app, 'gpui')
    assert.throws(
      () =>
        buildLinuxAlphaReleaseManifest({
          app: 'tauri',
          artifactPath: '/tmp/Videorc-0.10.0-linux-x64.AppImage',
          env: {},
          packageVersion: '0.10.0',
          sha256,
          sizeBytes: 180_000_000,
          sourceCommit
        }),
      (error) => error instanceof LinuxAlphaReleaseError && error.code === 'invalid-app'
    )
    assert.throws(
      () => assertLinuxAlphaReleaseManifest({ ...manifest, app: 'unknown' }),
      (error) => error instanceof LinuxAlphaReleaseError && error.code === 'invalid-app'
    )
  })

  it('accepts a same-core alpha.N revision for the Linux lane', () => {
    const manifest = buildManifest({
      VIDEORC_RELEASE_ID: '0.10.0-alpha.2'
    })
    assert.equal(manifest.releaseId, '0.10.0-alpha.2')
    assert.equal(manifest.displayVersion, '0.10.0 alpha 2')
    assert.equal(
      manifest.objectKey,
      'releases/linux-alpha/0.10.0-alpha.2/Videorc-0.10.0-linux-x64.AppImage'
    )
  })

  it('rejects public promotion without an acceptance record', () => {
    assert.throws(
      () =>
        buildManifest({
          VIDEORC_LINUX_RELEASE_STAGE: 'public'
        }),
      (error) =>
        error instanceof LinuxAlphaReleaseError && error.code === 'public-stage-not-accepted'
    )
  })

  it('accepts stage=release, the published Linux Alpha word, only once accepted', () => {
    assert.throws(
      () => buildManifest({ VIDEORC_LINUX_RELEASE_STAGE: 'release' }),
      (error) =>
        error instanceof LinuxAlphaReleaseError && error.code === 'public-stage-not-accepted'
    )
    const manifest = buildManifest({
      VIDEORC_LINUX_ACCEPTANCE_RECORD_URL:
        'https://github.com/TheOrcDev/videorc/blob/0123456789abcdef0123456789abcdef01234567/docs/acceptance/linux-alpha/0.10.0-alpha.1.json',
      VIDEORC_LINUX_ACCEPTANCE_STATUS: 'waived',
      VIDEORC_LINUX_RELEASE_STAGE: 'release'
    })
    assert.equal(manifest.stage, 'release')
    assert.throws(
      () => assertLinuxAlphaReleaseManifest({ ...manifest, stage: 'shipped' }),
      (error) => error instanceof LinuxAlphaReleaseError && error.code === 'invalid-stage'
    )
  })

  it('rejects macOS or Windows storage keys and feed names', () => {
    const manifest = buildManifest()
    for (const [override, code] of [
      [
        { objectKey: 'releases/windows/0.10.0-alpha.1/Videorc-0.10.0-linux-x64.AppImage' },
        'cross-platform-object-key'
      ],
      [
        { objectKey: 'releases/macos/0.10.0-alpha.1/Videorc-0.10.0-linux-x64.AppImage' },
        'cross-platform-object-key'
      ],
      [{ platform: 'windows' }, 'invalid-platform'],
      [{ signingStatus: 'signed' }, 'invalid-signingStatus'],
      [{ bundleVersion: '0.10' }, 'invalid-bundle-version'],
      [{ filename: 'Videorc-0.9.9-linux-x64.AppImage' }, 'stale-appimage-filename'],
      [{ minimumOS: 'Ubuntu 22.04' }, 'invalid-minimum-linux'],
      [{ sourceCommit: 'deadbeef' }, 'invalid-source-commit']
    ]) {
      assert.throws(
        () => assertLinuxAlphaReleaseManifest({ ...manifest, ...override }),
        (error) => error instanceof LinuxAlphaReleaseError && error.code === code
      )
    }
  })
})

describe('Linux AppImage and updater names', () => {
  it('pins the desktop Linux artifactName to the x64 contract', async () => {
    const builderConfig = loadYaml(
      await readFile(
        join(dirname(fileURLToPath(import.meta.url)), '../../apps/desktop/electron-builder.yml'),
        'utf8'
      )
    )
    assert.equal(builderConfig.linux.artifactName, '${productName}-${version}-${os}-x64.${ext}')
    assert.equal(
      assertLinuxAppImageArtifactNameTemplate(builderConfig.linux.artifactName),
      builderConfig.linux.artifactName
    )
    assert.equal(linuxAlphaAppImageFilename('0.10.0'), 'Videorc-0.10.0-linux-x64.AppImage')
    assert.throws(
      () =>
        assertLinuxAppImageArtifactNameTemplate('${productName}-${version}-${os}-${arch}.${ext}'),
      (error) =>
        error instanceof LinuxAlphaReleaseError && error.code === 'linux-artifact-name-uses-arch'
    )
    assert.throws(
      () =>
        assertLinuxAppImageArtifactNameTemplate('${productName}-${version}-${os}-x86_64.${ext}'),
      (error) =>
        error instanceof LinuxAlphaReleaseError && error.code === 'linux-artifact-name-mismatch'
    )
  })

  it('ignores electron-builder AppImage names that use x86_64', async () => {
    const releaseDir = await mkdtemp(join(tmpdir(), 'linux-alpha-appimage-'))
    try {
      await writeFile(join(releaseDir, 'Videorc-0.10.0-linux-x86_64.AppImage'), 'stale')
      assert.equal(await findLatestLinuxAppImage(releaseDir), null)
      await writeFile(join(releaseDir, 'Videorc-0.10.0-linux-x64.AppImage'), 'ok')
      const found = await findLatestLinuxAppImage(releaseDir)
      assert.equal(found?.path, join(releaseDir, 'Videorc-0.10.0-linux-x64.AppImage'))
    } finally {
      await rm(releaseDir, { recursive: true, force: true })
    }
  })

  it('accepts only the x64 AppImage product name', () => {
    assert.equal(
      assertLinuxAppImageFilename('/tmp/Videorc-0.10.0-linux-x64.AppImage'),
      'Videorc-0.10.0-linux-x64.AppImage'
    )
    for (const name of [
      'Videorc-0.10.0-linux-x64.exe',
      'Videorc-0.10.0-mac-arm64.dmg',
      'Videorc-0.10.0-linux-x86_64.AppImage',
      'other-0.10.0-linux-x64.AppImage'
    ]) {
      assert.throws(
        () => assertLinuxAppImageFilename(`/tmp/${name}`),
        (error) =>
          error instanceof LinuxAlphaReleaseError && error.code === 'invalid-appimage-filename'
      )
    }
  })

  it('parses <version>-alpha.N and <version>-beta.N release ids', () => {
    assert.deepEqual(parseLinuxAlphaReleaseId('0.10.0-alpha.3'), {
      bundleVersion: '0.10.0',
      channel: 'alpha',
      prereleaseNumber: 3
    })
    assert.deepEqual(parseLinuxAlphaReleaseId('0.39.2-beta.1'), {
      bundleVersion: '0.39.2',
      channel: 'beta',
      prereleaseNumber: 1
    })
    for (const id of ['0.10.0', '0.10.0-rc.1', '0.10.0-beta']) {
      assert.throws(
        () => parseLinuxAlphaReleaseId(id),
        (error) => error instanceof LinuxAlphaReleaseError && error.code === 'invalid-release-id',
        id
      )
    }
  })

  it('builds a Beta release.json under releases/linux-beta with the Beta words', () => {
    const manifest = buildLinuxAlphaReleaseManifest({
      app: 'gpui',
      artifactPath: '/release/Videorc-0.39.2-linux-x64.AppImage',
      env: { VIDEORC_RELEASE_ID: '0.39.2-beta.1' },
      packageVersion: '0.39.2',
      releasedAt: '2026-12-16T10:00:00.000Z',
      sha256: 'a'.repeat(64),
      sizeBytes: 10,
      sourceCommit: 'b'.repeat(40)
    })
    assert.equal(manifest.channel, 'beta')
    assert.equal(manifest.displayVersion, '0.39.2 beta 1')
    assert.equal(
      manifest.objectKey,
      'releases/linux-beta/0.39.2-beta.1/Videorc-0.39.2-linux-x64.AppImage'
    )
    assert.equal(manifest.knownIssuesUrl, 'https://www.videorc.com/linux-beta')
    for (const name of ['Ubuntu 24.04', 'GNOME', 'Omarchy', 'Hyprland', 'Wayland', 'x64'])
      assert.ok(manifest.minimumOS.includes(name), name)
    assert.equal(manifest.stage, 'candidate')

    const refuses = (overrides, code) =>
      assert.throws(
        () => assertLinuxAlphaReleaseManifest({ ...manifest, ...overrides }),
        (error) => error instanceof LinuxAlphaReleaseError && error.code === code
      )
    refuses({ channel: 'alpha' }, 'invalid-channel')
    refuses({ minimumOS: 'Ubuntu 24.04 LTS or later' }, 'invalid-minimum-linux')
    refuses(
      { objectKey: 'releases/linux-alpha/0.39.2-beta.1/Videorc-0.39.2-linux-x64.AppImage' },
      'invalid-object-key'
    )
    refuses({ knownIssuesUrl: 'https://www.videorc.com/linux-alpha' }, 'invalid-known-issues-url')
    refuses({ displayVersion: '0.39.2 alpha 1' }, 'invalid-display-version')
    // A public Beta says stage public (videorc-web's Beta check), never release.
    refuses(
      {
        stage: 'release',
        acceptanceStatus: 'waived',
        acceptanceRecordUrl:
          'https://github.com/TheOrcDev/videorc/blob/0123456789abcdef0123456789abcdef01234567/docs/acceptance/linux-beta/0.39.2-beta.1.json'
      },
      'invalid-stage'
    )
  })

  it('writes and parses a Linux-only update feed', () => {
    const yml = buildLinuxUpdateFeedYml({
      filename: 'Videorc-0.10.0-linux-x64.AppImage',
      releaseDate: '2026-09-25T00:00:00.000Z',
      sha512,
      sizeBytes: 180_000_000,
      version: '0.10.0'
    })
    const feed = parseLinuxUpdateFeed(yml)
    assert.equal(feed.version, '0.10.0')
    assert.equal(updateFeedArtifactNameFromYml(yml), 'Videorc-0.10.0-linux-x64.AppImage')
    assert.equal(updateFeedVersionFromYml(yml), '0.10.0')
    assert.equal(updateFeedSha512FromYml(yml), sha512)
    assert.match(yml, /latest-linux\.yml|Videorc-0\.10\.0-linux-x64\.AppImage/)
    assert.doesNotMatch(yml, /latest\.yml|latest-mac\.yml/)
  })

  it('keeps Linux Alpha packaging, validation, and hash-bound upload after faster source gates', async () => {
    const workflow = loadYaml(
      await readFile(
        new URL('../../.github/workflows/release-linux-alpha.yml', import.meta.url),
        'utf8'
      )
    )
    const steps = workflow.jobs.candidate.steps.map((step) => step.name)
    assert.equal(workflow.permissions.actions, 'read')
    assert.ok(steps.includes('Cache cargo build'))
    assert.ok(steps.includes('Cache pinned Linux FFmpeg'))
    assert.ok(steps.includes('Reuse same-commit Linux CI rust gates when they already passed'))
    assert.ok(steps.includes('Run Linux clippy gate'))
    assert.ok(steps.includes('Run Linux unit gate'))
    assert.ok(steps.includes('Run script tests'))
    assert.ok(steps.includes('Build unsigned Linux AppImage'))
    assert.ok(steps.includes('Validate AppImage, sha256, feed, and bundled LGPL FFmpeg'))
    assert.ok(steps.includes('Store immutable private Linux Alpha candidate'))
    const clippy = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Run Linux clippy gate'
    )
    const unit = workflow.jobs.candidate.steps.find((step) => step.name === 'Run Linux unit gate')
    assert.equal(clippy.if, "${{ steps.reuse.outputs.reused != 'true' }}")
    assert.equal(unit.if, "${{ steps.reuse.outputs.reused != 'true' }}")
    assert.equal(clippy.env.CARGO_BUILD_JOBS, '2')
    assert.equal(unit.env.CARGO_BUILD_JOBS, '1')
    assert.equal(unit.env.RUST_MIN_STACK, '8388608')
    assert.match(unit.run, /profile\.dev\.debug="line-tables-only"/)
    assert.match(unit.run, /profile\.dev\.package\.videorc-backend\.opt-level=0/)
    assert.match(clippy.run, /cargo clippy -p videorc-backend/)
    assert.match(unit.run, /cargo test -p videorc-backend/)
    assert.match(clippy.run, /143/)
    assert.match(unit.run, /143/)
    assert.doesNotMatch(clippy.run, /pnpm test:scripts/)
    assert.doesNotMatch(unit.run, /pnpm test:scripts/)

    // Plan 262 B6 (Q8): app input is required with no default so routine
    // `-f release_id=...` dispatches never silently switch apps.
    assert.deepEqual(workflow.on.workflow_dispatch.inputs.app.options, ['electron', 'gpui'])
    assert.equal(workflow.on.workflow_dispatch.inputs.app.required, true)
    assert.equal(workflow.on.workflow_dispatch.inputs.app.default, undefined)
    assert.ok(steps.includes('Free runner disk space'))
    assert.ok(steps.includes('Install GPUI Linux packaging dependencies'))
    assert.ok(steps.includes('Install clang 21 for libwebrtc'))
    assert.ok(steps.includes('Build unsigned GPUI Linux AppImage'))
    const verifySource = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Verify current protected-main source'
    )
    const clangStep = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Install clang 21 for libwebrtc'
    )
    const gpuiBuild = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Build unsigned GPUI Linux AppImage'
    )
    const electronBuild = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Build unsigned Linux AppImage'
    )
    const validateStep = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Validate AppImage, sha256, feed, and bundled LGPL FFmpeg'
    )
    const uploadStep = workflow.jobs.candidate.steps.find(
      (step) => step.name === 'Store immutable private Linux Alpha candidate'
    )
    assert.match(verifySource.run, /inputs\.app must be explicitly set to electron or gpui/)
    assert.match(clangStep.run, /gpg --batch --export "\$expected_fpr"/)
    assert.match(clangStep.run, /\/etc\/apt\/keyrings\/apt\.llvm\.org\.gpg/)
    assert.equal(gpuiBuild.if, "${{ inputs.app == 'gpui' }}")
    assert.equal(electronBuild.if, "${{ inputs.app == 'electron' }}")
    assert.equal(gpuiBuild.env.CARGO_BUILD_JOBS, '1')
    assert.match(
      gpuiBuild.run,
      /cargo build --locked --release -p videorc-backend --bin videorc-backend --bin videorc-mcp/
    )
    assert.match(gpuiBuild.run, /cargo build --locked --release -p videorc-app --bin Videorc/)
    assert.match(gpuiBuild.run, /pnpm package:gpui:linux -- --appimage/)
    assert.match(validateStep.run, /pnpm release:validate:linux -- --app/)
    assert.match(validateStep.run, /pnpm check:gpui-packaged-app --/)
    assert.match(validateStep.run, /--release/)
    assert.match(uploadStep.env.VIDEORC_RELEASE_DIR, /target\/gpui-package\/linux/)
    assert.match(
      uploadStep.env.VIDEORC_LINUX_FFMPEG_LICENSE_PATH,
      /target\/gpui-package\/linux\/Videorc\/resources\/ffmpeg\/LICENSE\.txt/
    )
  })

  it('rejects object keys that would mutate another platform lane', () => {
    assert.doesNotThrow(() =>
      assertIsolatedLinuxObjectKey(
        'candidates/linux-alpha/0.10.0-alpha.1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/latest-linux.yml'
      )
    )
    for (const key of [
      'releases/windows/latest/latest.yml',
      'updates/macos/latest-mac.yml',
      'candidates/windows/0.10.0-alpha.1/deadbeef/latest.yml',
      'releases/linux-alpha/0.10.0-alpha.1/latest.yml'
    ]) {
      assert.throws(
        () => assertIsolatedLinuxObjectKey(key),
        (error) =>
          error instanceof LinuxAlphaReleaseError && error.code === 'cross-platform-object-key'
      )
    }
  })
})
