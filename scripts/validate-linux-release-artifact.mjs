#!/usr/bin/env node

import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { readFile, stat } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { assessLinuxFfmpegCapabilities } from './lib/ffmpeg-linux-pin.mjs'
import { LINUX_ALPHA_UPDATE_FEED_NAME, sha256File, sha512File } from './lib/linux-alpha-release.mjs'
import {
  defaultLinuxReleaseDir,
  formatLinuxReleaseValidationReport,
  linuxReleaseLayout,
  parseLinuxReleaseCliArgs,
  validateLinuxReleaseFacts
} from './lib/linux-release-artifact-validation.mjs'
import { inspectBundledOauthBinary, stripBundledOauthEnv } from './lib/release-bundled-oauth.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

async function main() {
  const options = parseLinuxReleaseCliArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm release:validate:linux [-- --app <electron|gpui>] [--release-dir <dir>] [--no-update-feed]'
    )
    return
  }
  if (process.platform !== 'linux') {
    throw new Error(`Linux release validation must run on linux, got ${process.platform}.`)
  }
  const releaseDir = resolve(options.releaseDir ?? defaultLinuxReleaseDir(repoRoot, options.app))
  const manifestPath = resolve(
    process.env.VIDEORC_RELEASE_MANIFEST_PATH ?? join(releaseDir, 'release.json')
  )
  const manifest = JSON.parse(await readFile(manifestPath, 'utf8'))
  const appImagePath = join(releaseDir, manifest.filename)
  const appImageInfo = await stat(appImagePath)
  const layout = linuxReleaseLayout({ app: options.app, releaseDir })
  const feedPath = join(releaseDir, LINUX_ALPHA_UPDATE_FEED_NAME)
  const requireUpdateFeed = options.app === 'electron' || !options.noUpdateFeed
  const feedYml =
    requireUpdateFeed || existsSync(feedPath) ? await readFile(feedPath, 'utf8') : null

  const files = {
    appImage: existsSync(appImagePath),
    backend: existsSync(layout.backend),
    ffmpeg: existsSync(layout.ffmpeg),
    ffmpegBuildConfig: existsSync(layout.ffmpegBuildConfig),
    ffmpegLicense: existsSync(layout.ffmpegLicense),
    ffmpegSource: existsSync(layout.ffmpegSource),
    ffprobe: existsSync(layout.ffprobe),
    unpackedApp: existsSync(layout.unpackedApp),
    ...(options.app === 'gpui'
      ? {
          appRun: existsSync(layout.appRun),
          bridge: existsSync(layout.bridge),
          desktopEntry: existsSync(layout.desktopEntry)
        }
      : {})
  }

  const bundledOauth =
    options.app === 'gpui'
      ? inspectBundledOauthBinary({
          binary: existsSync(layout.backend) ? await readFile(layout.backend) : null,
          binaryLabel: 'Videorc/videorc-backend',
          env: process.env
        })
      : null

  const result = validateLinuxReleaseFacts({
    actualSha256: await sha256File(appImagePath),
    actualSha512: await sha512File(appImagePath),
    actualSizeBytes: appImageInfo.size,
    app: options.app,
    bundledOauth,
    expectedSourceCommit: expectedSourceCommit(),
    feedYml,
    ffmpegCapabilities: probeBundledFfmpeg(layout.ffmpeg),
    files,
    manifest,
    requireUpdateFeed,
    sha256FileText: await readFile(join(releaseDir, `${manifest.filename}.sha256`), 'utf8')
  })

  console.log(formatLinuxReleaseValidationReport(result))
}

function probeBundledFfmpeg(executable) {
  if (!existsSync(executable)) {
    return { ok: false, problems: [`missing bundled ffmpeg at ${executable}`] }
  }
  const childEnv = stripBundledOauthEnv(process.env)
  const versionOutput = execFileSync(executable, ['-version'], {
    encoding: 'utf8',
    env: childEnv,
    maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe']
  })
  const encodersOutput = execFileSync(executable, ['-hide_banner', '-encoders'], {
    encoding: 'utf8',
    env: childEnv,
    maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe']
  })
  const listing = (flag) =>
    execFileSync(executable, ['-hide_banner', flag], {
      encoding: 'utf8',
      env: childEnv,
      maxBuffer: 16 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe']
    })
  const filtersOutput = listing('-filters')
  return assessLinuxFfmpegCapabilities({
    encodersOutput,
    filtersOutput,
    versionOutput,
    // The replay ring (plan 181): segment muxer, concat demuxer, aac_adtstoasc.
    muxersOutput: listing('-muxers'),
    demuxersOutput: listing('-demuxers'),
    bitstreamFiltersOutput: listing('-bsfs')
  })
}

function currentCommit() {
  const result = spawnSync('git', ['rev-parse', 'HEAD'], {
    cwd: repoRoot,
    encoding: 'utf8',
    env: stripBundledOauthEnv(process.env)
  })
  if (result.status !== 0 || !/^[a-f0-9]{40}$/i.test(result.stdout?.trim() ?? '')) {
    throw new Error('Unable to resolve the exact checked-out source commit.')
  }
  return result.stdout.trim()
}

function expectedSourceCommit() {
  const explicit = process.env.VIDEORC_RELEASE_SOURCE_COMMIT?.trim()
  if (explicit) {
    if (!/^[a-f0-9]{40}$/.test(explicit)) {
      throw new Error(
        'VIDEORC_RELEASE_SOURCE_COMMIT must be a lowercase full 40-character Git SHA.'
      )
    }
    return explicit
  }
  return currentCommit()
}

main().catch((error) => {
  console.error(`linux-release-artifact: FAIL (${error?.message ?? 'unexpected error'})`)
  process.exit(1)
})
