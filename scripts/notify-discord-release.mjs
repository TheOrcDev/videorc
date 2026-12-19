#!/usr/bin/env node
// Post a short release announcement to the Videorc Discord channel.
//
// Runs at the END of the release process (after that platform is publicly
// live) so followers see what the update brings. The message is intentionally
// SHORT: the release title + up to a few highlights from the changelog
// entry — the full notes live on the website. Alpha entries name the
// platform and channel and link to the matching download page.
//
//   node scripts/notify-discord-release.mjs [releaseId] [--platform linux] [--dry-run]
//
// - releaseId defaults to the newest changelog entry (the one just shipped).
// - --platform names the one platform this post is for, when one entry serves
//   two that go out at different times (0.39.2-beta.1: macOS, then the Linux
//   Beta). The post then says "for Linux" and links that download.
// - --dry-run prints the exact payload without posting.
//
// SECURITY: the webhook URL is a post-anywhere credential and this repo is
// public — it is NEVER hardcoded here. It is read from the env var
// VIDEORC_DISCORD_RELEASE_WEBHOOK, which lives in ~/.videorc-release.env
// (gitignored, already sourced by the release build). The script refuses to
// run without it and never echoes the URL.

import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'

import { loadChangelogEntries } from './lib/changelog.mjs'

const WEBHOOK_ENV = 'VIDEORC_DISCORD_RELEASE_WEBHOOK'
const MAX_HIGHLIGHTS = 4
const WINDOWS_ALPHA_DOWNLOAD_URL = 'https://www.videorc.com/download/windows'
const DOWNLOAD_CHOOSER_URL = 'https://www.videorc.com/download'
// The download a single-platform Beta post links. /download/windows is the
// account download, which serves the GPUI Windows Beta once videorc-web's
// VIDEORC_WINDOWS_BETA_STATE is public (videorc-web #228).
const BETA_DOWNLOAD_URLS = Object.freeze({
  linux: DOWNLOAD_CHOOSER_URL,
  windows: 'https://www.videorc.com/download/windows'
})
const PLATFORM_LABELS = { macos: 'macOS', windows: 'Windows', linux: 'Linux' }
const repoRoot = dirname(dirname(fileURLToPath(import.meta.url)))

/** Strip inline markdown emphasis/links so a highlight reads clean in Discord. */
function stripInline(text) {
  return text
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .replace(/[*_`]/g, '')
    .trim()
}

/**
 * Build the short Discord message from a changelog entry. `platform` scopes the
 * post to one platform the entry lists (a Linux Beta post of a macOS and Linux
 * entry).
 */
export function buildDiscordReleaseMessage(entry, { platform = null } = {}) {
  const entryPlatforms = entry.platforms ?? ['macos']
  if (platform !== null && !entryPlatforms.includes(platform)) {
    throw new Error(`${entry.version} does not list ${platform}.`)
  }
  const platforms = platform === null ? entryPlatforms : [platform]
  const isAlpha = entry.channel === 'alpha'
  const version = isAlpha
    ? formatReleaseVersion(entry.version)
    : entry.version.replace(/-beta\.\d+$/, '')
  // A Beta for Linux or Windows alone names its platform and links its
  // download, so macOS followers never read it as their update. Windows gets
  // the Beta label only on a Beta entry (a later stable Windows release is not
  // a Beta); Linux keeps its earlier behaviour for every non-Alpha entry.
  const solo = platforms.length === 1 ? platforms[0] : null
  const soloBeta =
    !isAlpha && (solo === 'linux' || (solo === 'windows' && entry.channel === 'beta')) ? solo : null
  const audience = isAlpha || soloBeta ? ` for ${formatPlatforms(platforms)}` : ''
  const highlights = entry.highlights
    .slice(0, MAX_HIGHLIGHTS)
    .map((item) => `• ${stripInline(item)}`)
  const lines = [`🚀 **Videorc ${version}${audience}: ${entry.title}**`, '', ...highlights]
  if (entry.highlights.length > MAX_HIGHLIGHTS) {
    lines.push('', '…and more.')
  }
  const downloadLine = isAlpha
    ? alphaDownloadLine(platforms)
    : soloBeta
      ? `Download the ${PLATFORM_LABELS[soloBeta]} Beta: ${BETA_DOWNLOAD_URLS[soloBeta]}`
      : null
  if (downloadLine) {
    lines.push('', downloadLine)
  }
  return lines.join('\n')
}

function formatPlatforms(platforms) {
  return platforms.map((platform) => PLATFORM_LABELS[platform] ?? platform).join(' and ')
}

function alphaDownloadLine(platforms) {
  if (platforms.length === 1 && platforms[0] === 'windows') {
    return `Download the Windows Alpha: ${WINDOWS_ALPHA_DOWNLOAD_URL}`
  }
  if (platforms.length === 1 && platforms[0] === 'linux') {
    return `Download the Linux Alpha: ${DOWNLOAD_CHOOSER_URL}`
  }
  return `Choose your Alpha download: ${DOWNLOAD_CHOOSER_URL}`
}

function formatReleaseVersion(version) {
  const [core, preRelease] = version.split('-')
  if (!preRelease) return core
  const [tag, number] = preRelease.split('.')
  const capitalized = tag.charAt(0).toUpperCase() + tag.slice(1)
  return number ? `${core} ${capitalized} ${number}` : `${core} ${capitalized}`
}

async function main() {
  const { releaseControllerEnabled } = await import('./lib/release-coordinator.mjs')
  if (await releaseControllerEnabled())
    throw new Error(
      'Controller enabled: use release:announce with the exact --request and --platform for durable notification identity.'
    )

  const argv = process.argv.slice(2)
  const dryRun = argv.includes('--dry-run')
  const platformIndex = argv.indexOf('--platform')
  const platform = platformIndex === -1 ? null : (argv[platformIndex + 1] ?? '')
  if (platform !== null && !Object.keys(PLATFORM_LABELS).includes(platform)) {
    console.error(`--platform is one of ${Object.keys(PLATFORM_LABELS).join(', ')}.`)
    process.exit(1)
  }
  const releaseId = argv.find(
    (arg, index) => !arg.startsWith('--') && !(platformIndex !== -1 && index === platformIndex + 1)
  )

  const entries = await loadChangelogEntries(join(repoRoot, 'changelog'))
  const entry = releaseId
    ? entries.find((candidate) => candidate.version === releaseId)
    : entries[0]
  if (!entry) {
    console.error(`No changelog entry found${releaseId ? ` for ${releaseId}` : ''}.`)
    process.exit(1)
  }

  const content = buildDiscordReleaseMessage(entry, { platform })

  if (dryRun) {
    console.log('--- Discord release message (dry run, not posted) ---')
    console.log(content)
    return
  }

  const webhook = process.env[WEBHOOK_ENV]?.trim()
  if (!webhook) {
    console.error(
      `${WEBHOOK_ENV} is not set. Add it to ~/.videorc-release.env (never commit it) and source that file, or pass --dry-run.`
    )
    process.exit(1)
  }

  const response = await fetch(webhook, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    // flags:4 = SUPPRESS_EMBEDS — keep it a plain text post, no link unfurls.
    body: JSON.stringify({ content, flags: 4, allowed_mentions: { parse: [] } })
  })

  if (!response.ok) {
    const detail = await response.text().catch(() => '')
    // Never surface the webhook URL in the error.
    console.error(
      `Discord webhook POST failed: ${response.status} ${response.statusText} ${detail}`
    )
    process.exit(1)
  }

  console.log(`Posted ${entry.version} release announcement to Discord.`)
}

// Only run when invoked directly (not when imported by the unit test).
if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error))
    process.exit(1)
  })
}
