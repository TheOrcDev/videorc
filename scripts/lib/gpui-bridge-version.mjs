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

const PLAIN = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/

/** Plan 262 B2: the live macOS GPUI update feed the Electron bridge checks. */
export const GPUI_MACOS_FEED_BASE_URL = 'https://www.videorc.com/api/updates/gpui/'
export const GPUI_MACOS_FEED_FILE = 'latest-mac.yml'
export const GPUI_MACOS_FEED_URL = `${GPUI_MACOS_FEED_BASE_URL}${GPUI_MACOS_FEED_FILE}`
export const GPUI_MACOS_FEED_TIMEOUT_MS = 15_000

/** Plan 262 B3: every macOS Electron release from this version on is a bridge build. */
export const MACOS_BRIDGE_FLOOR_VERSION = '0.39.0'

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
export function isAtOrAboveBridgeFloor(version) {
  const text = typeof version === 'string' ? version.trim() : ''
  const core = plainVersion(text.split(/[-+]/, 1)[0])
  const floor = plainVersion(MACOS_BRIDGE_FLOOR_VERSION)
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
 * fail closed. `fetchImpl` is injectable for tests.
 */
export async function checkBridgeVersionAgainstLiveGpuiFeed({
  bridgeVersion,
  feedBaseUrl = GPUI_MACOS_FEED_BASE_URL,
  fetchImpl = globalThis.fetch,
  timeoutMs = GPUI_MACOS_FEED_TIMEOUT_MS
}) {
  const normalizedBase = feedBaseUrl.endsWith('/') ? feedBaseUrl : `${feedBaseUrl}/`
  const url = new URL(GPUI_MACOS_FEED_FILE, normalizedBase).toString()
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
