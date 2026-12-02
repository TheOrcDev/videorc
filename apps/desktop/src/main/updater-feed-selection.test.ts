import { EventEmitter } from 'node:events'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import type { BrowserWindow } from 'electron'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

// updater.ts against a mocked electron-updater (#2596 review, B5): what a packaged
// build does with the feed at launch. A normal build never calls `setFeedURL`
// (it reads the feed electron-builder baked into app-update.yml); only a build
// the release marks as the bridge, or a rehearsal that names a loopback feed,
// pins another one.

const mocks = vi.hoisted(() => ({
  autoUpdater: {
    setFeedURL: vi.fn(),
    checkForUpdates: vi.fn(),
    downloadUpdate: vi.fn(),
    quitAndInstall: vi.fn(),
    on: vi.fn(),
    isUpdaterActive: vi.fn(() => true),
    autoDownload: true,
    autoInstallOnAppQuit: false,
    disableDifferentialDownload: false,
    requestHeaders: null as Record<string, string> | null,
    logger: null as unknown
  },
  app: { isPackaged: true, getVersion: () => '0.38.0', on: vi.fn(), quit: vi.fn() }
}))

const nativeMacUpdater = Object.assign(new EventEmitter(), { checkForUpdates: vi.fn() })

vi.mock('electron', () => ({
  app: mocks.app,
  autoUpdater: nativeMacUpdater,
  net: {},
  Notification: Object.assign(vi.fn(), { isSupported: () => false })
}))
vi.mock('electron-updater', () => ({ default: { autoUpdater: mocks.autoUpdater } }))
vi.mock('./secure-ipc', () => ({
  secureIpcHandle: vi.fn(),
  sendElectronEvent: vi.fn()
}))
vi.mock('./safe-console', () => ({
  safeConsole: { log: vi.fn(), warn: vi.fn(), error: vi.fn() }
}))

const GPUI_FEED = 'https://www.videorc.com/api/updates/gpui/'
const realPlatform = Object.getOwnPropertyDescriptor(process, 'platform')
const realResourcesPath = Object.getOwnPropertyDescriptor(process, 'resourcesPath')

let resources = ''
const savedEnv = { ...process.env }

function setProcess(name: 'platform' | 'resourcesPath', value: string): void {
  Object.defineProperty(process, name, { value, configurable: true })
}

/** A fresh updater.ts (its state is module-level) launched in a packaged build. */
async function launch(
  options: {
    marker?: boolean
    env?: Record<string, string>
    platform?: NodeJS.Platform
    /** False when this launch must not start a check (nothing to wait for). */
    checks?: boolean
    /**
     * Main's banner list, known before the launch check (plan 260 D17, R3).
     * Left out: not read yet, as at a real launch.
     */
    banners?: { kind?: string }[]
  } = {}
) {
  resources = mkdtempSync(join(tmpdir(), 'videorc-updater-resources-'))
  // electron-builder bakes the feed here for an installed build.
  writeFileSync(
    join(resources, 'app-update.yml'),
    'provider: generic\nurl: https://example.invalid/\n'
  )
  if (options.marker) writeFileSync(join(resources, 'bridge-to-gpui'), '')
  setProcess('resourcesPath', resources)
  setProcess('platform', options.platform ?? 'darwin')
  for (const key of [
    'VIDEORC_UPDATE_BRIDGE',
    'VIDEORC_UPDATE_FEED_URL',
    'VIDEORC_DISABLE_AUTO_UPDATE',
    'VIDEORC_WINDOWS_PILOT_UPDATE',
    'VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN'
  ]) {
    delete process.env[key]
  }
  Object.assign(process.env, options.env)
  vi.resetModules()
  const updater = await import('./updater')
  if (options.banners) updater.setBridgeBanners(options.banners)
  updater.initAutoUpdater()
  // The launch check runs as a promise chain: wait for it, not for a guess of how
  // long it takes. A launch that must not check has nothing to wait for; let the
  // promises already queued run.
  if (options.checks === false) {
    await new Promise((resolve) => setImmediate(resolve))
  } else {
    await vi.waitFor(() => expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1))
  }
  return updater
}

const HTML_BANNER = { kind: 'html' }
const IMAGE_BANNER = {}
const ELECTRON_FEED = 'https://www.videorc.com/api/updates/'

/** The handler updater.ts registered for an electron-updater event. */
function updaterEvent(name: string): (...args: unknown[]) => void {
  const calls = mocks.autoUpdater.on.mock.calls as unknown[][]
  const listeners = calls.filter((args) => args[0] === name)
  if (listeners.length === 0) throw new Error(`no ${name} listener`)
  return (...args) => {
    for (const [, listener] of listeners) (listener as (...values: unknown[]) => void)(...args)
  }
}

function finishMacDownload(): void {
  updaterEvent('update-available')({ version: '0.40.1' })
  updaterEvent('update-downloaded')({ version: '0.40.1' })
  // MacUpdater reads this just after dispatch and immediately starts Squirrel if true.
  if (mocks.autoUpdater.autoInstallOnAppQuit) nativeMacUpdater.checkForUpdates()
}

function willQuit(): ReturnType<typeof vi.fn> {
  const preventDefault = vi.fn()
  const listener = mocks.app.on.mock.calls.find(([event]) => event === 'will-quit')?.[1]
  listener?.({ defaultPrevented: false, preventDefault })
  return preventDefault
}

/** The handler updater.ts registered for an IPC channel (the last registration). */
async function ipcHandler(channel: string): Promise<(...args: unknown[]) => Promise<unknown>> {
  const { secureIpcHandle } = await import('./secure-ipc')
  const calls = vi.mocked(secureIpcHandle).mock.calls as unknown[][]
  const call = [...calls].reverse().find((args) => args[0] === channel)
  if (!call) throw new Error(`no ${channel} handler`)
  return call[1] as (...args: unknown[]) => Promise<unknown>
}

beforeEach(() => {
  mocks.autoUpdater.setFeedURL.mockClear()
  mocks.autoUpdater.checkForUpdates.mockReset().mockResolvedValue(null)
  mocks.autoUpdater.on.mockClear()
  mocks.autoUpdater.isUpdaterActive.mockReturnValue(true)
  mocks.autoUpdater.quitAndInstall.mockClear()
  mocks.autoUpdater.autoInstallOnAppQuit = false
  mocks.autoUpdater.disableDifferentialDownload = false
  mocks.app.isPackaged = true
  mocks.app.on.mockClear()
  mocks.app.quit.mockClear()
  nativeMacUpdater.checkForUpdates.mockReset()
  nativeMacUpdater.removeAllListeners()
})

afterEach(() => {
  if (realPlatform) Object.defineProperty(process, 'platform', realPlatform)
  if (realResourcesPath) Object.defineProperty(process, 'resourcesPath', realResourcesPath)
  else delete (process as unknown as { resourcesPath?: string }).resourcesPath
  for (const key of Object.keys(process.env)) delete process.env[key]
  Object.assign(process.env, savedEnv)
  if (resources) rmSync(resources, { recursive: true, force: true })
  resources = ''
})

describe('updater.ts at launch', () => {
  it('a normal packaged build checks its baked feed and never calls setFeedURL', async () => {
    await launch()
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.disableDifferentialDownload).toBe(false)
  })

  it('VIDEORC_UPDATE_BRIDGE=1 alone changes nothing (B5)', async () => {
    await launch({ env: { VIDEORC_UPDATE_BRIDGE: '1' } })
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
  })

  it('the variable with a feed that is not on this computer changes nothing either', async () => {
    await launch({
      env: { VIDEORC_UPDATE_BRIDGE: '1', VIDEORC_UPDATE_FEED_URL: GPUI_FEED }
    })
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
  })

  it('a loopback override alone changes nothing', async () => {
    await launch({ env: { VIDEORC_UPDATE_FEED_URL: 'http://127.0.0.1:9000/' } })
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
  })

  it('a build the release marks reads the GPUI app’s feed, once, with no differential download', async () => {
    await launch({ marker: true, banners: [IMAGE_BANNER] })
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledWith({
      provider: 'generic',
      url: GPUI_FEED
    })
    expect(mocks.autoUpdater.disableDifferentialDownload).toBe(true)
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
  })

  it('a rehearsal (the variable and a loopback feed) reads that feed', async () => {
    await launch({
      env: { VIDEORC_UPDATE_BRIDGE: '1', VIDEORC_UPDATE_FEED_URL: 'http://127.0.0.1:9000/feed' },
      banners: []
    })
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledWith({
      provider: 'generic',
      url: 'http://127.0.0.1:9000/feed/'
    })
  })

  it('an unpackaged build checks nothing, bridge or not', async () => {
    mocks.app.isPackaged = false
    await launch({ marker: true, checks: false })
    expect(mocks.autoUpdater.checkForUpdates).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
  })

  it('on Windows a bridge with the operator pilot configured reads neither feed', async () => {
    // Order in initAutoUpdater: the bridge is decided first and takes the pilot's
    // token out of the environment (the pilot is Electron's Windows feed). The
    // pilot's own startup config then fails for want of its token, so the updater
    // is blocked: no pilot feed, no GPUI feed, no check. Safe, and it means an
    // operator machine carrying the pilot variables does not bridge.
    await launch({
      marker: true,
      platform: 'win32',
      checks: false,
      env: {
        VIDEORC_WINDOWS_PILOT_UPDATE: '1',
        VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN: 'p'.repeat(40)
      }
    })
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.checkForUpdates).not.toHaveBeenCalled()
    expect(process.env.VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN).toBeUndefined()
  })

  it('on Windows without a bridge the operator pilot still pins its own feed', async () => {
    await launch({
      platform: 'win32',
      env: {
        VIDEORC_WINDOWS_PILOT_UPDATE: '1',
        VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN: 'p'.repeat(40)
      }
    })
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledWith({
      provider: 'generic',
      url: 'https://www.videorc.com/api/updates/windows-pilot/'
    })
  })
})

describe('the bridge and HTML banners (plan 260 D17, R3)', () => {
  it('stays on Electron’s feed until main has read the banner list, then hands over', async () => {
    const updater = await launch({ marker: true })
    // The launch check runs before the backend connects: Electron's own feed.
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
    updater.setBridgeBanners([IMAGE_BANNER])
    await vi.waitFor(() => expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(2))
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledWith({
      provider: 'generic',
      url: GPUI_FEED
    })
    expect(mocks.autoUpdater.disableDifferentialDownload).toBe(true)
  })

  it('a banner list that arrives during the launch check hands over once that check settles', async () => {
    let settle: (value: null) => void = () => {}
    mocks.autoUpdater.checkForUpdates.mockImplementationOnce(
      () => new Promise<null>((resolve) => (settle = resolve))
    )
    const updater = await launch({ marker: true })
    // The launch check is still asking Electron's feed.
    updaterEvent('checking-for-update')()
    updater.setBridgeBanners([])
    await new Promise((resolve) => setImmediate(resolve))
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
    updaterEvent('update-not-available')()
    settle(null)
    await vi.waitFor(() => expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(2))
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledWith({
      provider: 'generic',
      url: GPUI_FEED
    })
  })

  it('an install with an HTML banner never reads the GPUI app’s feed', async () => {
    const updater = await launch({ marker: true, banners: [IMAGE_BANNER, HTML_BANNER] })
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
    // A change that still has an HTML banner changes nothing.
    updater.setBridgeBanners([HTML_BANNER])
    await new Promise((resolve) => setImmediate(resolve))
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
    // The last HTML banner deleted: the hand-over starts.
    updater.setBridgeBanners([])
    await vi.waitFor(() => expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(2))
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenCalledWith({
      provider: 'generic',
      url: GPUI_FEED
    })
  })

  it('a banner added after the hand-over moves the next check back to Electron’s feed', async () => {
    const updater = await launch({ marker: true, banners: [] })
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenLastCalledWith({
      provider: 'generic',
      url: GPUI_FEED
    })
    updater.setBridgeBanners([HTML_BANNER])
    updater.registerUpdaterIpc(
      () => null,
      () => false,
      vi.fn()
    )
    const check = await ipcHandler('updates:check')
    await check()
    expect(mocks.autoUpdater.setFeedURL).toHaveBeenLastCalledWith({
      provider: 'generic',
      url: ELECTRON_FEED
    })
  })

  it('hides and restores install when an HTML banner is added and removed after download', async () => {
    const updater = await launch({ marker: true, banners: [], platform: 'win32' })
    const { sendElectronEvent } = await import('./secure-ipc')
    const acquire = vi.fn()
    const webContents = { isDestroyed: () => false }
    updater.registerUpdaterIpc(
      () => ({ webContents }) as BrowserWindow,
      () => false,
      acquire
    )
    const getStatus = await ipcHandler('updates:get-status')
    const downloaded = { phase: 'downloaded', version: '0.40.1' }
    const held = { phase: 'bridge-held', reason: 'html-banner' }
    updaterEvent('update-downloaded')({ version: '0.40.1' })
    expect(await getStatus()).toEqual(downloaded)
    expect(mocks.autoUpdater.autoInstallOnAppQuit).toBe(true)

    updater.setBridgeBanners([HTML_BANNER])
    expect(await getStatus()).toEqual(held)
    expect(sendElectronEvent).toHaveBeenLastCalledWith(webContents, 'app:update-status', held)
    expect(mocks.autoUpdater.autoInstallOnAppQuit).toBe(false)
    const install = await ipcHandler('updates:install')
    await install()
    expect(acquire).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.quitAndInstall).not.toHaveBeenCalled()

    // Deleted again: it installs at the next quit as before.
    updater.setBridgeBanners([])
    expect(await getStatus()).toEqual(downloaded)
    expect(sendElectronEvent).toHaveBeenLastCalledWith(webContents, 'app:update-status', downloaded)
    expect(mocks.autoUpdater.autoInstallOnAppQuit).toBe(true)
  })

  it('does not stage on macOS at download or quit when an HTML banner is added after download', async () => {
    const updater = await launch({ marker: true, banners: [] })
    finishMacDownload()
    expect(nativeMacUpdater.checkForUpdates).not.toHaveBeenCalled()

    updater.setBridgeBanners([HTML_BANNER])
    expect(willQuit()).not.toHaveBeenCalled()
    expect(nativeMacUpdater.checkForUpdates).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.quitAndInstall).not.toHaveBeenCalled()
  })

  it('stages the macOS update once at quit when the HTML banner hold lifts', async () => {
    const updater = await launch({ marker: true, banners: [] })
    finishMacDownload()
    updater.setBridgeBanners([HTML_BANNER])
    updater.setBridgeBanners([])
    expect(mocks.autoUpdater.autoInstallOnAppQuit).toBe(false)
    expect(nativeMacUpdater.checkForUpdates).not.toHaveBeenCalled()

    expect(willQuit()).toHaveBeenCalledOnce()
    expect(willQuit()).toHaveBeenCalledOnce()
    expect(nativeMacUpdater.checkForUpdates).toHaveBeenCalledOnce()
    expect(mocks.app.quit).not.toHaveBeenCalled()
    nativeMacUpdater.emit('update-downloaded')
    await vi.waitFor(() => expect(mocks.app.quit).toHaveBeenCalledOnce())
    expect(willQuit()).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.quitAndInstall).not.toHaveBeenCalled()
  })

  it('uses the normal quit guards before staging a macOS Restart & install', async () => {
    const updater = await launch({ marker: true, banners: [] })
    const lease = { consume: vi.fn(), release: vi.fn(), expiresInMs: 1_000, renew: vi.fn() }
    updater.registerUpdaterIpc(
      () => null,
      () => false,
      vi.fn().mockResolvedValue(lease)
    )
    finishMacDownload()
    const install = await ipcHandler('updates:install')
    await install()
    expect(lease.consume).toHaveBeenCalledOnce()
    expect(mocks.app.quit).toHaveBeenCalledOnce()
    expect(nativeMacUpdater.checkForUpdates).not.toHaveBeenCalled()

    expect(willQuit()).toHaveBeenCalledOnce()
    nativeMacUpdater.emit('update-downloaded')
    await vi.waitFor(() => expect(mocks.autoUpdater.quitAndInstall).toHaveBeenCalledOnce())
  })

  it('refuses a macOS Restart & install if a banner arrives during backend admission', async () => {
    const updater = await launch({ marker: true, banners: [] })
    const lease = {
      consume: vi.fn(async () => updater.setBridgeBanners([HTML_BANNER])),
      release: vi.fn(async () => {}),
      expiresInMs: 1_000,
      renew: vi.fn()
    }
    updater.registerUpdaterIpc(
      () => null,
      () => false,
      vi.fn().mockResolvedValue(lease)
    )
    finishMacDownload()
    const install = await ipcHandler('updates:install')
    await install()
    expect(lease.release).toHaveBeenCalledOnce()
    expect(mocks.app.quit).not.toHaveBeenCalled()
    expect(nativeMacUpdater.checkForUpdates).not.toHaveBeenCalled()
  })

  it('allows the macOS app to quit when Squirrel rejects the update', async () => {
    await launch({ marker: true, banners: [] })
    finishMacDownload()
    expect(willQuit()).toHaveBeenCalledOnce()
    nativeMacUpdater.emit('error', new Error('Signature rejected'))
    await vi.waitFor(() => expect(mocks.app.quit).toHaveBeenCalledOnce())
    expect(willQuit()).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.quitAndInstall).not.toHaveBeenCalled()
  })

  it('keeps eager staging for an Electron update on a held macOS bridge', async () => {
    await launch({ marker: true, banners: [HTML_BANNER] })
    finishMacDownload()
    expect(nativeMacUpdater.checkForUpdates).toHaveBeenCalledOnce()
    expect(willQuit()).not.toHaveBeenCalled()
  })

  it('finishes a GPUI download on hold if the banner list becomes unknown mid-download', async () => {
    const updater = await launch({ marker: true, banners: [] })
    updaterEvent('update-available')({ version: '0.40.1' })
    updaterEvent('download-progress')({ percent: 50 })
    updater.setBridgeBanners(null)
    updaterEvent('update-downloaded')({ version: '0.40.1' })
    expect(updater.updaterDiagnostics().status).toEqual({
      phase: 'bridge-held',
      reason: 'banners-unknown'
    })
    expect(mocks.autoUpdater.autoInstallOnAppQuit).toBe(false)

    updater.setBridgeBanners([IMAGE_BANNER])
    expect(updater.updaterDiagnostics().status).toEqual({ phase: 'downloaded', version: '0.40.1' })
  })

  it('a rehearsal held after the hand-over skips the check, never asking videorc.com', async () => {
    const updater = await launch({
      env: { VIDEORC_UPDATE_BRIDGE: '1', VIDEORC_UPDATE_FEED_URL: 'http://127.0.0.1:9000/' },
      banners: []
    })
    updater.setBridgeBanners([HTML_BANNER])
    updater.registerUpdaterIpc(
      () => null,
      () => false,
      vi.fn()
    )
    const check = await ipcHandler('updates:check')
    await check()
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalledWith({
      provider: 'generic',
      url: ELECTRON_FEED
    })
  })

  it('a build that is not the bridge ignores the banner list', async () => {
    const updater = await launch()
    updater.setBridgeBanners([])
    updater.setBridgeBanners([HTML_BANNER])
    await new Promise((resolve) => setImmediate(resolve))
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1)
  })
})
