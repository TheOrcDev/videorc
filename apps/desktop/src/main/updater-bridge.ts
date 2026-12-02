import { existsSync } from 'node:fs'
import { join } from 'node:path'

import { UPDATE_FEED_URLS } from './updater-mirror'
import type { UpdateFeedRoute } from './updater-mirror'

// The bridge build (plan 260 S5.5): the last Electron release, which hands every
// install over to the GPUI app.
//
// An old Electron build reads Electron's feed (`updater-mirror.ts`) and must
// never be offered the GPUI app: it would update straight into an app that
// cannot read what only Electron can (plan 220 P5-D6). The GPUI app has a feed
// of its own, of the same shape (`videorc-updater`'s `second_feed`); only the
// bridge build and the GPUI app read it. The bridge build is Electron with its
// feed pointed there: electron-updater downloads the GPUI app's release (the
// same bundle id and team on macOS, so Squirrel.Mac swaps it in; the same NSIS
// install on Windows) and installs it the way it installs any update, under the
// same interruption lease and never during a capture.
//
// Kept electron-free so it is unit-testable.

/** The GPUI app's feed and its mirror, as `second_feed.rs` names them. */
export const GPUI_PRIMARY_UPDATE_FEED_URL = 'https://www.videorc.com/api/updates/gpui/'
export const GPUI_MIRROR_UPDATE_FEED_URL = 'https://www.videorc.com/api/updates/mirror/gpui/'

/** A file the bridge release's packaging puts in the app's resources folder. */
export const BRIDGE_MARKER_FILE = 'bridge-to-gpui'
/**
 * A rehearsal turns the bridge on without the marker file, but only together
 * with a loopback `VIDEORC_UPDATE_FEED_URL`: alone it does nothing.
 */
export const BRIDGE_ENV = 'VIDEORC_UPDATE_BRIDGE'
/** A feed on this computer, for a rehearsal (the same variable the GPUI app reads). */
export const UPDATE_FEED_URL_ENV = 'VIDEORC_UPDATE_FEED_URL'

export interface BridgeFeedSelection {
  /** The two routes a check may take; the same address twice for a local feed. */
  urls: Record<UpdateFeedRoute, string>
  /** Why this build is the bridge. */
  source: 'marker' | 'env'
  /** A rehearsal's feed on this computer. */
  local: boolean
  /** An override that was not a loopback address and was therefore ignored. */
  ignoredOverride: boolean
}

export const GPUI_UPDATE_FEED_URLS: Record<UpdateFeedRoute, string> = {
  primary: GPUI_PRIMARY_UPDATE_FEED_URL,
  mirror: GPUI_MIRROR_UPDATE_FEED_URL
}

/**
 * A feed on this computer: `http` or `https` on a loopback host, with no user
 * name, query or fragment in it, ending in a slash. `null` for anything else, so
 * no build can be pointed at another server (`FeedBases::local` in Rust).
 */
export function localUpdateFeedBase(raw: string): string | null {
  const trimmed = raw.trim()
  const rest = trimmed.startsWith('http://')
    ? trimmed.slice('http://'.length)
    : trimmed.startsWith('https://')
      ? trimmed.slice('https://'.length)
      : null
  if (rest === null) {
    return null
  }
  const authority = rest.split(/[/?#]/)[0] ?? ''
  if (authority.includes('@')) {
    return null
  }
  const host = authority.startsWith('[')
    ? (authority.slice(1).split(']')[0] ?? '')
    : (authority.split(':')[0] ?? '')
  if (!['127.0.0.1', 'localhost', '::1'].includes(host.toLowerCase())) {
    return null
  }
  if (/[?#]/.test(trimmed)) {
    return null
  }
  return trimmed.endsWith('/') ? trimmed : `${trimmed}/`
}

/**
 * Whether this build is the bridge, and which feed it reads. `null` for every
 * other Electron build, which reads Electron's own feed.
 */
export function bridgeFeedSelection(options: {
  env: NodeJS.ProcessEnv
  resourcesPath: string
  fileExists?: (path: string) => boolean
}): BridgeFeedSelection | null {
  const fileExists = options.fileExists ?? existsSync
  const marked = fileExists(join(options.resourcesPath, BRIDGE_MARKER_FILE))
  const requested = options.env[BRIDGE_ENV] === '1'
  const override = options.env[UPDATE_FEED_URL_ENV]?.trim()
  const local = override ? localUpdateFeedBase(override) : null
  // The variable alone never makes a bridge (#2596 review, B5): it would turn
  // any packaged Electron build on a machine that carries it (a machine-wide
  // launchctl or shell variable) into a reader of the production GPUI feed. A
  // rehearsal names its feed too, and only a loopback one counts, so the
  // request can never reach videorc.com.
  if (!marked && !(requested && local)) {
    return null
  }
  if (local) {
    return {
      urls: { primary: local, mirror: local },
      source: marked ? 'marker' : 'env',
      local: true,
      ignoredOverride: false
    }
  }
  // Only the release's marker gets here: the GPUI app's own feed.
  return {
    urls: { ...GPUI_UPDATE_FEED_URLS },
    source: 'marker',
    local: false,
    ignoredOverride: Boolean(override)
  }
}

/**
 * Whether the bridge build may hand this install over (plan 260 D17, the
 * owner's R3): an install that has an HTML banner stays on Electron's feed until
 * the GPUI app can draw HTML banners (the page host), so nobody loses a banner
 * they use with no way back but a manual download.
 *
 * - `unknown`: main hasn't read the banner list yet (the backend isn't
 *   connected). Held, so a launch check never hands over on a guess.
 * - `held`: at least one HTML banner (`kind: 'html'`; an image banner has no
 *   `kind`).
 * - `free`: the list is read and has no HTML banner.
 */
export type BridgeBannerHold = 'unknown' | 'held' | 'free'

export function bridgeBannerHold(
  banners: readonly { kind?: string }[] | null | undefined
): BridgeBannerHold {
  if (!banners) {
    return 'unknown'
  }
  return banners.some((banner) => banner.kind === 'html') ? 'held' : 'free'
}

/**
 * The feed a check reads and whether it is pinned in code (so no
 * `app-update.yml` is needed). `updater.ts` asks this for every check.
 *
 * A build that is not the bridge gets **Electron's own `UPDATE_FEED_URLS`, the
 * very same object**, and is pinned exactly when the Windows pilot pins it:
 * what it did before the bridge existed.
 */
export function updaterFeed(
  bridge: BridgeFeedSelection | null,
  pilotFeedActive: boolean,
  hold: BridgeBannerHold = 'free'
): { urls: Record<UpdateFeedRoute, string>; pinned: boolean } {
  return {
    // A held bridge build reads Electron's feed, like any other Electron build.
    urls: bridge && hold === 'free' ? bridge.urls : UPDATE_FEED_URLS,
    pinned: pilotFeedActive || bridge !== null
  }
}
