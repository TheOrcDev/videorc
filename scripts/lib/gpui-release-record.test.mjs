import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import {
  GPUI_RECORD_FILE,
  buildGpuiMacosReleaseRecord,
  gpuiRecordProblems,
  parseRecordArgs
} from './gpui-release-record.mjs'

const BRIDGE_COMMIT = 'a'.repeat(40)
const GPUI_COMMIT = 'b'.repeat(40)

const input = (over = {}) => ({
  version: '0.39.1',
  bridgeVersion: '0.39.0',
  bridgeCommit: BRIDGE_COMMIT,
  gpuiCommit: GPUI_COMMIT,
  teamId: 'C2PA37RB58',
  feed: {
    version: '0.39.1',
    arch: 'arm64',
    releaseDate: '2026-12-07T10:00:00.000Z',
    file: { name: 'Videorc-0.39.1-mac-arm64.zip', size: 123, sha512: 'S'.repeat(86) + '==' }
  },
  feedSha256: 'f'.repeat(64),
  dmg: { filename: 'Videorc-0.39.1-mac-arm64.dmg', sha256: 'd'.repeat(64), sizeBytes: 456 },
  validatedAt: '2026-12-07T10:05:00.000Z',
  ...over
})

describe('the GPUI release record', () => {
  it('records the release, both source commits, the files and what was checked', () => {
    const record = buildGpuiMacosReleaseRecord(input())
    assert.deepEqual(record, {
      schema: 1,
      product: 'Videorc',
      app: 'gpui',
      platform: 'macos',
      architecture: 'arm64',
      version: '0.39.1',
      bridge: { version: '0.39.0', sourceCommit: BRIDGE_COMMIT },
      gpui: { version: '0.39.1', sourceCommit: GPUI_COMMIT },
      signing: { teamId: 'C2PA37RB58', notarized: true, stapled: true },
      dmg: { filename: 'Videorc-0.39.1-mac-arm64.dmg', sha256: 'd'.repeat(64), sizeBytes: 456 },
      update: {
        prefix: 'updates/gpui/macos',
        feedFile: 'latest-mac.yml',
        feedSha256: 'f'.repeat(64),
        zip: 'Videorc-0.39.1-mac-arm64.zip',
        zipSize: 123,
        zipSha512: 'S'.repeat(86) + '==',
        releaseDate: '2026-12-07T10:00:00.000Z'
      },
      validatedAt: '2026-12-07T10:05:00.000Z'
    })
    assert.deepEqual(gpuiRecordProblems(record), [])
  })

  it("is never named like Electron's release manifest", () => {
    assert.equal(GPUI_RECORD_FILE, 'gpui-release.json')
  })

  it('leaves the bridge out when no bridge version was validated', () => {
    const record = buildGpuiMacosReleaseRecord(
      input({ bridgeVersion: undefined, bridgeCommit: undefined })
    )
    assert.equal('bridge' in record, false)
    assert.deepEqual(gpuiRecordProblems(record), [])
  })

  it('refuses a bridge version with no bridge commit, and the other way round', () => {
    assert.throws(
      () => buildGpuiMacosReleaseRecord(input({ bridgeCommit: undefined })),
      /bridge commit/
    )
    assert.throws(
      () => buildGpuiMacosReleaseRecord(input({ bridgeVersion: undefined })),
      /bridge version/
    )
  })

  it('refuses a commit that is not a full sha, and one commit for both builds', () => {
    assert.throws(
      () => buildGpuiMacosReleaseRecord(input({ gpuiCommit: 'abc123' })),
      /GPUI commit .* 40-character/
    )
    assert.throws(
      () => buildGpuiMacosReleaseRecord(input({ gpuiCommit: BRIDGE_COMMIT })),
      /two source commits/
    )
  })

  it('refuses a GPUI release at or below the bridge build', () => {
    assert.throws(
      () =>
        buildGpuiMacosReleaseRecord(
          input({ version: '0.39.0', feed: { ...input().feed, version: '0.39.0' } })
        ),
      /not above the bridge build 0\.39\.0/
    )
  })

  it('refuses a feed or DMG that is not this release', () => {
    assert.throws(
      () => buildGpuiMacosReleaseRecord(input({ feed: { ...input().feed, version: '0.39.2' } })),
      /feed is 0\.39\.2/
    )
    assert.throws(
      () =>
        buildGpuiMacosReleaseRecord(
          input({ dmg: { ...input().dmg, filename: 'Videorc-0.39.0-mac-arm64.dmg' } })
        ),
      /the DMG Videorc-0\.39\.0-mac-arm64\.dmg is not Videorc-0\.39\.1/
    )
  })

  it('notices a record edited into something inconsistent', () => {
    const record = buildGpuiMacosReleaseRecord(input())
    record.version = '0.39.0'
    assert.match(gpuiRecordProblems(record).join('\n'), /not above the bridge build/)
    const noTeam = buildGpuiMacosReleaseRecord(input())
    noTeam.signing.teamId = ''
    assert.match(gpuiRecordProblems(noTeam).join('\n'), /team/)
  })
})

describe('the record command line', () => {
  const base = [
    '--app',
    '/r/Videorc.app',
    '--dmg',
    '/r/Videorc.dmg',
    '--feed-dir',
    '/f',
    '--version',
    '0.39.1'
  ]

  it('reads the paths, the release version and the bridge build', () => {
    assert.deepEqual(
      parseRecordArgs([
        '--',
        ...base,
        '--bridge-version',
        '0.39.0',
        '--bridge-commit',
        BRIDGE_COMMIT,
        '--gpui-commit',
        GPUI_COMMIT,
        '--out',
        '/o',
        '--force'
      ]),
      {
        app: '/r/Videorc.app',
        dmg: '/r/Videorc.dmg',
        feedDir: '/f',
        version: '0.39.1',
        bridgeVersion: '0.39.0',
        bridgeCommit: BRIDGE_COMMIT,
        gpuiCommit: GPUI_COMMIT,
        out: '/o',
        force: true
      }
    )
  })

  it('needs the app, the DMG, the feed folder and the version', () => {
    for (const flag of ['--app', '--dmg', '--feed-dir', '--version']) {
      const argv = []
      for (let index = 0; index < base.length; index += 2) {
        if (base[index] !== flag) argv.push(base[index], base[index + 1])
      }
      assert.throws(() => parseRecordArgs(argv), new RegExp(`needs ${flag}`))
    }
  })

  it('wants the bridge commit with the bridge version', () => {
    assert.throws(() => parseRecordArgs([...base, '--bridge-version', '0.39.0']), /--bridge-commit/)
  })

  it('refuses an unknown flag', () => {
    assert.throws(() => parseRecordArgs([...base, '--upload']), /unknown argument/)
  })
})
