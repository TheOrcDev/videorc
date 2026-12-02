// The bridge rehearsal's pure parts (plan 260 S5.2, E2): what each scenario sets
// up, and how a run is judged from what the two feeds saw. The runner is
// `scripts/rehearse-bridge-update.mjs`.
//
// Two feeds on this computer stand in for videorc.com: the GPUI app's feed and
// Electron's own (the one an installed build has baked into app-update.yml).
// A build that is the bridge asks the first and never the second; every other
// build asks the second and never the first.

/**
 * The marker's file name and the variable's name are read from the module that
 * owns them, so this repo's packaging guard (updater-bridge.test.ts) stays strict:
 * no script spells either of them.
 */
export function bridgeConstants(source) {
  const pick = (name) => {
    const match = new RegExp(`export const ${name} = '([^']+)'`).exec(source)
    if (!match) throw new Error(`updater-bridge.ts no longer exports ${name} as a string literal`)
    return match[1]
  }
  return {
    markerFile: pick('BRIDGE_MARKER_FILE'),
    bridgeEnv: pick('BRIDGE_ENV'),
    feedEnv: pick('UPDATE_FEED_URL_ENV')
  }
}

/**
 * Scenarios. `marker`: the release's marker file is in the app's resources.
 * `bridgeVar`: the rehearsal variable is set. `gpuiFeed`: the loopback feed
 * override points at the GPUI app's feed. `banners`: the banner list the app's
 * main reports (plan 260 D17, R3: an HTML banner holds the hand-over; the
 * rehearsal has no backend, so its main says it). `bridge`: what must happen.
 */
export const SCENARIOS = {
  marker: {
    title: 'a build with the marker updates from the GPUI feed',
    marker: true,
    bridgeVar: false,
    gpuiFeed: true,
    bridge: true
  },
  rehearsal: {
    title: 'a build with the rehearsal variable and a loopback feed updates from the GPUI feed',
    marker: false,
    bridgeVar: true,
    gpuiFeed: true,
    bridge: true
  },
  plain: {
    title: 'a build without the marker never asks the GPUI feed, even when pointed at it',
    marker: false,
    bridgeVar: false,
    gpuiFeed: true,
    bridge: false
  },
  'variable-alone': {
    title: 'the rehearsal variable alone changes nothing',
    marker: false,
    bridgeVar: true,
    gpuiFeed: false,
    bridge: false
  },
  'html-banner': {
    title: 'a build with the marker and an HTML banner stays on Electron’s feed (D17, R3)',
    marker: true,
    bridgeVar: false,
    gpuiFeed: true,
    banners: [{ kind: 'html' }],
    bridge: false
  },
  'late-html-banner': {
    title: 'an HTML banner added after download keeps Squirrel from staging at quit',
    marker: true,
    bridgeVar: false,
    gpuiFeed: true,
    lateBanners: [{ kind: 'html' }],
    bridge: true
  }
}

/** The banner list a scenario's app reports: none unless it says otherwise. */
export function scenarioBanners(name) {
  const scenario = SCENARIOS[name]
  if (!scenario) throw new Error(`unknown scenario ${name}`)
  return scenario.banners ?? []
}

const feedAsks = (requests) => requests.filter((request) => /latest(-mac)?\.yml$/.test(request))

/**
 * @param {string} name a key of SCENARIOS
 * @param {{
 *   gpuiRequests: string[], electronRequests: string[],
 *   zipName: string,
 *   download: null | { matchesFeed: boolean, bundleId: string | null },
 *   gpuiBundleId: string,
 *   isPackaged: boolean,
 *   nativeChecksBeforeQuit: number,
 *   nativeChecks: number
 * }} seen what the two feeds saw and what was downloaded
 * @returns {string[]} the failures (empty when the run did what the scenario says)
 */
export function judge(name, seen) {
  const scenario = SCENARIOS[name]
  if (!scenario) throw new Error(`unknown scenario ${name}`)
  const failures = []
  if (!seen.isPackaged) failures.push('the rehearsal app was not a packaged build')
  if (seen.nativeChecksBeforeQuit !== 0) {
    failures.push(`expected no Squirrel check before quit, got ${seen.nativeChecksBeforeQuit}`)
  }
  const expectedNativeChecks = scenario.bridge && !scenario.lateBanners ? 1 : 0
  if (seen.nativeChecks !== expectedNativeChecks) {
    failures.push(
      `expected ${expectedNativeChecks} Squirrel check(s) in total, got ${seen.nativeChecks}`
    )
  }
  if (scenario.bridge) {
    if (feedAsks(seen.gpuiRequests).length === 0) {
      failures.push('the bridge build never asked the GPUI feed for its feed file')
    }
    if (seen.electronRequests.length > 0) {
      failures.push(`the bridge build asked Electron's feed: ${seen.electronRequests.join(', ')}`)
    }
    if (!seen.gpuiRequests.includes(seen.zipName)) {
      failures.push('the bridge build never downloaded the GPUI app’s archive')
    }
    if (!seen.download) {
      failures.push('no downloaded archive was kept')
    } else {
      if (!seen.download.matchesFeed) {
        failures.push('the downloaded archive is not the bytes the GPUI feed published')
      }
      if (seen.download.bundleId !== seen.gpuiBundleId) {
        failures.push(
          `the downloaded archive holds ${seen.download.bundleId ?? 'no app'}, not ${seen.gpuiBundleId}`
        )
      }
    }
  } else {
    if (seen.gpuiRequests.length > 0) {
      failures.push(
        `a build that is not the bridge asked the GPUI feed: ${seen.gpuiRequests.join(', ')}`
      )
    }
    if (feedAsks(seen.electronRequests).length === 0) {
      failures.push('a build that is not the bridge never asked Electron’s own feed')
    }
    if (seen.download) failures.push('a build that is not the bridge downloaded an update')
  }
  return failures
}
