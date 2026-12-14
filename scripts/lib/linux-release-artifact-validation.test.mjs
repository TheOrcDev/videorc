import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { describe, it } from 'node:test'

import { assertLinuxAlphaReleaseManifest, buildLinuxUpdateFeedYml } from './linux-alpha-release.mjs'
import {
  LinuxReleaseValidationError,
  defaultLinuxReleaseDir,
  formatLinuxReleaseValidationReport,
  linuxReleaseLayout,
  parseLinuxReleaseCliArgs,
  validateLinuxReleaseFacts
} from './linux-release-artifact-validation.mjs'
import { RELEASE_BUNDLED_OAUTH_ENV, inspectBundledOauthBinary } from './release-bundled-oauth.mjs'

const sourceCommit = 'd'.repeat(40)
const sha256 = 'e'.repeat(64)
const sha512 = Buffer.from('f'.repeat(64), 'hex').toString('base64')
const filename = 'Videorc-0.10.0-linux-x64.AppImage'

function manifest(overrides = {}) {
  return {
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
    sizeBytes: 180_000_000,
    sourceCommit,
    stage: 'candidate',
    ...overrides
  }
}

function facts(overrides = {}) {
  return {
    actualSha256: sha256,
    actualSha512: sha512,
    actualSizeBytes: 180_000_000,
    expectedSourceCommit: sourceCommit,
    feedYml: buildLinuxUpdateFeedYml({
      filename,
      releaseDate: '2026-09-25T00:00:00.000Z',
      sha512,
      sizeBytes: 180_000_000,
      version: '0.10.0'
    }),
    ffmpegCapabilities: { ok: true, problems: [] },
    files: {
      appImage: true,
      backend: true,
      ffmpeg: true,
      ffmpegBuildConfig: true,
      ffmpegLicense: true,
      ffmpegSource: true,
      ffprobe: true,
      unpackedApp: true
    },
    manifest: manifest(),
    sha256FileText: `${sha256}  ${filename}\n`,
    ...overrides
  }
}

describe('Linux release artifact validation', () => {
  it('passes a matching unsigned AppImage, Linux feed, and LGPL FFmpeg report', () => {
    const result = validateLinuxReleaseFacts(facts())
    assert.equal(result.ok, true)
    assert.match(formatLinuxReleaseValidationReport(result), /^linux-release-artifact: PASS/)
    assert.ok(result.checks.some((check) => check.id === 'ffmpeg-lgpl'))
  })

  it('fails closed when bundled FFmpeg is not LGPL VAAPI/OpenH264', () => {
    assert.throws(
      () =>
        validateLinuxReleaseFacts(
          facts({
            ffmpegCapabilities: { ok: false, problems: ['forbidden configure flag --enable-gpl'] }
          })
        ),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'ffmpeg-lgpl'
    )
  })

  it('fails when the source commit or sidecar drifts', () => {
    assert.throws(
      () => validateLinuxReleaseFacts(facts({ expectedSourceCommit: 'c'.repeat(40) })),
      (error) =>
        error instanceof LinuxReleaseValidationError && error.code === 'source-commit-contract'
    )
    assert.throws(
      () => validateLinuxReleaseFacts(facts({ sha256FileText: `${sha256}  other\n` })),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'sha256-sidecar'
    )
  })

  it('parses Electron and GPUI CLI modes and resolves their unpacked layouts', () => {
    assert.deepEqual(parseLinuxReleaseCliArgs([], {}), {
      app: 'electron',
      help: false,
      noUpdateFeed: false,
      releaseDir: null
    })
    assert.deepEqual(
      parseLinuxReleaseCliArgs(['--', '--app', 'gpui', '--release-dir', '/out'], {}),
      {
        app: 'gpui',
        help: false,
        noUpdateFeed: false,
        releaseDir: '/out'
      }
    )
    assert.deepEqual(
      parseLinuxReleaseCliArgs(['--no-update-feed'], {
        VIDEORC_LINUX_RELEASE_APP: 'gpui',
        VIDEORC_RELEASE_DIR: '/env-out'
      }),
      {
        app: 'gpui',
        help: false,
        noUpdateFeed: true,
        releaseDir: '/env-out'
      }
    )
    assert.throws(
      () => parseLinuxReleaseCliArgs(['--no-update-feed'], {}),
      (error) =>
        error instanceof LinuxReleaseValidationError && error.code === 'invalid-flag-combination'
    )
    assert.throws(
      () => parseLinuxReleaseCliArgs(['--app', 'tauri'], {}),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'invalid-app'
    )
    assert.throws(
      () => parseLinuxReleaseCliArgs(['--bogus'], {}),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'unknown-argument'
    )

    assert.equal(
      defaultLinuxReleaseDir('/repo', 'electron'),
      path.join('/repo', 'apps', 'desktop', 'release')
    )
    assert.equal(
      defaultLinuxReleaseDir('/repo', 'gpui'),
      path.join('/repo', 'target', 'gpui-package', 'linux')
    )

    const electronLayout = linuxReleaseLayout({ app: 'electron', releaseDir: '/r' })
    assert.equal(electronLayout.unpackedApp, path.join('/r', 'linux-unpacked', 'videorc'))
    assert.equal(
      electronLayout.backend,
      path.join('/r', 'linux-unpacked', 'resources', 'videorc-backend')
    )

    const gpuiLayout = linuxReleaseLayout({ app: 'gpui', releaseDir: '/r' })
    assert.equal(gpuiLayout.unpackedApp, path.join('/r', 'Videorc', 'Videorc'))
    assert.equal(gpuiLayout.backend, path.join('/r', 'Videorc', 'videorc-backend'))
    assert.equal(gpuiLayout.bridge, path.join('/r', 'Videorc', 'videorc-mcp'))
    assert.equal(gpuiLayout.appRun, path.join('/r', 'Videorc', 'AppRun'))
    assert.equal(gpuiLayout.desktopEntry, path.join('/r', 'Videorc', 'videorc.desktop'))
    assert.equal(
      gpuiLayout.ffmpeg,
      path.join('/r', 'Videorc', 'resources', 'ffmpeg', 'bin', 'ffmpeg')
    )
  })

  it('validates a GPUI AppImage with AppDir files, compiled-in OAuth, and optional update feed', () => {
    const oauthEnv = Object.fromEntries(
      RELEASE_BUNDLED_OAUTH_ENV.map((name) => [name, `${name.toLowerCase()}-val`])
    )
    const okOauth = inspectBundledOauthBinary({
      binary: Buffer.from(Object.values(oauthEnv).join('\0'), 'utf8'),
      binaryLabel: 'Videorc/videorc-backend',
      env: oauthEnv
    })
    const gpuiFacts = (overrides = {}) =>
      facts({
        app: 'gpui',
        bundledOauth: okOauth,
        files: {
          appImage: true,
          appRun: true,
          backend: true,
          bridge: true,
          desktopEntry: true,
          ffmpeg: true,
          ffmpegBuildConfig: true,
          ffmpegLicense: true,
          ffmpegSource: true,
          ffprobe: true,
          unpackedApp: true
        },
        manifest: manifest({ app: 'gpui' }),
        ...overrides
      })

    const withFeed = validateLinuxReleaseFacts(gpuiFacts())
    assert.equal(withFeed.ok, true)
    assert.equal(withFeed.app, 'gpui')
    assert.ok(withFeed.checks.some((check) => check.id === 'bundled-oauth'))
    assert.ok(withFeed.checks.some((check) => check.id === 'file-bridge'))
    assert.ok(withFeed.checks.some((check) => check.id === 'update-feed-artifact'))

    // GPUI validation succeeds without latest-linux.yml when requireUpdateFeed is false.
    const withoutFeed = validateLinuxReleaseFacts(
      gpuiFacts({ feedYml: null, requireUpdateFeed: false })
    )
    assert.equal(withoutFeed.ok, true)
    assert.equal(
      withoutFeed.checks.some((check) => check.id.startsWith('update-feed-')),
      false
    )

    // GPUI fails closed when videorc-mcp or compiled-in OAuth is missing.
    assert.throws(
      () =>
        validateLinuxReleaseFacts(
          gpuiFacts({
            files: { ...gpuiFacts().files, bridge: false }
          })
        ),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'file-bridge'
    )
    assert.throws(
      () => validateLinuxReleaseFacts(gpuiFacts({ bundledOauth: null })),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'bundled-oauth'
    )
    assert.throws(
      () =>
        validateLinuxReleaseFacts(
          gpuiFacts({
            bundledOauth: { ok: false, problems: ['missing VIDEORC_BUNDLED_TWITCH_CLIENT_ID'] }
          })
        ),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'bundled-oauth'
    )

    // Refuses cross-app manifest mismatches in both directions.
    assert.throws(
      () => validateLinuxReleaseFacts(gpuiFacts({ manifest: manifest({ app: 'electron' }) })),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'app-contract'
    )
    assert.throws(
      () => validateLinuxReleaseFacts(facts({ manifest: manifest({ app: 'gpui' }) })),
      (error) => error instanceof LinuxReleaseValidationError && error.code === 'app-contract'
    )
  })

  it('generates valid GPUI Linux manifests from a GPUI release dir with and without latest-linux.yml', async () => {
    const repoRoot = path.resolve(import.meta.dirname, '..', '..')
    const version = JSON.parse(
      await readFile(path.join(repoRoot, 'apps', 'desktop', 'package.json'), 'utf8')
    ).version
    const appImageName = `Videorc-${version}-linux-x64.AppImage`
    const dir = await mkdtemp(path.join(tmpdir(), 'videorc-gpui-manifest-'))
    const script = path.join(repoRoot, 'scripts', 'generate-linux-alpha-manifest.mjs')
    try {
      await writeFile(path.join(dir, appImageName), 'gpui-appimage-bytes')
      const baseEnv = {
        ...process.env,
        VIDEORC_RELEASE_ID: `${version}-alpha.1`,
        VIDEORC_RELEASE_SOURCE_COMMIT: sourceCommit
      }

      const withFeed = spawnSync(
        process.execPath,
        [script, '--app', 'gpui', '--release-dir', dir],
        { cwd: repoRoot, encoding: 'utf8', env: baseEnv }
      )
      assert.equal(withFeed.status, 0, withFeed.stderr)
      const generated = JSON.parse(await readFile(path.join(dir, 'release.json'), 'utf8'))
      assert.doesNotThrow(() => assertLinuxAlphaReleaseManifest(generated))
      assert.equal(generated.app, 'gpui')
      assert.equal(generated.filename, appImageName)
      assert.equal(generated.sourceCommit, sourceCommit)
      assert.equal(existsSync(path.join(dir, `${appImageName}.sha256`)), true)
      assert.equal(existsSync(path.join(dir, 'latest-linux.yml')), true)

      // --no-update-feed omits latest-linux.yml for standalone GPUI usage.
      await rm(path.join(dir, 'latest-linux.yml'))
      const withoutFeed = spawnSync(
        process.execPath,
        [script, '--app', 'gpui', '--release-dir', dir, '--no-update-feed'],
        { cwd: repoRoot, encoding: 'utf8', env: baseEnv }
      )
      assert.equal(withoutFeed.status, 0, withoutFeed.stderr)
      assert.equal(existsSync(path.join(dir, 'release.json')), true)
      assert.equal(existsSync(path.join(dir, `${appImageName}.sha256`)), true)
      assert.equal(existsSync(path.join(dir, 'latest-linux.yml')), false)
    } finally {
      await rm(dir, { recursive: true, force: true })
    }
  })
})
