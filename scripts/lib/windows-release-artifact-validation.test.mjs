import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import { WINDOWS_BRIDGE_FLOOR_VERSION } from './gpui-bridge-version.mjs'
import {
  validateWindowsReleaseFacts,
  WINDOWS_BRIDGE_MARKER_RELATIVE_PATH,
  WindowsReleaseValidationError
} from './windows-release-artifact-validation.mjs'

const publisher = 'Videorc Test Publisher'
const sha256 = 'a'.repeat(64)
const sha512 = Buffer.alloc(64, 7).toString('base64')
const manifest = {
  acceptanceRecordUrl: null,
  acceptanceStatus: 'pending',
  architecture: 'x64',
  bundleVersion: '0.10.0',
  channel: 'alpha',
  displayVersion: '0.10.0 alpha 1',
  filename: 'Videorc-0.10.0-win-x64.exe',
  knownIssuesUrl: 'https://www.videorc.com/windows-alpha',
  minimumWindows: 'Windows 11 or later',
  minimumOS: 'Windows 11 or later',
  objectKey: 'releases/windows/0.10.0-alpha.1/Videorc-0.10.0-win-x64.exe',
  platform: 'windows',
  product: 'Videorc',
  publisherName: publisher,
  releaseId: '0.10.0-alpha.1',
  releasedAt: '2026-07-18T00:00:00.000Z',
  releaseNotesUrl: 'https://www.videorc.com/releases/0.10.0-alpha.1',
  sha256,
  signingStatus: 'signed',
  sizeBytes: 172_000_000,
  sourceCommit: 'b'.repeat(40)
}

function facts(overrides = {}) {
  return {
    actualSha256: sha256,
    actualSha512: sha512,
    actualSizeBytes: manifest.sizeBytes,
    appSignature: { publisher, status: 'Valid', timestampPresent: true },
    captureSignature: { publisher, status: 'Valid', timestampPresent: true },
    appUpdateYml:
      'provider: generic\nurl: https://www.videorc.com/api/updates/\npublisherName:\n  - Videorc Test Publisher\n',
    expectedPublisher: publisher,
    expectedSourceCommit: manifest.sourceCommit,
    feedYml: [
      'version: 0.10.0',
      'files:',
      `  - url: ${manifest.filename}`,
      `    sha512: ${sha512}`,
      `    size: ${manifest.sizeBytes}`,
      `path: ${manifest.filename}`,
      `sha512: ${sha512}`,
      "releaseDate: '2026-07-18T00:00:00.000Z'",
      ''
    ].join('\n'),
    files: {
      backend: true,
      blockmap: true,
      ffmpeg: true,
      ffmpegLicense: true,
      ffmpegSource: true,
      ffprobe: true,
      packagedApp: true
    },
    manifest,
    sha256FileText: `${sha256}  ${manifest.filename}\n`,
    signature: { publisher, status: 'Valid', timestampPresent: true },
    ...overrides
  }
}

describe('Windows release artifact validation', () => {
  it('accepts a signed, timestamped, internally consistent release', () => {
    assert.equal(validateWindowsReleaseFacts(facts()).ok, true)
  })

  it('fails exact publisher, timestamp, checksum, feed, and bundled-file mismatches', () => {
    for (const [override, code] of [
      [{ expectedPublisher: 'Unrelated Publisher' }, 'publisher-contract'],
      [{ expectedSourceCommit: 'c'.repeat(40) }, 'source-commit-contract'],
      [
        { signature: { publisher, status: 'NotSigned', timestampPresent: false } },
        'signature-status'
      ],
      [
        { signature: { publisher: 'Other', status: 'Valid', timestampPresent: true } },
        'signature-publisher'
      ],
      [
        { signature: { publisher, status: 'Valid', timestampPresent: false } },
        'signature-timestamp'
      ],
      [
        {
          appSignature: {
            publisher: 'Other Publisher',
            status: 'Valid',
            timestampPresent: true
          }
        },
        'app-signature'
      ],
      [
        { captureSignature: { publisher, status: 'NotSigned', timestampPresent: false } },
        'capture-signature'
      ],
      [{ actualSha256: 'c'.repeat(64) }, 'artifact-sha256'],
      [{ actualSizeBytes: 1 }, 'artifact-size'],
      [{ feedYml: 'version: 0.10.0\npath: stale.exe\n' }, 'update-feed-artifact'],
      [{ actualSha512: Buffer.alloc(64, 8).toString('base64') }, 'update-feed-sha512'],
      [
        {
          feedYml: facts().feedYml.replace(
            `size: ${manifest.sizeBytes}`,
            `size: ${manifest.sizeBytes - 1}`
          )
        },
        'update-feed-size'
      ],
      [
        { appUpdateYml: 'provider: generic\nurl: https://storage.example.test/\n' },
        'baked-update-provider'
      ],
      [
        {
          appUpdateYml:
            'provider: generic\nurl: https://www.videorc.com/api/updates/\npublisherName: Other Publisher\n'
        },
        'baked-update-provider'
      ],
      [{ files: { ...facts().files, ffprobe: false } }, 'file-ffprobe']
    ]) {
      assert.throws(
        () => validateWindowsReleaseFacts(facts(override)),
        (error) => error instanceof WindowsReleaseValidationError && error.code === code
      )
    }
  })

  // Windows gaps B3: the validator floor for the bridge marker.
  describe('the GPUI bridge marker (Windows gaps B3)', () => {
    const refused = (override) =>
      assert.throws(
        () => validateWindowsReleaseFacts(facts(override)),
        (error) =>
          error instanceof WindowsReleaseValidationError &&
          error.code === 'bridge-marker' &&
          error.message.includes('bridge-to-gpui')
      )

    it('checks resources/bridge-to-gpui in the packaged app', () => {
      assert.equal(WINDOWS_BRIDGE_MARKER_RELATIVE_PATH, 'resources/bridge-to-gpui')
      const result = validateWindowsReleaseFacts(facts())
      assert.ok(result.checks.some((check) => check.id === 'bridge-marker'))
    })

    it('refuses a marked build while no Windows floor is set (today)', () => {
      assert.equal(WINDOWS_BRIDGE_FLOOR_VERSION, null)
      assert.equal(validateWindowsReleaseFacts(facts({ bridgeMarkerPresent: false })).ok, true)
      refused({ bridgeMarkerPresent: true })
    })

    it('with a floor: requires the marker at and above it, refuses it below', () => {
      const floor = { bridgeFloorVersion: '0.10.0' }
      // manifest.bundleVersion is 0.10.0: at the floor, a bridge.
      assert.equal(
        validateWindowsReleaseFacts(facts({ ...floor, bridgeMarkerPresent: true })).ok,
        true
      )
      refused({ ...floor, bridgeMarkerPresent: false })
      // A missing fact is not a marker: a bridge version fails closed.
      refused({ ...floor })
      // Below the floor (a pre-switch hotfix) must stay an ordinary build. The
      // feed and file checks read bundleVersion too, so only the marker check
      // is judged here: it runs before the file checks and after the feed ones.
      const below = { bridgeFloorVersion: '0.10.1' }
      assert.equal(
        validateWindowsReleaseFacts(facts({ ...below, bridgeMarkerPresent: false })).ok,
        true
      )
      refused({ ...below, bridgeMarkerPresent: true })
      // Compared per number, not as text: 0.10.0 is above 0.9.0.
      assert.equal(
        validateWindowsReleaseFacts(
          facts({ bridgeFloorVersion: '0.9.0', bridgeMarkerPresent: true })
        ).ok,
        true
      )
    })
  })
})
