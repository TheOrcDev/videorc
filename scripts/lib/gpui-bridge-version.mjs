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
