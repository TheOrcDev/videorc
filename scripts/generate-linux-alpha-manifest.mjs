#!/usr/bin/env node

import { spawnSync } from 'node:child_process'
import { mkdir, readFile, stat, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  buildLinuxAlphaReleaseManifest,
  buildLinuxUpdateFeedYml,
  findLatestLinuxAppImage,
  formatSha256File,
  LINUX_ALPHA_UPDATE_FEED_NAME,
  sha256File,
  sha512File
} from './lib/linux-alpha-release.mjs'
import {
  defaultLinuxReleaseDir,
  parseLinuxReleaseCliArgs
} from './lib/linux-release-artifact-validation.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

async function main() {
  const options = parseLinuxReleaseCliArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm release:manifest:linux [-- --app <electron|gpui>] [--release-dir <dir>] [--no-update-feed]'
    )
    return
  }
  const releaseDir = resolve(options.releaseDir ?? defaultLinuxReleaseDir(repoRoot, options.app))
  const artifactPath = await resolveArtifactPath(releaseDir)
  if (!artifactPath) {
    throw new Error(`No Linux x64 AppImage found under ${relativeToRepo(releaseDir)}.`)
  }

  const packageVersion = await readPackageVersion()
  const info = await stat(artifactPath)
  const sha256 = await sha256File(artifactPath)
  const manifest = buildLinuxAlphaReleaseManifest({
    app: options.app,
    artifactPath,
    packageVersion,
    sha256,
    sizeBytes: info.size,
    sourceCommit: currentCommit()
  })

  const outputDir = resolve(process.env.VIDEORC_RELEASE_MANIFEST_DIR ?? dirname(artifactPath))
  await mkdir(outputDir, { recursive: true })
  const manifestPath = join(outputDir, 'release.json')
  const shaPath = join(outputDir, `${manifest.filename}.sha256`)

  await writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`)
  await writeFile(shaPath, formatSha256File({ sha256, filename: manifest.filename }))

  console.log(`linux-alpha-release-manifest: wrote ${relativeToRepo(manifestPath)}`)
  console.log(`linux-alpha-release-manifest: wrote ${relativeToRepo(shaPath)}`)

  if (!options.noUpdateFeed) {
    const sha512 = await sha512File(artifactPath)
    const feedPath = join(outputDir, LINUX_ALPHA_UPDATE_FEED_NAME)
    const feedYml = buildLinuxUpdateFeedYml({
      filename: manifest.filename,
      releaseDate: manifest.releasedAt,
      sha512,
      sizeBytes: manifest.sizeBytes,
      version: manifest.bundleVersion
    })
    await writeFile(feedPath, feedYml)
    console.log(`linux-alpha-release-manifest: wrote ${relativeToRepo(feedPath)}`)
  }
  console.log(
    `linux-alpha-release-manifest: ${manifest.releaseId} ${manifest.filename} (${options.app})`
  )
}

async function resolveArtifactPath(releaseDir) {
  const explicit = process.env.VIDEORC_RELEASE_ARTIFACT
  if (explicit?.trim()) {
    return resolve(explicit)
  }
  return (await findLatestLinuxAppImage(releaseDir))?.path ?? null
}

async function readPackageVersion() {
  const packageJson = JSON.parse(
    await readFile(join(repoRoot, 'apps', 'desktop', 'package.json'), 'utf8')
  )
  if (typeof packageJson.version !== 'string' || !packageJson.version.trim()) {
    throw new Error('apps/desktop/package.json must include a version.')
  }
  return packageJson.version.trim()
}

function currentCommit() {
  const explicit = process.env.VIDEORC_RELEASE_SOURCE_COMMIT?.trim()
  if (explicit) {
    if (!/^[a-f0-9]{40}$/.test(explicit)) {
      throw new Error(
        'VIDEORC_RELEASE_SOURCE_COMMIT must be a lowercase full 40-character Git SHA.'
      )
    }
    return explicit
  }
  const result = spawnSync('git', ['rev-parse', 'HEAD'], {
    cwd: repoRoot,
    encoding: 'utf8'
  })
  if (result.status !== 0 || !result.stdout?.trim()) {
    throw new Error('Unable to resolve the source Git commit.')
  }
  return result.stdout.trim()
}

function relativeToRepo(path) {
  return path.startsWith(repoRoot) ? path.slice(repoRoot.length + 1) : path
}

main().catch((error) => {
  console.error(`linux-alpha-release-manifest: FAIL (${error?.message ?? 'unexpected error'})`)
  process.exit(1)
})
