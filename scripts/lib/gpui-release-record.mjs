// The GPUI app's release record (plan 260 S5.5; the release guide, "Publishing" and
// "Switching on": `.claude/skills/videorc-release/gpui.md`). The Electron
// release's record is `release.json` (`beta-release-manifest.mjs`), which the
// upload, finalize and download-page machinery reads; the GPUI release must never be
// mistaken for it, so its record is its own file, `gpui-release.json`, and is
// written only for a candidate that `release:validate:macos --app gpui` passed.
//
// It records what the guide asks for: the version V-prime and the bridge build's
// version V, the two source commits (the bridge's at V, the GPUI app's at V-prime,
// a later commit), the DMG, and the update pair under `updates/gpui/macos/`.
// Nothing here uploads or publishes.
import { bridgeHandoffProblems } from './gpui-bridge-version.mjs'
import { MACOS_FEED_FILE } from './gpui-update-feed.mjs'

export const GPUI_RECORD_FILE = 'gpui-release.json'
export const GPUI_MACOS_UPDATES_PREFIX = 'updates/gpui/macos'

const COMMIT = /^[0-9a-f]{40}$/
const DMG_NAME = /^Videorc-(\d+\.\d+\.\d+)-mac-(arm64|x64|universal)\.dmg$/

const nonEmpty = (value) => typeof value === 'string' && value.trim().length > 0

/**
 * The record of a validated GPUI release candidate. Throws, naming why, when the
 * pieces are not one release: the feed and the DMG at `version`, the GPUI release
 * above the bridge build, two different full source commits.
 */
export function buildGpuiMacosReleaseRecord({
  version,
  bridgeVersion,
  bridgeCommit,
  gpuiCommit,
  teamId,
  feed,
  feedSha256,
  dmg,
  validatedAt = new Date().toISOString()
}) {
  const record = {
    schema: 1,
    product: 'Videorc',
    app: 'gpui',
    platform: 'macos',
    architecture: feed.arch,
    version,
    ...(bridgeVersion === undefined
      ? {}
      : { bridge: { version: bridgeVersion, sourceCommit: bridgeCommit } }),
    gpui: { version: feed.version, sourceCommit: gpuiCommit },
    // Only a candidate that passed `--notarized` is recorded, so these are facts.
    signing: { teamId, notarized: true, stapled: true },
    dmg: { filename: dmg.filename, sha256: dmg.sha256, sizeBytes: dmg.sizeBytes },
    update: {
      prefix: GPUI_MACOS_UPDATES_PREFIX,
      feedFile: MACOS_FEED_FILE,
      feedSha256,
      zip: feed.file.name,
      zipSize: feed.file.size,
      zipSha512: feed.file.sha512,
      releaseDate: feed.releaseDate
    },
    validatedAt
  }
  if (bridgeVersion !== undefined && !nonEmpty(bridgeCommit)) {
    throw new Error(
      'a bridge version needs the bridge commit: the guide records two source commits'
    )
  }
  if (bridgeVersion === undefined && bridgeCommit !== undefined) {
    throw new Error('a bridge commit needs the bridge version it was built at')
  }
  const problems = gpuiRecordProblems(record)
  if (problems.length > 0) throw new Error(problems.join('; '))
  return record
}

/** Why a record is not one consistent GPUI release. Empty when it is. Pure. */
export function gpuiRecordProblems(record) {
  const problems = []
  const version = record?.version
  if (record?.app !== 'gpui' || record?.platform !== 'macos') {
    problems.push('the record is not a GPUI macOS record')
  }
  if (!nonEmpty(version)) problems.push('the record has no version')
  if (!COMMIT.test(record?.gpui?.sourceCommit ?? '')) {
    problems.push('the GPUI commit is not a 40-character sha')
  }
  if (record?.gpui?.version !== version) {
    problems.push(`the feed is ${record?.gpui?.version}, the release is ${version}`)
  }
  if (!nonEmpty(record?.signing?.teamId)) problems.push('the record names no signing team')
  const dmg = DMG_NAME.exec(record?.dmg?.filename ?? '')
  if (!dmg || dmg[1] !== version) {
    problems.push(`the DMG ${record?.dmg?.filename} is not Videorc-${version}-mac-<arch>.dmg`)
  }
  const zip = record?.update?.zip
  if (zip !== `Videorc-${version}-mac-${record?.architecture}.zip`) {
    problems.push(`the update zip ${zip} is not Videorc-${version}-mac-${record?.architecture}.zip`)
  }
  if (record?.bridge !== undefined) {
    if (!COMMIT.test(record.bridge.sourceCommit ?? '')) {
      problems.push('the bridge commit is not a 40-character sha')
    }
    if (record.bridge.sourceCommit === record?.gpui?.sourceCommit) {
      problems.push(
        'the bridge build and the GPUI app share one commit: the guide records two source commits (V and a later V-prime)'
      )
    }
    problems.push(
      ...bridgeHandoffProblems({ bridgeVersion: record.bridge.version, gpuiVersion: version })
    )
  }
  return problems
}

const VALUE_FLAGS = new Set([
  '--app',
  '--dmg',
  '--feed-dir',
  '--version',
  '--bridge-version',
  '--bridge-commit',
  '--gpui-commit',
  '--out'
])

/** `release:record:gpui:macos`'s command line. */
export function parseRecordArgs(argv) {
  const given = {}
  let force = false
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--force') force = true
    else if (VALUE_FLAGS.has(arg)) {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      given[arg] = argv[++index]
    } else throw new Error(`unknown argument ${arg}`)
  }
  for (const flag of ['--app', '--dmg', '--feed-dir', '--version']) {
    if (given[flag] === undefined) throw new Error(`the record needs ${flag}`)
  }
  if (given['--bridge-version'] !== undefined && given['--bridge-commit'] === undefined) {
    throw new Error('--bridge-version needs --bridge-commit: the guide records two source commits')
  }
  if (given['--bridge-commit'] !== undefined && given['--bridge-version'] === undefined) {
    throw new Error('--bridge-commit needs --bridge-version')
  }
  const options = {
    app: given['--app'],
    dmg: given['--dmg'],
    feedDir: given['--feed-dir'],
    version: given['--version'],
    force
  }
  if (given['--bridge-version'] !== undefined) {
    options.bridgeVersion = given['--bridge-version']
    options.bridgeCommit = given['--bridge-commit']
  }
  if (given['--gpui-commit'] !== undefined) options.gpuiCommit = given['--gpui-commit']
  if (given['--out'] !== undefined) options.out = given['--out']
  return options
}
