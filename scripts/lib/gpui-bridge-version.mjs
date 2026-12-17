// Plan 260 S5.5 (review 2026-11-28, I7): the bridge build hands an install over
// only to a GPUI release with a HIGHER version.
//
// The bridge build is Electron reading the GPUI feed (`updater-bridge.ts`), and
// electron-updater offers only a strictly newer version: an equal one is "no
// update" (`AppUpdater.isUpdateAvailable`, `semver.eq` then `semver.gt`). The
// GPUI app takes its version from the same source as the bridge build
// (`apps/desktop/package.json`, `apps/videorc/build.rs`), so a bridge build and
// a GPUI app built at one commit can never hand over.
//
// The rule: the GPUI release on the GPUI feed is a plain `x.y.z` at least one
// patch above the bridge build's own plain `x.y.z`. In practice the bridge
// release is cut at V, and the GPUI app the GPUI feed serves is the next
// version bump (V + one patch or more), with its own changelog entry. The
// version is never computed inside an app: both still read the release's one
// version source, and the changelog and release notes stay keyed by it.
//
// Plain versions only: a prerelease tag on the bridge build switches
// electron-updater to that tag's channel file, and build metadata is ignored by
// the comparison, so neither may carry the difference.

import { isNeonStorageHostname } from './release-upload-s3.mjs'

const PLAIN = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/

/** Plan 262 B2: the live macOS GPUI update feed the Electron bridge checks. */
export const GPUI_MACOS_FEED_BASE_URL = 'https://www.videorc.com/api/updates/gpui/'
export const GPUI_MACOS_FEED_FILE = 'latest-mac.yml'
export const GPUI_MACOS_FEED_URL = `${GPUI_MACOS_FEED_BASE_URL}${GPUI_MACOS_FEED_FILE}`
export const GPUI_MACOS_FEED_TIMEOUT_MS = 15_000

/** Plan 262 B3: every macOS Electron release from this version on is a bridge build. */
export const MACOS_BRIDGE_FLOOR_VERSION = '0.39.0'

/**
 * The bridge marker's file name, the same as `BRIDGE_MARKER_FILE` in
 * `apps/desktop/src/main/updater-bridge.ts` (its test pins the two together).
 * Scripts that check or clean up the marker import it from here, so the name
 * is spelled in as few places as the packaging guard allows.
 */
export const BRIDGE_MARKER_FILE_NAME = 'bridge-to-gpui'

/**
 * Windows gaps B2/B3: the first Windows Electron release that is a bridge
 * build. `null` until the owner picks it (plan 262 D18 keeps Windows on
 * Electron for now): while it is `null`, no Windows release is a bridge, the
 * release validator refuses a marked one, and the GPUI Windows feed is never
 * read by a release preflight. Setting it is the owner's switch decision.
 */
export const WINDOWS_BRIDGE_FLOOR_VERSION = null

/** Windows gaps B2: the GPUI Windows feed file the Windows bridge build reads. */
export const GPUI_WINDOWS_FEED_FILE = 'latest.yml'

/**
 * Windows gaps B2: the end of the storage key the web route redirects
 * `/api/updates/gpui/latest.yml` to (`<bucket>/updates/gpui/windows/latest.yml`,
 * measured 2026-12-17). Only storage saying THIS key is missing is a dark feed.
 */
export const GPUI_WINDOWS_FEED_STORAGE_SUFFIX = '/updates/gpui/windows/latest.yml'

/** `[major, minor, patch]` for a plain `x.y.z`, else `null`. */
export function plainVersion(version) {
  const match = PLAIN.exec(typeof version === 'string' ? version : '')
  return match ? match.slice(1, 4).map(Number) : null
}

/** -1, 0 or 1, numerically per part (so 0.40.10 is above 0.40.9). */
export function comparePlainVersions(left, right) {
  for (let index = 0; index < 3; index += 1) {
    if (left[index] !== right[index]) return left[index] < right[index] ? -1 : 1
  }
  return 0
}

/**
 * True when `version` is at or above `MACOS_BRIDGE_FLOOR_VERSION` (`0.39.0`).
 * Compares the leading `x.y.z` tuple so a prerelease tag like `0.39.0-beta.1`
 * cannot slip below the `0.39.0` floor.
 */
export function isAtOrAboveBridgeFloor(version, floorVersion = MACOS_BRIDGE_FLOOR_VERSION) {
  const text = typeof version === 'string' ? version.trim() : ''
  const core = plainVersion(text.split(/[-+]/, 1)[0])
  const floor = plainVersion(floorVersion)
  return core !== null && floor !== null && comparePlainVersions(core, floor) >= 0
}

/**
 * Plan 262 B3: the `@videorc/desktop` release script for a macOS Electron
 * version: `dist:release:bridge` at or above `0.39.0`, plain `dist:release`
 * below it so a pre-switch hotfix (e.g. `0.38.5`) never ships as a bridge.
 */
export function macosDesktopReleaseScript(version) {
  return isAtOrAboveBridgeFloor(version) ? 'dist:release:bridge' : 'dist:release'
}

/**
 * Windows gaps B3: whether a Windows Electron release at `version` is a bridge
 * build. Never while the floor is `null` (not decided).
 */
export function isWindowsBridgeVersion(version, floorVersion = WINDOWS_BRIDGE_FLOOR_VERSION) {
  return floorVersion !== null && isAtOrAboveBridgeFloor(version, floorVersion)
}

/**
 * Windows gaps B3: the `@videorc/desktop` script that makes the unsigned
 * Windows package the protected job signs. At or above the Windows floor it is
 * `package:windows:unsigned:bridge` (the marker in `resources\`, sealed by the
 * installer's signature and the signed staging manifest); below it, and while
 * no floor is set, the ordinary `package:windows:unsigned`.
 */
export function windowsDesktopPackageScript(version, floorVersion = WINDOWS_BRIDGE_FLOOR_VERSION) {
  return isWindowsBridgeVersion(version, floorVersion)
    ? 'package:windows:unsigned:bridge'
    : 'package:windows:unsigned'
}

/**
 * Windows gaps B3: why a Windows Electron package at `version` has the wrong
 * marker state, or `null`. A bridge version must carry the marker; any other
 * (and every version while no floor is set) must not.
 */
export function windowsBridgeMarkerProblem({
  version,
  markerPresent,
  floorVersion = WINDOWS_BRIDGE_FLOOR_VERSION
}) {
  if (!plainVersion(String(version ?? '').split(/[-+]/, 1)[0])) {
    return `could not read the Windows Electron version (${JSON.stringify(version)})`
  }
  const bridge = isWindowsBridgeVersion(version, floorVersion)
  if (bridge && !markerPresent) {
    return (
      `missing resources\\${BRIDGE_MARKER_FILE_NAME}: Windows Electron builds at or above ` +
      `${floorVersion} (got ${version}) must be bridge builds ` +
      '(pnpm --filter @videorc/desktop package:windows:unsigned:bridge)'
    )
  }
  if (!bridge && markerPresent) {
    return floorVersion === null
      ? `unexpected resources\\${BRIDGE_MARKER_FILE_NAME}: no Windows bridge floor is set, so no ` +
          `Windows Electron build (got ${version}) may carry the GPUI bridge marker`
      : `unexpected resources\\${BRIDGE_MARKER_FILE_NAME}: Windows Electron builds below ` +
          `${floorVersion} (got ${version}) must not carry the GPUI bridge marker`
  }
  return null
}

/**
 * A release storage origin, as `release-upload-s3.mjs` knows them: a Neon
 * branch endpoint (the target origin), a Cloudflare R2 account host, or a
 * Hetzner object storage host. Anchored, so a lookalike never matches.
 */
export function isReleaseStorageHostname(hostname) {
  const host = typeof hostname === 'string' ? hostname.toLowerCase() : ''
  return (
    isNeonStorageHostname(host) ||
    /^[a-z0-9-]+\.r2\.cloudflarestorage\.com$/.test(host) ||
    /^[a-z0-9-]+(?:\.[a-z0-9-]+)*\.your-objectstorage\.com$/.test(host)
  )
}

/**
 * Why a 404 is not release storage saying the feed file itself is missing, or
 * null when it is (Windows gaps B2). All of these must hold: the web route
 * redirected (`response.redirected`), the request ended on a release storage
 * host over https (`response.url`), the body is S3's `NoSuchKey`, and its
 * `<Resource>` names the key ending in `resourceSuffix`. Anything else (a 404
 * page from the website, a route pointed at the wrong key) is not a dark feed.
 * Only the host of the final address is ever named: its query is a signature.
 */
export function storageNotFoundProblem({ response, body, resourceSuffix }) {
  if (response?.redirected !== true) {
    return 'the website answered the 404 itself (no redirect to release storage): the feed route may be gone'
  }
  let finalUrl = null
  try {
    finalUrl = new URL(String(response.url ?? ''))
  } catch {
    finalUrl = null
  }
  if (!finalUrl || finalUrl.protocol !== 'https:' || !isReleaseStorageHostname(finalUrl.hostname)) {
    return `the 404 came from ${finalUrl ? finalUrl.hostname || 'an unknown host' : 'an unreadable address'}, not a release storage host`
  }
  const text = String(body ?? '')
  if (!/<Code>\s*NoSuchKey\s*<\/Code>/.test(text)) {
    return `${finalUrl.hostname} answered 404 without NoSuchKey`
  }
  const resource = /<Resource>\s*([^<]*?)\s*<\/Resource>/.exec(text)?.[1]?.split('?')[0] ?? null
  if (!resource || !resource.endsWith(resourceSuffix)) {
    return (
      `storage said NoSuchKey for ${resource ?? 'no named key'}, not a key ending in ${resourceSuffix}: ` +
      'the route may point at the wrong file'
    )
  }
  return null
}

/** Extracts the top-level `version:` scalar from an electron-builder `latest-mac.yml`. */
export function parseFeedVersion(yamlText) {
  const match = /^version:\s*(['"]?)([^'"#\r\n]+?)\1\s*(?:#.*)?$/m.exec(String(yamlText ?? ''))
  return match ? match[2].trim() : null
}

/**
 * Plan 262 B2: why a macOS Electron bridge build at `bridgeVersion` cannot
 * ship while the live GPUI feed serves `liveGpuiVersion`. Empty when safe
 * (`bridgeVersion > liveGpuiVersion`, both plain `x.y.z`).
 *
 * @param {{ bridgeVersion: string, liveGpuiVersion: string }} versions
 * @returns {string[]}
 */
export function bridgeAboveLiveGpuiProblems({ bridgeVersion, liveGpuiVersion }) {
  const bridge = plainVersion(bridgeVersion)
  const live = plainVersion(liveGpuiVersion)
  const problems = []
  if (!bridge) {
    problems.push(
      `the bridge build's version ${JSON.stringify(bridgeVersion)} is not a plain x.y.z`
    )
  }
  if (!live) {
    problems.push(
      `the live GPUI feed's version ${JSON.stringify(liveGpuiVersion)} is not a plain x.y.z`
    )
  }
  if (bridge && live && comparePlainVersions(bridge, live) <= 0) {
    problems.push(
      `the bridge build ${bridgeVersion} is at or below the live GPUI feed version ${liveGpuiVersion}: ` +
        'publish the bridge strictly above the live GPUI feed so Electron bridges stay on Electron ' +
        'until the switch GPUI release is published (plan 262).'
    )
  }
  return problems
}

/**
 * Plan 262 B2: reads `latest-mac.yml` from the live GPUI update feed and
 * refuses a bridge version at or below it. A 404 means the feed is dark (owner
 * Q4 rollback) and passes with a note so an Electron fix can still ship;
 * transport errors, timeouts, 5xx/other non-2xx responses, and unreadable YAML
 * fail closed. `fetchImpl` is injectable for tests. `feedFile` is
 * `latest-mac.yml` for the macOS bridge and `latest.yml` for the Windows one
 * (Windows gaps B2): the same feed folder serves both.
 *
 * `darkStorageSuffix` (the Windows check): a 404 counts as a dark feed only
 * when release storage, reached through the route's redirect, says that very
 * key is missing (`storageNotFoundProblem`). A 404 from the website itself or
 * for another key fails closed, so neither can pass as "nothing published".
 * The macOS check keeps its rule (any 404 is dark).
 */
export async function checkBridgeVersionAgainstLiveGpuiFeed({
  bridgeVersion,
  feedBaseUrl = GPUI_MACOS_FEED_BASE_URL,
  feedFile = GPUI_MACOS_FEED_FILE,
  darkStorageSuffix = null,
  fetchImpl = globalThis.fetch,
  timeoutMs = GPUI_MACOS_FEED_TIMEOUT_MS
}) {
  const normalizedBase = feedBaseUrl.endsWith('/') ? feedBaseUrl : `${feedBaseUrl}/`
  const url = new URL(feedFile, normalizedBase).toString()
  if (typeof fetchImpl !== 'function') {
    return {
      ok: false,
      url,
      bridgeVersion,
      liveGpuiVersion: null,
      problems: ['no fetch implementation available to read the live GPUI feed']
    }
  }
  let response
  try {
    response = await fetchImpl(url, {
      headers: { accept: 'text/yaml, text/plain, */*' },
      signal: AbortSignal.timeout(timeoutMs)
    })
  } catch (error) {
    return {
      ok: false,
      url,
      bridgeVersion,
      liveGpuiVersion: null,
      problems: [`could not read ${url}: ${error instanceof Error ? error.message : String(error)}`]
    }
  }
  if (response?.status === 404 && darkStorageSuffix !== null) {
    const body = typeof response.text === 'function' ? await response.text().catch(() => '') : ''
    const problem = storageNotFoundProblem({ response, body, resourceSuffix: darkStorageSuffix })
    if (problem) {
      return {
        ok: false,
        url,
        bridgeVersion,
        liveGpuiVersion: null,
        problems: [`${url} answered HTTP 404, but not as a dark feed: ${problem}`]
      }
    }
  }
  if (response?.status === 404) {
    const problems = plainVersion(bridgeVersion)
      ? []
      : [`the bridge build's version ${JSON.stringify(bridgeVersion)} is not a plain x.y.z`]
    return {
      ok: problems.length === 0,
      url,
      bridgeVersion,
      liveGpuiVersion: null,
      feedDark: true,
      note: `no live GPUI version at ${url} (HTTP 404): allowing bridge version ${bridgeVersion}`,
      problems
    }
  }
  if (!response?.ok) {
    return {
      ok: false,
      url,
      bridgeVersion,
      liveGpuiVersion: null,
      problems: [
        `could not read ${url}: HTTP ${response?.status ?? 'unknown'}${response?.statusText ? ` ${response.statusText}` : ''}`
      ]
    }
  }
  const body = await response.text()
  const liveGpuiVersion = parseFeedVersion(body)
  if (!liveGpuiVersion) {
    return {
      ok: false,
      url,
      bridgeVersion,
      liveGpuiVersion: null,
      problems: [`${url} did not contain a top-level version field`]
    }
  }
  const problems = bridgeAboveLiveGpuiProblems({ bridgeVersion, liveGpuiVersion })
  return {
    ok: problems.length === 0,
    url,
    bridgeVersion,
    liveGpuiVersion,
    problems
  }
}

/**
 * Plan 262 B2: checks `version` against the live GPUI feed only at or above
 * `MACOS_BRIDGE_FLOOR_VERSION` (`0.39.0`). Plain pre-0.39.0 Electron releases
 * skip the GPUI feed check without touching the network.
 */
export async function evaluateMacosBridgeFeedPreflight({
  version,
  feedBaseUrl = GPUI_MACOS_FEED_BASE_URL,
  fetchImpl = globalThis.fetch,
  timeoutMs = GPUI_MACOS_FEED_TIMEOUT_MS
}) {
  if (!isAtOrAboveBridgeFloor(version)) {
    return {
      ok: true,
      skipped: true,
      bridgeVersion: version,
      liveGpuiVersion: null,
      note: `skipped below bridge floor ${MACOS_BRIDGE_FLOOR_VERSION} (version ${version})`,
      problems: []
    }
  }
  return checkBridgeVersionAgainstLiveGpuiFeed({
    bridgeVersion: version,
    feedBaseUrl,
    fetchImpl,
    timeoutMs
  })
}

/**
 * Windows gaps B2: the same rule for a Windows bridge release, against the
 * GPUI feed's `latest.yml`. Skipped without touching the network below the
 * Windows floor and while no floor is set, so today's Windows releases never
 * read the GPUI feed.
 */
export async function evaluateWindowsBridgeFeedPreflight({
  version,
  floorVersion = WINDOWS_BRIDGE_FLOOR_VERSION,
  feedBaseUrl = GPUI_MACOS_FEED_BASE_URL,
  fetchImpl = globalThis.fetch,
  timeoutMs = GPUI_MACOS_FEED_TIMEOUT_MS
}) {
  if (!isWindowsBridgeVersion(version, floorVersion)) {
    return {
      ok: true,
      skipped: true,
      bridgeVersion: version,
      liveGpuiVersion: null,
      note:
        floorVersion === null
          ? `skipped: no Windows bridge floor is set (version ${version} is not a bridge)`
          : `skipped below Windows bridge floor ${floorVersion} (version ${version})`,
      problems: []
    }
  }
  return checkBridgeVersionAgainstLiveGpuiFeed({
    bridgeVersion: version,
    feedBaseUrl,
    feedFile: GPUI_WINDOWS_FEED_FILE,
    darkStorageSuffix: GPUI_WINDOWS_FEED_STORAGE_SUFFIX,
    fetchImpl,
    timeoutMs
  })
}

/**
 * Why a bridge build at `bridgeVersion` would never be offered the GPUI release
 * at `gpuiVersion`. Empty when the hand-over works.
 *
 * @param {{ bridgeVersion: string, gpuiVersion: string }} versions
 * @returns {string[]}
 */
export function bridgeHandoffProblems({ bridgeVersion, gpuiVersion }) {
  const bridge = plainVersion(bridgeVersion)
  const gpui = plainVersion(gpuiVersion)
  const problems = []
  if (!bridge) {
    problems.push(
      `the bridge build's version ${JSON.stringify(bridgeVersion)} is not a plain x.y.z`
    )
  }
  if (!gpui) {
    problems.push(`the GPUI release's version ${JSON.stringify(gpuiVersion)} is not a plain x.y.z`)
  }
  if (bridge && gpui && comparePlainVersions(gpui, bridge) <= 0) {
    problems.push(
      `the GPUI release ${gpuiVersion} is not above the bridge build ${bridgeVersion}: ` +
        'electron-updater offers only a strictly newer version, so the bridge would never ' +
        'hand over. Publish the GPUI app at the next version (at least one patch above).'
    )
  }
  return problems
}
