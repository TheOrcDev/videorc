import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  GPUI_MACOS_FEED_BASE_URL,
  GPUI_MACOS_FEED_TIMEOUT_MS,
  GPUI_MACOS_FEED_URL,
  GPUI_WINDOWS_FEED_FILE,
  MACOS_BRIDGE_FLOOR_VERSION,
  WINDOWS_BRIDGE_FLOOR_VERSION,
  evaluateWindowsBridgeFeedPreflight,
  GPUI_WINDOWS_FEED_STORAGE_SUFFIX,
  isReleaseStorageHostname,
  storageNotFoundProblem,
  isWindowsBridgeVersion,
  windowsBridgeMarkerProblem,
  windowsDesktopPackageScript,
  bridgeAboveLiveGpuiProblems,
  bridgeHandoffProblems,
  checkBridgeVersionAgainstLiveGpuiFeed,
  comparePlainVersions,
  evaluateMacosBridgeFeedPreflight,
  isAtOrAboveBridgeFloor,
  macosDesktopReleaseScript,
  parseFeedVersion,
  plainVersion
} from './gpui-bridge-version.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const desktopPackage = path.join(root, 'apps/desktop/package.json')

// electron-updater exactly as the bridge build loads it (apps/desktop's copy),
// with the `semver` it compares with. Its version check needs no Electron.
const desktopRequire = createRequire(desktopPackage)
const { AppUpdater } = desktopRequire('electron-updater/out/AppUpdater.js')
const semver = createRequire(desktopRequire.resolve('electron-updater'))('semver')

/** Whether a bridge build at `current` would be offered `latest` from its feed. */
async function electronUpdaterOffers(current, latest) {
  const updater = {
    currentVersion: semver.parse(current),
    allowDowngrade: false,
    isUpdateSupported: () => true,
    isUserWithinRollout: () => true
  }
  return AppUpdater.prototype.isUpdateAvailable.call(updater, { version: latest })
}

describe('the bridge build hands over only to a higher GPUI release (I7)', () => {
  it('refuses a GPUI release with the bridge build’s own version', async () => {
    assert.equal(await electronUpdaterOffers('0.40.0', '0.40.0'), false)
    const problems = bridgeHandoffProblems({ bridgeVersion: '0.40.0', gpuiVersion: '0.40.0' })
    assert.equal(problems.length, 1)
    assert.match(problems[0], /not above the bridge build 0\.40\.0/)
  })

  it('refuses the trap as built: both apps read one version source at one commit', () => {
    // apps/videorc/build.rs compiles in apps/desktop/package.json's version,
    // the bridge build's own; a pair built at one commit never hands over.
    const { version } = JSON.parse(readFileSync(desktopPackage, 'utf8'))
    assert.notDeepEqual(bridgeHandoffProblems({ bridgeVersion: version, gpuiVersion: version }), [])
  })

  it('accepts one patch above, and any higher minor or major', async () => {
    for (const gpuiVersion of ['0.40.1', '0.40.10', '0.41.0', '1.0.0']) {
      assert.deepEqual(bridgeHandoffProblems({ bridgeVersion: '0.40.0', gpuiVersion }), [])
      assert.equal(await electronUpdaterOffers('0.40.0', gpuiVersion), true, gpuiVersion)
    }
  })

  it('refuses a lower GPUI release, compared per number, not as text', async () => {
    for (const [bridgeVersion, gpuiVersion] of [
      ['0.40.0', '0.39.9'],
      ['0.40.10', '0.40.9'],
      ['1.0.0', '0.99.99']
    ]) {
      assert.notDeepEqual(bridgeHandoffProblems({ bridgeVersion, gpuiVersion }), [])
      assert.equal(await electronUpdaterOffers(bridgeVersion, gpuiVersion), false, gpuiVersion)
    }
  })

  it('agrees with electron-updater on every plain pair it accepts or refuses', async () => {
    const versions = ['0.39.9', '0.40.0', '0.40.1', '0.40.9', '0.40.10', '0.41.0', '1.0.0']
    for (const bridgeVersion of versions) {
      for (const gpuiVersion of versions) {
        const accepted = bridgeHandoffProblems({ bridgeVersion, gpuiVersion }).length === 0
        assert.equal(
          accepted,
          await electronUpdaterOffers(bridgeVersion, gpuiVersion),
          `${bridgeVersion} -> ${gpuiVersion}`
        )
      }
    }
  })

  it('never lets build metadata or a prerelease carry the difference', async () => {
    // Build metadata is ignored by the comparison: still "no update".
    assert.equal(await electronUpdaterOffers('0.40.0', '0.40.0+gpui'), false)
    for (const [bridgeVersion, gpuiVersion] of [
      ['0.40.0', '0.40.0+gpui'],
      ['0.40.0', '0.40.1-beta.1'],
      // A prerelease bridge build reads its tag's channel file, not latest-*.yml.
      ['0.40.0-bridge', '0.40.1'],
      ['v0.40.0', '0.40.1'],
      ['0.40', '0.40.1'],
      ['0.040.0', '0.40.1']
    ]) {
      assert.notDeepEqual(bridgeHandoffProblems({ bridgeVersion, gpuiVersion }), [], gpuiVersion)
    }
  })

  it('reads plain versions only', () => {
    assert.deepEqual(plainVersion('0.40.10'), [0, 40, 10])
    assert.equal(plainVersion('0.40.1-beta.1'), null)
    assert.equal(plainVersion(undefined), null)
    assert.equal(comparePlainVersions([0, 40, 10], [0, 40, 9]), 1)
    assert.equal(comparePlainVersions([0, 40, 0], [0, 40, 0]), 0)
  })
})

describe('the bridge build version stays above the live GPUI feed (plan 262 B2)', () => {
  const fakeFeed = (yaml, { ok = true, status = 200, statusText = 'OK' } = {}) => {
    const requested = []
    const fetchImpl = async (url, options) => {
      requested.push({ url, options })
      return { ok, status, statusText, text: async () => yaml }
    }
    return { fetchImpl, requested }
  }

  it('reads latest-mac.yml from the live GPUI feed, refusing 0.38.4 and accepting 0.39.0', async () => {
    assert.equal(GPUI_MACOS_FEED_BASE_URL, 'https://www.videorc.com/api/updates/gpui/')
    assert.equal(GPUI_MACOS_FEED_URL, 'https://www.videorc.com/api/updates/gpui/latest-mac.yml')
    assert.equal(GPUI_MACOS_FEED_TIMEOUT_MS, 15_000)

    const yaml = [
      'version: 0.38.4',
      'files:',
      '  - url: Videorc-0.38.4-mac-arm64.zip',
      '    sha512: abc',
      '    size: 123',
      'path: Videorc-0.38.4-mac-arm64.zip',
      "releaseDate: '2026-12-14T00:00:00.000Z'"
    ].join('\n')

    const equalFeed = fakeFeed(yaml)
    const refused = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.38.4',
      fetchImpl: equalFeed.fetchImpl
    })
    assert.deepEqual(
      equalFeed.requested.map((call) => call.url),
      [GPUI_MACOS_FEED_URL]
    )
    assert.ok(equalFeed.requested[0].options?.signal instanceof AbortSignal)
    assert.equal(refused.ok, false)
    assert.equal(refused.liveGpuiVersion, '0.38.4')
    assert.equal(refused.problems.length, 1)
    assert.match(refused.problems[0], /at or below the live GPUI feed version 0\.38\.4/)

    const lowerFeed = fakeFeed(yaml)
    const lower = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.38.3',
      fetchImpl: lowerFeed.fetchImpl
    })
    assert.equal(lower.ok, false)
    assert.match(lower.problems[0], /at or below the live GPUI feed version 0\.38\.4/)

    const higherFeed = fakeFeed(yaml)
    const accepted = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.39.0',
      fetchImpl: higherFeed.fetchImpl
    })
    assert.deepEqual(
      higherFeed.requested.map((call) => call.url),
      [GPUI_MACOS_FEED_URL]
    )
    assert.equal(accepted.ok, true)
    assert.equal(accepted.liveGpuiVersion, '0.38.4')
    assert.deepEqual(accepted.problems, [])
  })

  it('passes with a note when the GPUI feed returns 404 (owner Q4 feed-off rollback)', async () => {
    const dark = fakeFeed('Not Found', { ok: false, status: 404, statusText: 'Not Found' })
    const result = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.39.0',
      fetchImpl: dark.fetchImpl
    })
    assert.equal(result.ok, true)
    assert.equal(result.feedDark, true)
    assert.equal(result.liveGpuiVersion, null)
    assert.deepEqual(result.problems, [])
    assert.match(result.note, /HTTP 404/)
    assert.match(result.note, /0\.39\.0/)

    const badBridge = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.39.0-beta.1',
      fetchImpl: fakeFeed('Not Found', { ok: false, status: 404, statusText: 'Not Found' })
        .fetchImpl
    })
    assert.equal(badBridge.ok, false)
    assert.match(badBridge.problems[0], /not a plain x\.y\.z/)
  })

  it('fails closed on 5xx, network errors, timeouts, missing version, or non-plain versions', async () => {
    for (const [status, statusText] of [
      [500, 'Internal Server Error'],
      [503, 'Service Unavailable']
    ]) {
      const httpErr = await checkBridgeVersionAgainstLiveGpuiFeed({
        bridgeVersion: '0.39.0',
        fetchImpl: fakeFeed('', { ok: false, status, statusText }).fetchImpl
      })
      assert.equal(httpErr.ok, false)
      assert.match(httpErr.problems[0], new RegExp(`HTTP ${status}`))
    }

    const netErr = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.39.0',
      fetchImpl: async () => {
        throw new Error('ECONNREFUSED')
      }
    })
    assert.equal(netErr.ok, false)
    assert.match(netErr.problems[0], /ECONNREFUSED/)

    // AbortSignal.timeout is wired to the fetch call and aborts a stalled request.
    const timedOut = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.39.0',
      timeoutMs: 15,
      fetchImpl: (_url, { signal }) =>
        new Promise((_resolve, reject) => {
          signal.addEventListener('abort', () => reject(signal.reason), { once: true })
        })
    })
    assert.equal(timedOut.ok, false)
    assert.match(timedOut.problems[0], /could not read/i)

    const emptyYaml = await checkBridgeVersionAgainstLiveGpuiFeed({
      bridgeVersion: '0.39.0',
      fetchImpl: fakeFeed('files:\n  - url: x.zip\n').fetchImpl
    })
    assert.equal(emptyYaml.ok, false)
    assert.match(emptyYaml.problems[0], /top-level version field/)

    assert.equal(parseFeedVersion("version: '0.38.4'\n"), '0.38.4')
    assert.equal(parseFeedVersion('version: "0.38.4" # beta 5\r\n'), '0.38.4')
    assert.equal(parseFeedVersion('  version: 0.38.4\n'), null)
    assert.equal(
      bridgeAboveLiveGpuiProblems({ bridgeVersion: '0.39.0-beta.1', liveGpuiVersion: '0.38.4' })
        .length,
      1
    )
  })

  it('skips the GPUI feed preflight below 0.39.0 without touching the network, and runs it from 0.39.0 on', async () => {
    let calls = 0
    const neverCalled = async () => {
      calls += 1
      throw new Error('must not be called below bridge floor')
    }
    for (const preBridge of ['0.38.4', '0.38.5']) {
      const skipped = await evaluateMacosBridgeFeedPreflight({
        version: preBridge,
        fetchImpl: neverCalled
      })
      assert.equal(skipped.ok, true)
      assert.equal(skipped.skipped, true)
      assert.equal(calls, 0)
    }

    const live = fakeFeed('version: 0.38.4\n')
    const checked = await evaluateMacosBridgeFeedPreflight({
      version: '0.39.0',
      fetchImpl: live.fetchImpl
    })
    assert.equal(checked.ok, true)
    assert.equal(live.requested.length, 1)
  })

  it('picks dist:release below 0.39.0 and dist:release:bridge from 0.39.0 on (plan 262 B3)', () => {
    assert.equal(MACOS_BRIDGE_FLOOR_VERSION, '0.39.0')
    for (const below of ['0.38.0', '0.38.4', '0.38.5', '0.38.99', '', null, 'not-a-version']) {
      assert.equal(isAtOrAboveBridgeFloor(below), false, String(below))
      assert.equal(macosDesktopReleaseScript(below), 'dist:release', String(below))
    }
    for (const atOrAbove of ['0.39.0', '0.39.0-beta.1', '0.39.1', '0.40.0', '1.0.0']) {
      assert.equal(isAtOrAboveBridgeFloor(atOrAbove), true, atOrAbove)
      assert.equal(macosDesktopReleaseScript(atOrAbove), 'dist:release:bridge', atOrAbove)
    }
  })
})

/** What release storage answers for a missing feed file (2026-12-17, the GPUI Windows feed). */
const STORAGE_404 =
  '<?xml version="1.0" encoding="UTF-8"?>\n<Error><Code>NoSuchKey</Code>' +
  '<Message>The specified key does not exist.</Message>' +
  '<Resource>/releases/updates/gpui/windows/latest.yml</Resource></Error>'
/** The host the route's redirect lands on (a Neon branch endpoint, the shape measured 2026-12-17). */
const STORAGE_HOST = 'br-fixture-dust-a1b2c3d4.storage.c-6.eu-central-1.aws.neon.tech'
/** A 404 as fetch hands it back after following the route's redirect to storage. */
const storage404 = (body = STORAGE_404, overrides = {}) => ({
  ok: false,
  status: 404,
  redirected: true,
  url: `https://${STORAGE_HOST}/releases/updates/gpui/windows/latest.yml?X-Amz-Signature=fixture`,
  text: async () => body,
  ...overrides
})

describe('the Windows bridge build (Windows gaps B2, B3)', () => {
  const neverCalled = async () => {
    throw new Error('the GPUI feed must not be read')
  }

  it('has no Windows floor until the owner sets one: no release is a bridge', async () => {
    assert.equal(WINDOWS_BRIDGE_FLOOR_VERSION, null)
    const desktopVersion = JSON.parse(readFileSync(desktopPackage, 'utf8')).version
    for (const version of [desktopVersion, '0.39.3', '0.40.0', '1.0.0', '99.0.0']) {
      assert.equal(isWindowsBridgeVersion(version), false, version)
      assert.equal(windowsDesktopPackageScript(version), 'package:windows:unsigned', version)
      const skipped = await evaluateWindowsBridgeFeedPreflight({ version, fetchImpl: neverCalled })
      assert.equal(skipped.ok, true)
      assert.equal(skipped.skipped, true)
      assert.match(skipped.note, /no Windows bridge floor is set/)
    }
  })

  it('with a floor: picks the bridge package at and above it, the ordinary one below', () => {
    const floor = '0.41.0'
    for (const below of ['0.40.9', '0.40.99', '0.4.100', '', null, 'not-a-version']) {
      assert.equal(windowsDesktopPackageScript(below, floor), 'package:windows:unsigned')
    }
    for (const atOrAbove of ['0.41.0', '0.41.0-beta.1', '0.41.1', '0.42.0', '1.0.0']) {
      assert.equal(
        windowsDesktopPackageScript(atOrAbove, floor),
        'package:windows:unsigned:bridge',
        atOrAbove
      )
    }
  })

  it('reads latest.yml from the GPUI feed, and needs the bridge strictly above it', async () => {
    assert.equal(GPUI_WINDOWS_FEED_FILE, 'latest.yml')
    const requested = []
    const feedAt = (yaml) => async (url) => {
      requested.push(url)
      return { ok: true, status: 200, statusText: 'OK', text: async () => yaml }
    }
    const refused = await evaluateWindowsBridgeFeedPreflight({
      version: '0.41.0',
      floorVersion: '0.41.0',
      fetchImpl: feedAt('version: 0.41.0\npath: Videorc-0.41.0-win-x64.exe\n')
    })
    assert.equal(refused.ok, false)
    assert.equal(refused.url, 'https://www.videorc.com/api/updates/gpui/latest.yml')
    assert.match(refused.problems.join(' '), /at or below the live GPUI feed version 0\.41\.0/)
    const accepted = await evaluateWindowsBridgeFeedPreflight({
      version: '0.41.0',
      floorVersion: '0.41.0',
      fetchImpl: feedAt('version: 0.40.2\n')
    })
    assert.equal(accepted.ok, true)
    assert.equal(accepted.liveGpuiVersion, '0.40.2')
    assert.deepEqual(requested, [
      'https://www.videorc.com/api/updates/gpui/latest.yml',
      'https://www.videorc.com/api/updates/gpui/latest.yml'
    ])
    // A dark Windows feed (storage's NoSuchKey behind the route's redirect)
    // lets the bridge ship, as on macOS (Q4).
    const dark = await evaluateWindowsBridgeFeedPreflight({
      version: '0.41.0',
      floorVersion: '0.41.0',
      fetchImpl: async () => storage404()
    })
    assert.equal(dark.ok, true)
    assert.equal(dark.feedDark, true)
    // Below the floor: never read.
    const below = await evaluateWindowsBridgeFeedPreflight({
      version: '0.40.9',
      floorVersion: '0.41.0',
      fetchImpl: neverCalled
    })
    assert.equal(below.skipped, true)
  })

  it('names the wrong marker state for the validator', () => {
    assert.equal(windowsBridgeMarkerProblem({ version: '0.39.3', markerPresent: false }), null)
    assert.match(
      windowsBridgeMarkerProblem({ version: '0.39.3', markerPresent: true }),
      /no Windows bridge floor is set/
    )
    const floor = '0.41.0'
    assert.equal(
      windowsBridgeMarkerProblem({ version: '0.41.0', markerPresent: true, floorVersion: floor }),
      null
    )
    assert.match(
      windowsBridgeMarkerProblem({ version: '0.41.0', markerPresent: false, floorVersion: floor }),
      /missing resources\\bridge-to-gpui.*package:windows:unsigned:bridge/
    )
    assert.match(
      windowsBridgeMarkerProblem({ version: '0.40.5', markerPresent: true, floorVersion: floor }),
      /below 0\.41\.0/
    )
    assert.match(
      windowsBridgeMarkerProblem({ version: 'x', markerPresent: false, floorVersion: floor }),
      /could not read/
    )
  })

  it('fails closed on a 404 that is not storage saying the Windows feed key is missing', async () => {
    const preflight = (response) =>
      evaluateWindowsBridgeFeedPreflight({
        version: '0.41.0',
        floorVersion: '0.41.0',
        fetchImpl: async () => response
      })
    const refused = async (response, pattern) => {
      const result = await preflight(response)
      assert.equal(result.ok, false)
      assert.equal(result.feedDark, undefined)
      assert.match(result.problems.join(' '), pattern)
      // The signed query of the storage address is never repeated.
      assert.doesNotMatch(result.problems.join(' '), /X-Amz-Signature/)
    }
    // The website's own 404 (no redirect), whatever the body says.
    for (const body of [
      '',
      '<!DOCTYPE html><title>404: This page could not be found.</title>',
      STORAGE_404
    ]) {
      await refused(
        {
          ok: false,
          status: 404,
          redirected: false,
          url: GPUI_MACOS_FEED_BASE_URL + 'latest.yml',
          text: async () => body
        },
        /no redirect to release storage/
      )
    }
    // A NoSuchKey that was not redirected at all (redirected missing).
    await refused({ ok: false, status: 404, text: async () => STORAGE_404 }, /no redirect/)
    // Redirected, but to a host that is not release storage, or not over https.
    await refused(
      storage404(STORAGE_404, {
        url: 'https://example.com/releases/updates/gpui/windows/latest.yml'
      }),
      /example\.com, not a release storage host/
    )
    await refused(
      storage404(STORAGE_404, { url: `http://${STORAGE_HOST}/x` }),
      /not a release storage host/
    )
    await refused(
      storage404(STORAGE_404, { url: `https://${STORAGE_HOST}.evil.example/x` }),
      /not a release storage host/
    )
    // Storage, but another error or another key: a route pointed at the wrong file.
    await refused(storage404('<Error><Code>AccessDenied</Code></Error>'), /without NoSuchKey/)
    await refused(
      storage404(
        STORAGE_404.replace('/updates/gpui/windows/latest.yml', '/updates/gpui/latest.yml')
      ),
      /NoSuchKey for \/releases\/updates\/gpui\/latest\.yml, not a key ending in/
    )
    await refused(
      storage404(
        STORAGE_404.replace(
          '/updates/gpui/windows/latest.yml',
          '/updates/gpui/windows/latest-mac.yml'
        )
      ),
      /the route may point at the wrong file/
    )
    await refused(storage404('<Error><Code>NoSuchKey</Code></Error>'), /no named key/)
    // The one dark answer: redirected to storage, NoSuchKey for the Windows feed key.
    assert.equal(
      storageNotFoundProblem({
        response: storage404(),
        body: STORAGE_404,
        resourceSuffix: GPUI_WINDOWS_FEED_STORAGE_SUFFIX
      }),
      null
    )
    assert.equal((await preflight(storage404())).feedDark, true)
    for (const host of [
      STORAGE_HOST,
      'acct123.r2.cloudflarestorage.com',
      'videorc.fsn1.your-objectstorage.com'
    ]) {
      assert.equal(isReleaseStorageHostname(host), true, host)
    }
    for (const host of [
      'www.videorc.com',
      'x.aws.neon.tech.evil.com',
      'r2.cloudflarestorage.com.evil',
      ''
    ]) {
      assert.equal(isReleaseStorageHostname(host), false, host)
    }
    // The macOS check keeps its rule: any 404 is a dark feed there.
    const mac = await evaluateMacosBridgeFeedPreflight({
      version: '0.39.0',
      fetchImpl: async () => ({ ok: false, status: 404, text: async () => '' })
    })
    assert.equal(mac.ok, true)
    assert.equal(mac.feedDark, true)
  })
})
