import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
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
  app: { isPackaged: true, getVersion: () => '0.38.0' }
}))

vi.mock('electron', () => ({
  app: mocks.app,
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
  const { initAutoUpdater } = await import('./updater')
  initAutoUpdater()
  // The launch check runs as a promise chain: wait for it, not for a guess of how
  // long it takes. A launch that must not check has nothing to wait for; let the
  // promises already queued run.
  if (options.checks === false) {
    await new Promise((resolve) => setImmediate(resolve))
  } else {
    await vi.waitFor(() => expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1))
  }
}

beforeEach(() => {
  mocks.autoUpdater.setFeedURL.mockClear()
  mocks.autoUpdater.checkForUpdates.mockReset().mockResolvedValue(null)
  mocks.autoUpdater.on.mockClear()
  mocks.autoUpdater.isUpdaterActive.mockReturnValue(true)
  mocks.autoUpdater.disableDifferentialDownload = false
  mocks.app.isPackaged = true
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
    await launch({ marker: true })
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
      env: { VIDEORC_UPDATE_BRIDGE: '1', VIDEORC_UPDATE_FEED_URL: 'http://127.0.0.1:9000/feed' }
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
