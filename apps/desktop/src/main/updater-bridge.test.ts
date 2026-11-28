import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'

import {
  BRIDGE_ENV,
  BRIDGE_MARKER_FILE,
  bridgeFeedSelection,
  GPUI_MIRROR_UPDATE_FEED_URL,
  GPUI_PRIMARY_UPDATE_FEED_URL,
  BRIDGE_ENV as BRIDGE_ENV_NAME,
  localUpdateFeedBase,
  UPDATE_FEED_URL_ENV,
  updaterFeed
} from './updater-bridge'
import { MIRROR_UPDATE_FEED_URL, PRIMARY_UPDATE_FEED_URL, UPDATE_FEED_URLS } from './updater-mirror'

const NO_FILES = () => false
const MARKED = (path: string) => path.endsWith(BRIDGE_MARKER_FILE)

describe('the bridge build', () => {
  it('is every other Electron build when nothing marks it', () => {
    expect(bridgeFeedSelection({ env: {}, resourcesPath: '/r', fileExists: NO_FILES })).toBeNull()
    // The override alone does not turn the bridge on: an old build must never be
    // pointed at the GPUI app by a stray variable.
    expect(
      bridgeFeedSelection({
        env: { [UPDATE_FEED_URL_ENV]: 'http://127.0.0.1:9000/' },
        resourcesPath: '/r',
        fileExists: NO_FILES
      })
    ).toBeNull()
    expect(
      bridgeFeedSelection({ env: { [BRIDGE_ENV]: '0' }, resourcesPath: '/r', fileExists: NO_FILES })
    ).toBeNull()
  })

  it('reads the GPUI feed, not Electron’s, when the release marks it', () => {
    const bridge = bridgeFeedSelection({ env: {}, resourcesPath: '/r', fileExists: MARKED })
    expect(bridge).toEqual({
      urls: { primary: GPUI_PRIMARY_UPDATE_FEED_URL, mirror: GPUI_MIRROR_UPDATE_FEED_URL },
      source: 'marker',
      local: false,
      ignoredOverride: false
    })
    expect(bridge?.urls.primary).not.toBe(PRIMARY_UPDATE_FEED_URL)
    expect(bridge?.urls.mirror).not.toBe(MIRROR_UPDATE_FEED_URL)
    // The GPUI feed sits under Electron's addresses, as the GPUI app's does.
    expect(bridge?.urls.primary.startsWith(PRIMARY_UPDATE_FEED_URL)).toBe(true)
    expect(bridge?.urls.mirror.startsWith(MIRROR_UPDATE_FEED_URL)).toBe(true)
  })

  it('can be turned on for a rehearsal, and then reads a feed on this computer', () => {
    const bridge = bridgeFeedSelection({
      env: { [BRIDGE_ENV]: '1', [UPDATE_FEED_URL_ENV]: 'http://127.0.0.1:9000/feed' },
      resourcesPath: '/r',
      fileExists: NO_FILES
    })
    expect(bridge).toEqual({
      urls: { primary: 'http://127.0.0.1:9000/feed/', mirror: 'http://127.0.0.1:9000/feed/' },
      source: 'env',
      local: true,
      ignoredOverride: false
    })
  })

  it('never takes an override that is not on this computer, and says so', () => {
    const bridge = bridgeFeedSelection({
      env: { [BRIDGE_ENV]: '1', [UPDATE_FEED_URL_ENV]: 'https://example.com/feed/' },
      resourcesPath: '/r',
      fileExists: NO_FILES
    })
    expect(bridge?.urls.primary).toBe(GPUI_PRIMARY_UPDATE_FEED_URL)
    expect(bridge?.local).toBe(false)
    expect(bridge?.ignoredOverride).toBe(true)
  })
})

describe('a feed on this computer', () => {
  it('takes only loopback addresses, as the GPUI app does', () => {
    for (const raw of [
      'http://127.0.0.1:8123/feed',
      'http://localhost:8123/feed/',
      'https://[::1]:8443/',
      'http://LOCALHOST/feed'
    ]) {
      const base = localUpdateFeedBase(raw)
      expect(base, raw).not.toBeNull()
      expect(base?.endsWith('/'), raw).toBe(true)
    }
    for (const raw of [
      'https://www.videorc.com/api/updates/',
      'http://127.0.0.1.example.com/feed',
      'http://user@127.0.0.1/feed',
      'http://evil.example@localhost/',
      'file:///tmp/feed',
      'ftp://127.0.0.1/feed',
      'http://127.0.0.1/feed?x=1',
      'http://localhost.evil.example/',
      ''
    ]) {
      expect(localUpdateFeedBase(raw), raw).toBeNull()
    }
  })

  it('is the same list of addresses as the Rust rule (second_feed.rs)', () => {
    // The Rust tests are the source of truth for both ports: every address they
    // accept or refuse is in this file's two lists above.
    const rust = readFileSync(
      new URL('../../../../crates/videorc-updater/src/second_feed.rs', import.meta.url),
      'utf8'
    )
    for (const address of [
      'http://127.0.0.1:8123/feed',
      'http://localhost:8123/feed/',
      'https://[::1]:8443/',
      'http://LOCALHOST/feed',
      'https://www.videorc.com/api/updates/',
      'http://127.0.0.1.example.com/feed',
      'http://user@127.0.0.1/feed',
      'http://evil.example@localhost/',
      'file:///tmp/feed',
      'ftp://127.0.0.1/feed',
      'http://127.0.0.1/feed?x=1',
      'http://localhost.evil.example/'
    ]) {
      expect(rust, address).toContain(address)
    }
    // And the feed addresses themselves.
    expect(rust).toContain(`"${GPUI_PRIMARY_UPDATE_FEED_URL}"`)
    expect(rust).toContain(`"${GPUI_MIRROR_UPDATE_FEED_URL}"`)
  })
})

// The live updater's safety: a normal Electron release build is not the bridge.
describe('a normal Electron release build', () => {
  // What a packaged release's process carries: its own variables, the opt-out,
  // even the rehearsal override. None of them makes it the bridge.
  const releaseEnv = {
    PATH: '/usr/bin',
    HOME: '/Users/someone',
    VIDEORC_DISABLE_AUTO_UPDATE: '1',
    [UPDATE_FEED_URL_ENV]: 'http://127.0.0.1:9000/feed'
  }

  it('is not the bridge: no marker file and no variable', () => {
    expect(
      bridgeFeedSelection({
        env: releaseEnv,
        resourcesPath: '/Applications/Videorc.app/Contents/Resources',
        fileExists: NO_FILES
      })
    ).toBeNull()
    // Only the exact value "1" counts.
    for (const value of ['', 'true', 'yes', '0', ' 1']) {
      expect(
        bridgeFeedSelection({
          env: { ...releaseEnv, [BRIDGE_ENV_NAME]: value },
          resourcesPath: '/r',
          fileExists: NO_FILES
        }),
        `"${value}"`
      ).toBeNull()
    }
  })

  it('reads exactly today’s feed: the same object, the same two addresses', () => {
    const feed = updaterFeed(null, false)
    expect(feed.urls).toBe(UPDATE_FEED_URLS)
    expect(feed.urls).toEqual({
      primary: 'https://www.videorc.com/api/updates/',
      mirror: 'https://www.videorc.com/api/updates/mirror/'
    })
    // Pinned exactly when the Windows pilot pins it, as before the bridge.
    expect(feed.pinned).toBe(false)
    expect(updaterFeed(null, true).pinned).toBe(true)
    expect(updaterFeed(null, true).urls).toBe(UPDATE_FEED_URLS)
  })

  it('only the bridge changes the feed', () => {
    const bridge = bridgeFeedSelection({ env: {}, resourcesPath: '/r', fileExists: MARKED })
    expect(updaterFeed(bridge, false).urls).not.toBe(UPDATE_FEED_URLS)
    expect(updaterFeed(bridge, false).pinned).toBe(true)
  })

  it('has nothing in the repo that adds the marker or turns the bridge on', () => {
    // The marker is the bridge release's to add (S5.5). Until it does, no build
    // step, release script, workflow or package script may write it or set the
    // variable: this fails the day one does, so that day is a decision.
    // fileURLToPath, not URL#pathname: on Windows the pathname is '/D:/...' and
    // finds no files, and any checkout path with a space reads as '%20'.
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const roots = [
      'scripts',
      '.github',
      'apps/desktop/electron-builder.yml',
      'apps/desktop/package.json',
      'apps/desktop/build-resources',
      'package.json',
      '.claude/skills/videorc-release'
    ]
    const files: string[] = []
    const walk = (path: string): void => {
      let stat
      try {
        stat = statSync(path)
      } catch {
        return
      }
      if (stat.isDirectory()) {
        for (const name of readdirSync(path)) {
          if (name === 'node_modules' || name === '.git') continue
          walk(join(path, name))
        }
      } else if (stat.size < 2_000_000) {
        files.push(path)
      }
    }
    for (const entry of roots) walk(join(root, entry))
    expect(files.length).toBeGreaterThan(100)
    const offenders = files.filter((file) => {
      let text: string
      try {
        text = readFileSync(file, 'utf8')
      } catch {
        return false
      }
      return text.includes(BRIDGE_MARKER_FILE) || text.includes(BRIDGE_ENV_NAME)
    })
    expect(offenders.map((file) => relative(root, file))).toEqual([])
  })
})
