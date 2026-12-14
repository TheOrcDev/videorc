import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, it } from 'node:test'

import {
  checkGpuiFeedDir,
  gpuiFeedProblems,
  gpuiMacosChangelogEntry,
  gpuiPackagedAppArgs,
  parseGpuiMacFeed,
  parseValidateArgs
} from './gpui-release-validation.mjs'
import { sha512Base64, updateInfoYamlFromDigests } from './gpui-update-feed.mjs'

const ZIP = 'Videorc-0.39.1-mac-arm64.zip'
const BYTES = Buffer.from('the zip bytes')

function feedText({
  version = '0.39.1',
  name = ZIP,
  sha512 = sha512Base64(BYTES),
  size = BYTES.length
} = {}) {
  return updateInfoYamlFromDigests({
    version,
    files: [{ name, size, sha512 }],
    releaseDate: '2026-12-07T10:00:00.000Z'
  })
}

const OK_NOTARIZATION = { stapled: true, notarized: true, source: 'Notarized Developer ID' }

function folder(files) {
  const dir = mkdtempSync(join(tmpdir(), 'gpui-validation-'))
  for (const [name, content] of Object.entries(files)) writeFileSync(join(dir, name), content)
  return dir
}

describe('the GPUI feed file', () => {
  it('reads what feed:gpui writes', () => {
    const feed = parseGpuiMacFeed(feedText())
    assert.equal(feed.version, '0.39.1')
    assert.equal(feed.arch, 'arm64')
    assert.deepEqual(feed.file, { name: ZIP, sha512: sha512Base64(BYTES), size: BYTES.length })
  })

  it('refuses a version that is not a plain x.y.z', () => {
    assert.throws(
      () =>
        parseGpuiMacFeed(
          feedText({ version: '0.39.1-beta.1', name: 'Videorc-0.39.1-beta.1-mac-arm64.zip' })
        ),
      /not a plain x\.y\.z/
    )
  })

  it('refuses a file name that is not the version and architecture it claims', () => {
    assert.throws(
      () => parseGpuiMacFeed(feedText({ name: 'Videorc-0.39.0-mac-arm64.zip' })),
      /is not Videorc-0\.39\.1-mac/
    )
  })

  it('refuses a digest that is not a SHA-512 and a size that is not a size', () => {
    assert.throws(() => parseGpuiMacFeed(feedText({ sha512: 'AAAA' })), /not a base64 SHA-512/)
    const zeroSize = feedText().replace(`size: ${BYTES.length}`, 'size: 0')
    assert.notEqual(zeroSize, feedText())
    assert.throws(() => parseGpuiMacFeed(zeroSize), /not a positive integer/)
  })

  it('refuses text that is not a feed', () => {
    assert.throws(() => parseGpuiMacFeed(''), /empty/)
    assert.throws(() => parseGpuiMacFeed('version: ['), /not YAML/)
  })
})

describe('what makes a feed and its zip a release', () => {
  const feed = () => parseGpuiMacFeed(feedText())
  const good = () => ({
    feed: feed(),
    digest: { size: BYTES.length, sha512: sha512Base64(BYTES) },
    zippedVersion: '0.39.1',
    zipNotarization: OK_NOTARIZATION,
    version: '0.39.1',
    bridgeVersion: '0.39.0'
  })

  it('passes a consistent pair above the bridge', () => {
    assert.deepEqual(gpuiFeedProblems(good()), [])
  })

  it('names a feed that is not the version being released', () => {
    const problems = gpuiFeedProblems({ ...good(), version: '0.39.2' })
    assert.match(problems.join('\n'), /feed says 0\.39\.1.*0\.39\.2/s)
  })

  it('names a zip that is not the file the feed describes', () => {
    const wrongSize = gpuiFeedProblems({ ...good(), digest: { ...good().digest, size: 1 } })
    assert.match(wrongSize.join('\n'), /size 1 vs/)
    const wrongHash = gpuiFeedProblems({ ...good(), digest: { ...good().digest, sha512: 'x' } })
    assert.match(wrongHash.join('\n'), /sha512 differs/)
  })

  it('names a zipped app of another version', () => {
    const problems = gpuiFeedProblems({ ...good(), zippedVersion: '0.39.0' })
    assert.match(problems.join('\n'), /zipped app is 0\.39\.0, the feed says 0\.39\.1/)
  })

  it('names an app in the zip that is not stapled or not notarised', () => {
    const unstapled = gpuiFeedProblems({
      ...good(),
      zipNotarization: { stapled: false, notarized: true, source: 'Notarized Developer ID' }
    })
    assert.match(unstapled.join('\n'), /not stapled/)
    const adHoc = gpuiFeedProblems({
      ...good(),
      zipNotarization: { stapled: true, notarized: false, source: 'no usable signature' }
    })
    assert.match(adHoc.join('\n'), /Gatekeeper does not accept.*no usable signature/s)
  })

  it('refuses a release at or below the bridge build (the V-prime rule)', () => {
    const equal = gpuiFeedProblems({ ...good(), bridgeVersion: '0.39.1' })
    assert.match(equal.join('\n'), /not above the bridge build 0\.39\.1/)
    const below = gpuiFeedProblems({ ...good(), bridgeVersion: '0.40.0' })
    assert.match(below.join('\n'), /not above the bridge build 0\.40\.0/)
  })

  it('does not apply the bridge rule when no bridge version is given', () => {
    assert.deepEqual(gpuiFeedProblems({ ...good(), bridgeVersion: undefined }), [])
  })

  it('compares versions numerically, not as text', () => {
    const feed10 = parseGpuiMacFeed(
      feedText({ version: '0.40.10', name: 'Videorc-0.40.10-mac-arm64.zip' })
    )
    assert.deepEqual(
      gpuiFeedProblems({
        ...good(),
        feed: feed10,
        zippedVersion: '0.40.10',
        version: '0.40.10',
        bridgeVersion: '0.40.9'
      }),
      []
    )
  })
})

describe('a feed folder on disk', () => {
  const deps = {
    readZipVersion: () => '0.39.1',
    readZipNotarization: () => OK_NOTARIZATION
  }

  it('passes the folder feed:gpui wrote', async () => {
    const dir = folder({ 'latest-mac.yml': feedText(), [ZIP]: BYTES })
    try {
      const result = await checkGpuiFeedDir({
        dir,
        version: '0.39.1',
        bridgeVersion: '0.39.0',
        ...deps
      })
      assert.deepEqual(result.problems, [])
      assert.equal(result.feed.version, '0.39.1')
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  it('fails a folder with no feed file, or no zip', async () => {
    const empty = folder({})
    const noZip = folder({ 'latest-mac.yml': feedText() })
    try {
      assert.match(
        (await checkGpuiFeedDir({ dir: empty, version: '0.39.1', ...deps })).problems.join(),
        /has no latest-mac\.yml/
      )
      assert.match(
        (await checkGpuiFeedDir({ dir: noZip, version: '0.39.1', ...deps })).problems.join(),
        /is not in/
      )
    } finally {
      rmSync(empty, { recursive: true, force: true })
      rmSync(noZip, { recursive: true, force: true })
    }
  })

  it('fails a zip whose bytes changed after the feed was written', async () => {
    const dir = folder({ 'latest-mac.yml': feedText(), [ZIP]: Buffer.from('other bytes!') })
    try {
      const { problems } = await checkGpuiFeedDir({ dir, version: '0.39.1', ...deps })
      assert.match(problems.join('\n'), /is not the file the feed describes/)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  it('reports a malformed feed as a problem, not a crash', async () => {
    const dir = folder({ 'latest-mac.yml': 'version: 1.2\nfiles: []\n' })
    try {
      const { problems } = await checkGpuiFeedDir({ dir, version: '0.39.1', ...deps })
      assert.equal(problems.length, 1)
      assert.match(problems[0], /not a plain x\.y\.z/)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  it('still reads the zip when only the feed version is off, so one run shows every finding', async () => {
    let read = false
    const dir = folder({ 'latest-mac.yml': feedText(), [ZIP]: BYTES })
    try {
      await checkGpuiFeedDir({
        dir,
        version: '0.39.2',
        readZipVersion: () => {
          read = true
          return '0.39.1'
        },
        readZipNotarization: () => OK_NOTARIZATION
      })
      assert.equal(read, true)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })
})

describe('the packaged-app check the GPUI mode delegates to', () => {
  it('always asks for a release, notarised, at the version', () => {
    assert.deepEqual(gpuiPackagedAppArgs({ path: '/r/Videorc.app', version: '0.39.1' }), [
      '--app',
      '/r/Videorc.app',
      '--version',
      '0.39.1',
      '--release',
      '--notarized'
    ])
  })

  it('adds the bridge version when given', () => {
    assert.deepEqual(
      gpuiPackagedAppArgs({ path: '/r/Videorc.dmg', version: '0.39.1', bridgeVersion: '0.39.0' }),
      [
        '--app',
        '/r/Videorc.dmg',
        '--version',
        '0.39.1',
        '--release',
        '--notarized',
        '--bridge-version',
        '0.39.0'
      ]
    )
  })
})

describe('the validator command line', () => {
  it('keeps Electron the default, and its paths positional', () => {
    assert.deepEqual(parseValidateArgs(['/a/Videorc.app', '/a/Videorc.dmg']), {
      app: 'electron',
      paths: ['/a/Videorc.app', '/a/Videorc.dmg']
    })
    assert.deepEqual(parseValidateArgs([]), { app: 'electron', paths: [] })
  })

  it('reads the GPUI mode with its version, bridge version, paths and feed folder', () => {
    assert.deepEqual(
      parseValidateArgs([
        '--',
        '--app',
        'gpui',
        '--version',
        '0.39.1',
        '--bridge-version',
        '0.39.0',
        '--feed-dir',
        '/f',
        '/r/Videorc.app',
        '/r/Videorc.dmg'
      ]),
      {
        app: 'gpui',
        version: '0.39.1',
        bridgeVersion: '0.39.0',
        feedDir: '/f',
        paths: ['/r/Videorc.app', '/r/Videorc.dmg']
      }
    )
  })

  it('needs the GPUI release version and something to check', () => {
    assert.throws(() => parseValidateArgs(['--app', 'gpui', '/r/Videorc.app']), /needs --version/)
    assert.throws(
      () => parseValidateArgs(['--app', 'gpui', '--version', '0.39.1']),
      /needs at least one/
    )
  })

  it('refuses GPUI-only flags on the Electron path instead of ignoring them', () => {
    assert.throws(() => parseValidateArgs(['--bridge-version', '0.39.0']), /only with --app gpui/)
    assert.throws(() => parseValidateArgs(['--feed-dir', '/f']), /only with --app gpui/)
    assert.throws(
      () => parseValidateArgs(['--app', 'electron', '--version', '0.39.1']),
      /only with --app gpui/
    )
  })

  it('refuses an unknown app, an unknown flag and a flag with no value', () => {
    assert.throws(() => parseValidateArgs(['--app', 'tauri']), /--app is electron or gpui/)
    assert.throws(() => parseValidateArgs(['--app', 'gpui', '--bogus']), /unknown argument/)
    assert.throws(() => parseValidateArgs(['--app']), /--app needs a value/)
  })
})

describe('release:validate:macos as a command', () => {
  const script = join(import.meta.dirname, '..', 'validate-macos-release-artifact.mjs')
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: 'utf8' })

  it('fails closed on a GPUI flag without --app gpui', () => {
    const result = run('--bridge-version', '0.39.0')
    assert.equal(result.status, 1)
    assert.match(result.stderr, /--bridge-version is only with --app gpui/)
  })

  it('fails closed on --app gpui without the release version', () => {
    const result = run('--app', 'gpui', '/nowhere/Videorc.app')
    assert.equal(result.status, 1)
    assert.match(result.stderr, /needs --version/)
  })
})

describe('the GPUI macOS changelog gate (plan 262 B8)', () => {
  const entry = (version, platforms) => ({ version, platforms, title: version })

  it('takes the entry at the version that lists macos', () => {
    const entries = [entry('0.39.1-alpha.1', ['linux']), entry('0.39.1-beta.1', ['macos'])]
    assert.equal(gpuiMacosChangelogEntry(entries, '0.39.1').entry.version, '0.39.1-beta.1')
    assert.equal(
      gpuiMacosChangelogEntry([entry('0.39.1-beta.1', ['macos', 'linux'])], '0.39.1').entry.version,
      '0.39.1-beta.1'
    )
  })

  it('refuses a Linux-only entry at the same version, naming it', () => {
    const result = gpuiMacosChangelogEntry([entry('0.39.1-alpha.1', ['linux'])], '0.39.1')
    assert.equal(result.entry, null)
    assert.match(
      result.problem,
      /no changelog entry for 0\.39\.1 lists macos \(0\.39\.1-alpha\.1: linux\)/
    )
  })

  it('refuses a missing entry, and does not match another version that shares a prefix', () => {
    const result = gpuiMacosChangelogEntry([entry('0.39.10-beta.1', ['macos'])], '0.39.1')
    assert.equal(result.entry, null)
    assert.match(result.problem, /no changelog entry for 0\.39\.1: write/)
  })
})
