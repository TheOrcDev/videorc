import { join } from 'node:path'

import {
  assertLinuxAlphaReleaseManifest,
  updateFeedArtifactNameFromYml,
  updateFeedFileMetadataFromYml,
  updateFeedSha512FromYml,
  updateFeedVersionFromYml
} from './linux-alpha-release.mjs'

export const LINUX_RELEASE_APPS = Object.freeze(['electron', 'gpui'])

const GPUI_REQUIRED_FILE_KEYS = Object.freeze([
  'appImage',
  'appRun',
  'backend',
  'bridge',
  'desktopEntry',
  'ffmpeg',
  'ffmpegBuildConfig',
  'ffmpegLicense',
  'ffmpegSource',
  'ffprobe',
  'unpackedApp'
])

export class LinuxReleaseValidationError extends Error {
  constructor(code, message) {
    super(message)
    this.name = 'LinuxReleaseValidationError'
    this.code = code
  }
}

/**
 * Parses CLI flags shared by `generate-linux-alpha-manifest.mjs`,
 * `validate-linux-release-artifact.mjs`, and `preflight-linux-release.mjs`.
 * Defaults to `electron` when neither `--app` nor `VIDEORC_LINUX_RELEASE_APP`
 * is set, preserving existing Electron invocations.
 */
export function parseLinuxReleaseCliArgs(argv = [], env = process.env) {
  let app = null
  let releaseDir = null
  let noUpdateFeed = false
  let help = false

  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    const [flag, inline] = arg.split('=', 2)
    const takeValue = () => {
      if (inline !== undefined) return inline
      if (index + 1 >= argv.length) {
        throw new LinuxReleaseValidationError('missing-flag-value', `${flag} needs a value.`)
      }
      index += 1
      return argv[index]
    }
    switch (flag) {
      case '--app':
        app = takeValue().trim().toLowerCase()
        break
      case '--release-dir':
        releaseDir = takeValue().trim()
        break
      case '--no-update-feed':
        noUpdateFeed = true
        break
      case '-h':
      case '--help':
        help = true
        break
      default:
        throw new LinuxReleaseValidationError('unknown-argument', `Unknown argument: ${arg}.`)
    }
  }

  const resolvedApp =
    (app ?? env.VIDEORC_LINUX_RELEASE_APP?.trim().toLowerCase() ?? '') || 'electron'
  if (!LINUX_RELEASE_APPS.includes(resolvedApp)) {
    throw new LinuxReleaseValidationError(
      'invalid-app',
      `Linux release app must be electron or gpui, got ${JSON.stringify(resolvedApp)}.`
    )
  }
  if (noUpdateFeed && resolvedApp !== 'gpui') {
    throw new LinuxReleaseValidationError(
      'invalid-flag-combination',
      '--no-update-feed is only valid with --app gpui.'
    )
  }

  return {
    app: resolvedApp,
    help,
    noUpdateFeed,
    releaseDir: releaseDir || env.VIDEORC_RELEASE_DIR?.trim() || null
  }
}

export function defaultLinuxReleaseDir(repoRoot, app = 'electron') {
  if (app === 'gpui') {
    return join(repoRoot, 'target', 'gpui-package', 'linux')
  }
  if (app === 'electron') {
    return join(repoRoot, 'apps', 'desktop', 'release')
  }
  throw new LinuxReleaseValidationError(
    'invalid-app',
    `Linux release app must be electron or gpui, got ${JSON.stringify(app)}.`
  )
}

/**
 * Resolves the unpacked directory layout for either the Electron build
 * (`linux-unpacked/`) or the GPUI AppDir (`Videorc/`).
 */
export function linuxReleaseLayout({ app = 'electron', releaseDir }) {
  if (app === 'gpui') {
    const unpackedDir = join(releaseDir, 'Videorc')
    const resourcesDir = join(unpackedDir, 'resources')
    return {
      app: 'gpui',
      unpackedDir,
      resourcesDir,
      unpackedApp: join(unpackedDir, 'Videorc'),
      backend: join(unpackedDir, 'videorc-backend'),
      bridge: join(unpackedDir, 'videorc-mcp'),
      appRun: join(unpackedDir, 'AppRun'),
      desktopEntry: join(unpackedDir, 'videorc.desktop'),
      ffmpeg: join(resourcesDir, 'ffmpeg', 'bin', 'ffmpeg'),
      ffprobe: join(resourcesDir, 'ffmpeg', 'bin', 'ffprobe'),
      ffmpegBuildConfig: join(resourcesDir, 'ffmpeg', 'BUILD-CONFIG.txt'),
      ffmpegLicense: join(resourcesDir, 'ffmpeg', 'LICENSE.txt'),
      ffmpegSource: join(resourcesDir, 'ffmpeg', 'SOURCE.txt')
    }
  }
  if (app === 'electron') {
    const unpackedDir = join(releaseDir, 'linux-unpacked')
    const resourcesDir = join(unpackedDir, 'resources')
    return {
      app: 'electron',
      unpackedDir,
      resourcesDir,
      unpackedApp: join(unpackedDir, 'videorc'),
      backend: join(resourcesDir, 'videorc-backend'),
      ffmpeg: join(resourcesDir, 'ffmpeg', 'bin', 'ffmpeg'),
      ffprobe: join(resourcesDir, 'ffmpeg', 'bin', 'ffprobe'),
      ffmpegBuildConfig: join(resourcesDir, 'ffmpeg', 'BUILD-CONFIG.txt'),
      ffmpegLicense: join(resourcesDir, 'ffmpeg', 'LICENSE.txt'),
      ffmpegSource: join(resourcesDir, 'ffmpeg', 'SOURCE.txt')
    }
  }
  throw new LinuxReleaseValidationError(
    'invalid-app',
    `Linux release app must be electron or gpui, got ${JSON.stringify(app)}.`
  )
}

export function validateLinuxReleaseFacts({
  actualSha256,
  actualSha512,
  actualSizeBytes,
  app = 'electron',
  bundledOauth = null,
  expectedSourceCommit,
  feedYml = null,
  ffmpegCapabilities,
  files,
  manifest,
  requireUpdateFeed = app === 'electron',
  sha256FileText
}) {
  if (!LINUX_RELEASE_APPS.includes(app)) {
    throw new LinuxReleaseValidationError(
      'invalid-app',
      `Linux release app must be electron or gpui, got ${JSON.stringify(app)}.`
    )
  }
  assertLinuxAlphaReleaseManifest(manifest)
  const checks = []
  const requireCheck = (id, ok, message) => {
    if (!ok) {
      throw new LinuxReleaseValidationError(id, message)
    }
    checks.push({ id, ok: true })
  }

  requireCheck(
    'app-contract',
    (manifest.app ?? 'electron') === app,
    `release.json app is ${JSON.stringify(manifest.app ?? 'electron')}, expected ${JSON.stringify(app)}.`
  )
  requireCheck(
    'source-commit-contract',
    /^[a-f0-9]{40}$/i.test(expectedSourceCommit ?? '') &&
      manifest.sourceCommit === expectedSourceCommit,
    'release.json sourceCommit must exactly match the checked-out Git commit.'
  )
  requireCheck(
    'candidate-stage',
    manifest.stage === 'candidate',
    'A stored Linux Alpha candidate must have stage=candidate.'
  )
  requireCheck(
    'unsigned-contract',
    manifest.signingStatus === 'unsigned',
    'Linux Alpha AppImage releases are unsigned.'
  )
  requireCheck(
    'artifact-sha256',
    actualSha256.toLowerCase() === manifest.sha256.toLowerCase(),
    'AppImage SHA-256 does not match release.json.'
  )
  requireCheck(
    'artifact-size',
    actualSizeBytes === manifest.sizeBytes,
    'AppImage byte size does not match release.json.'
  )
  requireCheck(
    'sha256-sidecar',
    sha256FileText.trim() === `${manifest.sha256}  ${manifest.filename}`,
    'AppImage .sha256 sidecar does not exactly match release.json.'
  )
  if (requireUpdateFeed || (feedYml !== null && feedYml !== undefined)) {
    requireCheck(
      'update-feed-artifact',
      typeof feedYml === 'string' && updateFeedArtifactNameFromYml(feedYml) === manifest.filename,
      'latest-linux.yml must reference the exact AppImage filename.'
    )
    requireCheck(
      'update-feed-version',
      updateFeedVersionFromYml(feedYml) === manifest.bundleVersion,
      'latest-linux.yml version must match release.json bundleVersion.'
    )
    const feedFile = updateFeedFileMetadataFromYml(feedYml, manifest.filename)
    requireCheck(
      'update-feed-sha512',
      typeof actualSha512 === 'string' &&
        updateFeedSha512FromYml(feedYml) === actualSha512 &&
        feedFile?.sha512 === actualSha512,
      'latest-linux.yml top-level and files-entry SHA-512 values must match the AppImage.'
    )
    requireCheck(
      'update-feed-size',
      feedFile?.size === actualSizeBytes,
      'latest-linux.yml files-entry byte size must match the AppImage.'
    )
  }
  requireCheck(
    'ffmpeg-lgpl',
    ffmpegCapabilities?.ok === true,
    `Bundled Linux FFmpeg failed the LGPL VAAPI/OpenH264 contract: ${(
      ffmpegCapabilities?.problems ?? ['missing capability report']
    ).join('; ')}.`
  )
  if (app === 'gpui') {
    for (const requiredKey of GPUI_REQUIRED_FILE_KEYS) {
      requireCheck(
        `file-${requiredKey}`,
        Boolean(files?.[requiredKey]),
        `Missing required GPUI Linux release file: ${requiredKey}.`
      )
    }
  }
  for (const [name, present] of Object.entries(files ?? {})) {
    if (app === 'gpui' && GPUI_REQUIRED_FILE_KEYS.includes(name)) continue
    requireCheck(`file-${name}`, Boolean(present), `Missing required Linux release file: ${name}.`)
  }
  if (app === 'gpui' || bundledOauth !== null) {
    requireCheck(
      'bundled-oauth',
      bundledOauth?.ok === true,
      `Bundled OAuth credentials check failed: ${(
        bundledOauth?.problems ?? ['missing bundled OAuth inspection report']
      ).join('; ')}.`
    )
  }

  return { app, checks, ok: true }
}

export function formatLinuxReleaseValidationReport(result) {
  return ['linux-release-artifact: PASS', ...result.checks.map((check) => `[ok] ${check.id}`)].join(
    '\n'
  )
}
