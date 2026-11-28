import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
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
async function launch(options: { marker?: boolean; env?: Record<string, string> } = {}) {
  resources = mkdtempSync(join(tmpdir(), 'videorc-updater-resources-'))
  // electron-builder bakes the feed here for an installed build.
  writeFileSync(
    join(resources, 'app-update.yml'),
    'provider: generic\nurl: https://example.invalid/\n'
  )
  if (options.marker) writeFileSync(join(resources, 'bridge-to-gpui'), '')
  setProcess('resourcesPath', resources)
  setProcess('platform', 'darwin')
  for (const key of [
    'VIDEORC_UPDATE_BRIDGE',
    'VIDEORC_UPDATE_FEED_URL',
    'VIDEORC_DISABLE_AUTO_UPDATE'
  ]) {
    delete process.env[key]
  }
  Object.assign(process.env, options.env)
  vi.resetModules()
  const { initAutoUpdater } = await import('./updater')
  initAutoUpdater()
  // The launch check runs as a promise chain.
  await new Promise((resolve) => setTimeout(resolve, 20))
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
  mkdirSync(tmpdir(), { recursive: true })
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
    await launch({ marker: true })
    expect(mocks.autoUpdater.checkForUpdates).not.toHaveBeenCalled()
    expect(mocks.autoUpdater.setFeedURL).not.toHaveBeenCalled()
  })
})
