import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join, relative } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { describe, expect, it } from 'vitest'

import {
  BRIDGE_ENV,
  BRIDGE_MARKER_FILE,
  bridgeBannerHold,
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
const BRIDGE_BUILD_CONFIG = 'apps/desktop/electron-builder.bridge.cjs'
const WINDOWS_BRIDGE_BUILD_CONFIG = 'apps/desktop/electron-builder.windows-bridge.cjs'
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
    // A release's marker with an override that is not a loopback address: the
    // GPUI app's own feed, the override ignored.
    const bridge = bridgeFeedSelection({
      env: { [UPDATE_FEED_URL_ENV]: 'https://example.com/feed/' },
      resourcesPath: '/r',
      fileExists: MARKED
    })
    expect(bridge?.urls.primary).toBe(GPUI_PRIMARY_UPDATE_FEED_URL)
    expect(bridge?.local).toBe(false)
    expect(bridge?.ignoredOverride).toBe(true)
  })

  // B5 (#2596 review): the variable alone must never make a bridge.
  it('is not made by VIDEORC_UPDATE_BRIDGE=1 alone, in any packaged build', () => {
    for (const env of [
      { [BRIDGE_ENV]: '1' },
      // With an override that is not on this computer: still nothing, and never
      // the production GPUI feed.
      { [BRIDGE_ENV]: '1', [UPDATE_FEED_URL_ENV]: 'https://www.videorc.com/api/updates/gpui/' },
      { [BRIDGE_ENV]: '1', [UPDATE_FEED_URL_ENV]: 'http://user@127.0.0.1:9000/' },
      { [BRIDGE_ENV]: '1', [UPDATE_FEED_URL_ENV]: 'http://127.0.0.1:9000/feed?x=1' },
      { [BRIDGE_ENV]: '1', [UPDATE_FEED_URL_ENV]: '   ' }
    ]) {
      expect(
        bridgeFeedSelection({ env, resourcesPath: '/r', fileExists: NO_FILES }),
        JSON.stringify(env)
      ).toBeNull()
    }
  })

  it('never reaches the production GPUI feed without the release’s marker', () => {
    for (const value of [undefined, '1', '0', 'true']) {
      for (const override of [undefined, 'http://127.0.0.1:9000/', 'https://example.com/']) {
        const env: NodeJS.ProcessEnv = {}
        if (value !== undefined) env[BRIDGE_ENV] = value
        if (override !== undefined) env[UPDATE_FEED_URL_ENV] = override
        const bridge = bridgeFeedSelection({ env, resourcesPath: '/r', fileExists: NO_FILES })
        expect(bridge?.urls.primary, JSON.stringify(env)).not.toBe(GPUI_PRIMARY_UPDATE_FEED_URL)
        expect(bridge?.urls.mirror, JSON.stringify(env)).not.toBe(GPUI_MIRROR_UPDATE_FEED_URL)
        if (bridge) expect(bridge.local, JSON.stringify(env)).toBe(true)
      }
    }
  })

  it('a rehearsal with the marker and a loopback override reads the local feed', () => {
    const bridge = bridgeFeedSelection({
      env: { [UPDATE_FEED_URL_ENV]: 'http://localhost:9000/f' },
      resourcesPath: '/r',
      fileExists: MARKED
    })
    expect(bridge?.local).toBe(true)
    expect(bridge?.source).toBe('marker')
    expect(bridge?.urls.primary).toBe('http://localhost:9000/f/')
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
    // And the feeds themselves. The GPUI app reads them on videorc.app first
    // and keeps videorc.com as its backup; the paths are the same.
    const onApp = (url: string): string => url.replace('www.videorc.com', 'www.videorc.app')
    expect(rust).toContain(`"${GPUI_PRIMARY_UPDATE_FEED_URL}"`)
    expect(rust).toContain(`"${onApp(GPUI_PRIMARY_UPDATE_FEED_URL)}"`)
    expect(rust).toContain(`"${onApp(GPUI_MIRROR_UPDATE_FEED_URL)}"`)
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

  it('holds the hand-over for an HTML banner, and until the banner list is read (D17, R3)', () => {
    expect(bridgeBannerHold(null)).toBe('unknown')
    expect(bridgeBannerHold(undefined)).toBe('unknown')
    expect(bridgeBannerHold([])).toBe('free')
    expect(bridgeBannerHold([{}, { kind: undefined }])).toBe('free')
    expect(bridgeBannerHold([{}, { kind: 'html' }])).toBe('held')
    const bridge = bridgeFeedSelection({ env: {}, resourcesPath: '/r', fileExists: MARKED })
    expect(updaterFeed(bridge, false, 'free').urls).toBe(bridge?.urls)
    for (const hold of ['held', 'unknown'] as const) {
      // Held: Electron's own feed object, still pinned in code.
      expect(updaterFeed(bridge, false, hold).urls).toBe(UPDATE_FEED_URLS)
      expect(updaterFeed(bridge, false, hold).pinned).toBe(true)
      // A build that is not the bridge is the same whatever the hold.
      expect(updaterFeed(null, false, hold)).toEqual(updaterFeed(null, false))
    }
  })

  it('only the bridge changes the feed', () => {
    const bridge = bridgeFeedSelection({ env: {}, resourcesPath: '/r', fileExists: MARKED })
    expect(updaterFeed(bridge, false).urls).not.toBe(UPDATE_FEED_URLS)
    expect(updaterFeed(bridge, false).pinned).toBe(true)
  })

  it('keeps the bridge marker and bridge build configs scoped to the decided release paths', () => {
    // Plan 260 S5.5 + Plan 262 B3: exactly one build config writes the marker
    // (`electron-builder.bridge.cjs`, used only by `dist:release:bridge`). From
    // 0.39.0 on (B3), the two macOS Electron release entry points
    // (`package.json` `dist:desktop:release` and `scripts/release-build-macos.mjs`)
    // invoke `dist:release:bridge`, and the macOS release validator checks for
    // the marker. Windows gaps B3: `electron-builder.windows-bridge.cjs` puts
    // that same file in `resources\` and is used only by
    // `package:windows:unsigned:bridge`, which only the Windows package selector
    // picks, at or above a Windows floor that is unset until the owner sets it;
    // the Windows release validator checks the marker state and the GPUI
    // Windows installer deletes the file. Nothing else may write the marker,
    // invoke a bridge config, or set `BRIDGE_ENV_NAME` (and no Linux script or
    // workflow may).
    // fileURLToPath, not URL#pathname: on Windows the pathname is '/D:/...' and
    // finds no files, and any checkout path with a space reads as '%20'.
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const roots = [
      'scripts',
      '.github',
      // Every electron-builder config, present and future: each is a place a
      // build can put a file in the app's resources.
      ...readdirSync(join(root, 'apps/desktop'))
        .filter((name) => name.startsWith('electron-builder'))
        .map((name) => `apps/desktop/${name}`),
      'apps/desktop/scripts',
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
    // Forward slashes on every OS, so the comparisons below hold on Windows too.
    const repoPath = (file: string): string => relative(root, file).split('\\').join('/')
    const textOf = (file: string): string | null => {
      try {
        return readFileSync(file, 'utf8')
      } catch {
        return null
      }
    }
    const allowedMarkerFiles = new Set([
      BRIDGE_BUILD_CONFIG,
      'scripts/lib/macos-release-artifact-validation.mjs',
      'scripts/lib/macos-release-artifact-validation.test.mjs',
      // The marker's name for scripts (`BRIDGE_MARKER_FILE_NAME`), pinned to
      // `BRIDGE_MARKER_FILE` below; the Windows validator and the GPUI Windows
      // installer's clean-up import it from there.
      'scripts/lib/gpui-bridge-version.mjs',
      'scripts/lib/gpui-bridge-version.test.mjs',
      'scripts/lib/windows-release-artifact-validation.test.mjs',
      // Tests that the GPUI Windows installer deletes the marker and that the
      // Windows crossover proof finds one left behind.
      'scripts/lib/gpui-windows-bundle.test.mjs',
      'scripts/lib/crossover-proof-windows.test.mjs'
    ])
    const offenders = files.filter((file) => {
      const text = textOf(file)
      if (text === null) return false
      if (text.includes(BRIDGE_ENV_NAME)) return true
      return text.includes(BRIDGE_MARKER_FILE) && !allowedMarkerFiles.has(repoPath(file))
    })
    expect(offenders.map(repoPath)).toEqual([])
    expect(files.map(repoPath)).toContain(BRIDGE_BUILD_CONFIG)
    // Only the decided macOS release selector and validator mention
    // `dist:release:bridge`; nothing in scripts/ or .github/ references
    // `electron-builder.bridge.cjs` directly.
    const allowedBridgeScriptRefs = new Set([
      'scripts/dist-desktop-macos-release.mjs',
      'scripts/lib/gpui-bridge-version.mjs',
      'scripts/lib/gpui-bridge-version.test.mjs',
      'scripts/lib/macos-release-artifact-validation.mjs',
      'scripts/lib/macos-release-artifact-validation.test.mjs'
    ])
    const allowedWindowsBridgeScriptRefs = new Set([
      'scripts/package-desktop-windows-unsigned.mjs',
      'scripts/lib/gpui-bridge-version.mjs',
      'scripts/lib/gpui-bridge-version.test.mjs'
    ])
    const bridgeBuilders = files
      .filter((file) => /^(scripts|\.github)\//.test(repoPath(file)))
      .filter((file) => {
        const text = textOf(file)
        if (text === null) return false
        if (text.includes('electron-builder.bridge.cjs')) return true
        if (text.includes('electron-builder.windows-bridge.cjs')) return true
        if (
          text.includes('package:windows:unsigned:bridge') &&
          !allowedWindowsBridgeScriptRefs.has(repoPath(file))
        ) {
          return true
        }
        return text.includes('dist:release:bridge') && !allowedBridgeScriptRefs.has(repoPath(file))
      })
    expect(bridgeBuilders.map(repoPath)).toEqual([])
    expect(files.map(repoPath)).toContain(WINDOWS_BRIDGE_BUILD_CONFIG)
  })

  it('the bridge build config is electron-builder.yml plus the marker in the macOS resources', () => {
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const require = createRequire(import.meta.url)
    const yaml = require('js-yaml') as { load: (text: string) => Record<string, unknown> }
    const base = yaml.load(readFileSync(join(root, 'apps/desktop/electron-builder.yml'), 'utf8'))
    const bridge = structuredClone(require(join(root, BRIDGE_BUILD_CONFIG))) as Record<
      string,
      unknown
    > & { mac: { extraResources: Array<{ from: string; to: string }> } }
    const added = bridge.mac.extraResources.pop()
    expect(added?.to).toBe(BRIDGE_MARKER_FILE)
    expect(added?.from.endsWith(BRIDGE_MARKER_FILE)).toBe(true)
    expect(existsSync(added!.from)).toBe(true)
    expect(readFileSync(added!.from, 'utf8')).toBe('')
    // Everything else, every platform, is the ordinary release's config.
    expect(bridge).toEqual(base)
  })

  it('the Windows bridge config is the unsigned staging config plus the marker in resources', async () => {
    // Windows gaps B3, resolved by electron-builder's own config loader (its
    // `extends` merge concatenates arrays), so this is the config it builds with.
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const desktop = join(root, 'apps/desktop')
    const require = createRequire(import.meta.url)
    const builderRequire = createRequire(require.resolve('electron-builder'))
    const { getConfig } = builderRequire('app-builder-lib/out/util/config/config.js') as {
      getConfig: (
        projectDir: string,
        configPath: string | null,
        configFromOptions: unknown,
        packageMetadata: unknown
      ) => Promise<Record<string, unknown>>
    }
    const { Lazy } = builderRequire('lazy-val') as {
      Lazy: new <T>(creator: () => Promise<T>) => unknown
    }
    const metadata = new Lazy(async () =>
      JSON.parse(readFileSync(join(desktop, 'package.json'), 'utf8'))
    )
    const publisher = 'VIDEORC_WINDOWS_PUBLISHER_NAME'
    const previous = process.env[publisher]
    process.env[publisher] = 'Windows Bridge Test Publisher'
    type Resolved = Record<string, unknown> & {
      win: { extraResources: Array<{ from?: string; to?: string }> }
    }
    let bridge: Resolved
    let unsigned: Resolved
    try {
      bridge = (await getConfig(
        desktop,
        'electron-builder.windows-bridge.cjs',
        null,
        metadata
      )) as Resolved
      unsigned = (await getConfig(
        desktop,
        'electron-builder.windows-unsigned.cjs',
        null,
        metadata
      )) as Resolved
    } finally {
      if (previous === undefined) delete process.env[publisher]
      else process.env[publisher] = previous
    }
    const added = bridge.win.extraResources.pop()
    expect(added?.to).toBe(BRIDGE_MARKER_FILE)
    expect(added?.from?.endsWith(BRIDGE_MARKER_FILE)).toBe(true)
    expect(existsSync(added!.from!)).toBe(true)
    expect(readFileSync(added!.from!, 'utf8')).toBe('')
    // Only the parent each one names differs: everything else, every platform,
    // publisher pin and signing switch included, is the unsigned staging config.
    delete bridge.extends
    delete unsigned.extends
    expect(bridge).toEqual(unsigned)
    // The marker is not anywhere else (never in the macOS or Linux resources).
    expect(JSON.stringify(bridge)).not.toContain(BRIDGE_MARKER_FILE)
  })

  it('the scripts name the marker as updater-bridge.ts does', async () => {
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const version = (await import(
      pathToFileURL(join(root, 'scripts/lib/gpui-bridge-version.mjs')).href
    )) as { BRIDGE_MARKER_FILE_NAME: string; WINDOWS_BRIDGE_FLOOR_VERSION: string | null }
    expect(version.BRIDGE_MARKER_FILE_NAME).toBe(BRIDGE_MARKER_FILE)
    // No Windows release is a bridge until the owner sets the floor (plan 262 D18).
    expect(version.WINDOWS_BRIDGE_FLOOR_VERSION).toBeNull()
  })

  it('only package:windows:unsigned:bridge builds with the Windows bridge config', () => {
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const { scripts } = JSON.parse(
      readFileSync(join(root, 'apps/desktop/package.json'), 'utf8')
    ) as { scripts: Record<string, string> }
    const users = Object.entries(scripts)
      .filter(([, command]) => command.includes('electron-builder.windows-bridge.cjs'))
      .map(([name]) => name)
    expect(users).toEqual(['package:windows:unsigned:bridge'])
    expect(scripts['package:windows:unsigned:bridge']).toBe(
      scripts['package:windows:unsigned'].replace(
        '--config electron-builder.windows-unsigned.cjs',
        '--config electron-builder.windows-bridge.cjs'
      )
    )
    // The root release package step reaches either one only through the selector.
    const rootScripts = (
      JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')) as {
        scripts: Record<string, string>
      }
    ).scripts
    expect(rootScripts['package:desktop:windows:unsigned']).toContain(
      'node scripts/package-desktop-windows-unsigned.mjs'
    )
    expect(rootScripts['package:desktop:windows:unsigned']).not.toContain(
      '@videorc/desktop package:windows:unsigned'
    )
  })

  it('only dist:release:bridge builds with the bridge config', () => {
    const root = fileURLToPath(new URL('../../../../', import.meta.url))
    const { scripts } = JSON.parse(
      readFileSync(join(root, 'apps/desktop/package.json'), 'utf8')
    ) as { scripts: Record<string, string> }
    const users = Object.entries(scripts)
      .filter(([, command]) => command.includes('electron-builder.bridge.cjs'))
      .map(([name]) => name)
    expect(users).toEqual(['dist:release:bridge'])
    // The bridge release is the ordinary release with the bridge config: signed,
    // notarised, never published by electron-builder.
    expect(scripts['dist:release:bridge']).toBe(
      scripts['dist:release'].replace(
        'electron-builder --publish never',
        'electron-builder --config electron-builder.bridge.cjs --publish never'
      )
    )
  })
})
