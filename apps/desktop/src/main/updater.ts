import { app, autoUpdater as nativeMacUpdater, net, Notification } from 'electron'
import type { BrowserWindow, Event } from 'electron'
import electronUpdater from 'electron-updater'
import type { NsisUpdater, ProgressInfo, UpdateInfo } from 'electron-updater'

import type { UpdateStatus, UpdaterDiagnostics } from '../shared/backend'
import type { AcquireBackendInterruption } from './interruption-actions'
import {
  checkLinuxUpdateNotice,
  linuxUpdateNoticeSource,
  linuxUpdateNoticeStatus
} from './linux-update-notice'
import { safeConsole } from './safe-console'
import { secureIpcHandle, sendElectronEvent } from './secure-ipc'
import {
  bridgeBannerHold,
  bridgeFeedSelection,
  UPDATE_FEED_URL_ENV,
  updaterFeed
} from './updater-bridge'
import type { BridgeBannerHold, BridgeFeedSelection } from './updater-bridge'
import { UPDATE_FEED_URLS } from './updater-mirror'
import { createAppUpdateConfigGate } from './updater-config-file'
import { installUpdateWithInterruptionLease } from './updater-install'
import { createUpdaterLog } from './updater-log'
import type { UpdaterLogSink } from './updater-log'
import { shouldRetryUpdateOnMirror } from './updater-mirror'
import type { UpdateFeedRoute } from './updater-mirror'
import { createWindowsSignatureVerifier } from './updater-signature'
import {
  BACKGROUND_RECHECK_INTERVAL_MS,
  isMissingUpdateFeedError,
  settleStatusAfterCheck,
  shouldAutoDownload,
  shouldBackgroundRecheck,
  updateReadyNotification,
  updateStatusFromEvent
} from './updater-status'
import {
  accountPilotUpdaterConfig,
  consumeWindowsUpdaterStartupConfig,
  isWindowsPilotUpdateGrant,
  shouldProbeAccountPilotFeed,
  WINDOWS_PILOT_UPDATE_URL
} from './windows-pilot-update'
import type { PublicFeedOutcome } from './windows-pilot-update'

const { autoUpdater } = electronUpdater

// One shared electron-updater singleton drives two flows:
//   • a silent background check on every launch (default for packaged builds;
//     opt out via VIDEORC_DISABLE_AUTO_UPDATE=1) that downloads and applies on
//     the NEXT quit (autoInstallOnAppQuit), so a recording is never cut off; and
//   • a manual "Check for updates / Download / Restart & install" button in
//     Settings → About & updates, driven over IPC.
//
// Both flows download explicitly (autoDownload = false) and share one cached
// UpdateStatus that is pushed to the renderer on every transition. The feed
// itself lives at electron-builder.yml's `publish.url`; until videorc-web serves
// it, checks resolve to `error`/`not-available` and the UI degrades gracefully.

type MainWindowGetter = () => BrowserWindow | null
type CaptureInstallBlockedGetter = () => boolean

let currentStatus: UpdateStatus = { phase: 'idle' }
let getMainWindow: MainWindowGetter = () => null
// Whether a recording or a livestream is running (or unconfirmed): the same
// guard that blocks install also keeps the OS banner off a capture.
let captureActive: CaptureInstallBlockedGetter = () => false
let listenersAttached = false
let updaterConfigurationBlocked = false
let feedRoute: UpdateFeedRoute = 'primary'
// Operator pilot mode (env token) pins every check to the pilot feed.
let pilotFeedActive = false
// The bridge build (plan 260 S5.5, updater-bridge.ts) reads the GPUI app's feed
// instead of Electron's, so its updates install the GPUI app. Null otherwise. The
// release's marker file makes a build the bridge; the environment does so only for
// a rehearsal, and then reads only a feed on this computer (a loopback address).
let bridgeFeed: BridgeFeedSelection | null = null
// Plan 260 D17 (R3): the bridge hands an install over only once main has read its
// banner list and it has no HTML banner. Until then the bridge build reads
// Electron's feed like any other build (updater-bridge.ts, bridgeBannerHold).
let bridgeHold: BridgeBannerHold = 'unknown'
// Whether autoUpdater currently points at the GPUI app's feed.
let bridgeFeedApplied = false
let checkingGpuiFeed = false
// Keep the staged GPUI version so it can become installable again when the hold lifts.
let downloadedGpuiVersion: string | null = null
let macBridgeQuit: 'idle' | 'staging' | 'continuing' = 'idle'
let restartAfterMacBridgeQuit = false
let macBridgeCheckPending = false
let macBridgeDownloadPending = false
// electron-updater retains its last available update across unsuccessful checks.
let macBridgeAvailableFromGpuiFeed = false
const MAC_BRIDGE_STAGE_TIMEOUT_MS = 60_000
// The background check, so the hand-over can start as soon as the hold lifts,
// and whether that recheck waits for a check still running (the launch check,
// held, may still be asking Electron's feed when the banner list arrives).
let runBackgroundCheck: (() => void) | null = null
let bridgeRecheckPending = false
// Signed-in Windows installs: the current check moved to the pilot feed with a
// short-lived account token. Every check starts on the public feed again.
let accountPilotActive = false
let probingAccountPilot = false
let requestAccountPilotGrant: (() => Promise<unknown>) | null = null
// Linux never runs electron-updater: it only learns from videorc.com that a
// newer release exists (linux-update-notice.ts). Null when the check must not
// run (a dev build without a local endpoint).
const linuxNoticeSource =
  process.platform === 'linux' ? linuxUpdateNoticeSource(process.env, app.isPackaged) : null
let linuxNoticeInFlight: Promise<UpdateStatus> | null = null
// Every updater line (electron-updater's own and ours) is kept for the
// support bundle and handed to a sink; main points the sink at backend.log
// (updater-log.ts). Until then it goes to the console.
const updaterLog = createUpdaterLog({ sink: consoleUpdaterLogSink })

function consoleUpdaterLogSink(level: 'info' | 'warn' | 'error', message: string): void {
  const line = `[auto-update] ${message}`
  if (level === 'error') safeConsole.error(line)
  else if (level === 'warn') safeConsole.warn(line)
  else safeConsole.log(line)
}

/** Status and recent lines for runtimeInfo.updater (the support bundle). */
export function updaterDiagnostics(): UpdaterDiagnostics {
  return { status: currentStatus, recentEvents: updaterLog.snapshot() }
}

// Windows feeds live on object storage that answers a multi-range request
// with the whole file, so every differential attempt failed ("multipart/
// byteranges is expected") and fell back to the full installer after two
// extra block-map fetches. Go straight to the full download there.
const differentialDownloadDisabled = process.platform === 'win32'

// A dev or --dir package has no app-update.yml, so only a pinned feed can be
// checked there (updater-config-file.ts).
const allowsUpdateCheck = createAppUpdateConfigGate({
  resourcesPath: process.resourcesPath,
  log: (message) => updaterLog.info(message)
})

// The feed a check reads: the GPUI app's on the bridge build, Electron's on
// every other build.
// On the bridge build it follows the feed applied for the current check
// (applyBridgeHold), so a mirror fallback in the middle of a check or a download
// never crosses from one app's feed to the other's.
function feedUrls(): Record<UpdateFeedRoute, string> {
  return updaterFeed(bridgeFeed, pilotFeedActive, bridgeFeedApplied ? 'free' : 'held').urls
}

// A downloaded GPUI app never installs while the install is held.
function gpuiInstallHeld(): boolean {
  return downloadedGpuiVersion !== null && bridgeHold !== 'free'
}

function isMacBridge(): boolean {
  return process.platform === 'darwin' && bridgeFeed !== null
}

function hasDownloadedMacBridgeUpdate(): boolean {
  return isMacBridge() && downloadedGpuiVersion !== null
}

function syncInstallOnQuit(): void {
  // MacUpdater reads this after dispatching update-downloaded. Once Squirrel
  // stages an update, changing the flag cannot stop an install on termination.
  const deferToMacQuit =
    isMacBridge() && (macBridgeAvailableFromGpuiFeed || downloadedGpuiVersion !== null)
  autoUpdater.autoInstallOnAppQuit = !deferToMacQuit && !gpuiInstallHeld()
}

async function stageMacBridgeUpdate(): Promise<void> {
  let cleanup = (): void => {}
  try {
    await new Promise<void>((resolve, reject) => {
      const staged = (): void => resolve()
      const noUpdate = (): void => reject(new Error('Squirrel did not find the downloaded update.'))
      const timeout = setTimeout(
        () => reject(new Error('Squirrel staging timed out.')),
        MAC_BRIDGE_STAGE_TIMEOUT_MS
      )
      cleanup = () => {
        clearTimeout(timeout)
        nativeMacUpdater.removeListener('update-downloaded', staged)
        nativeMacUpdater.removeListener('update-not-available', noUpdate)
        nativeMacUpdater.removeListener('error', reject)
      }
      nativeMacUpdater.once('update-downloaded', staged)
      nativeMacUpdater.once('update-not-available', noUpdate)
      nativeMacUpdater.once('error', reject)
      // MacUpdater has already configured Squirrel's loopback feed for the ZIP.
      nativeMacUpdater.checkForUpdates()
    })
  } finally {
    cleanup()
  }
}

async function finishMacBridgeQuit(): Promise<void> {
  try {
    await stageMacBridgeUpdate()
    macBridgeQuit = 'continuing'
    if (restartAfterMacBridgeQuit) {
      autoUpdater.quitAndInstall()
      return
    }
  } catch (error) {
    updaterLog.warn(`Could not stage the GPUI update at quit: ${errorMessage(error)}`)
  }
  macBridgeQuit = 'continuing'
  app.quit()
}

function stageMacBridgeUpdateOnQuit(event: Event): void {
  if (macBridgeQuit === 'staging') {
    event.preventDefault()
    return
  }
  if (
    event.defaultPrevented ||
    macBridgeQuit !== 'idle' ||
    !hasDownloadedMacBridgeUpdate() ||
    gpuiInstallHeld()
  ) {
    return
  }
  // will-quit runs after the app's before-quit guards and after its windows close.
  event.preventDefault()
  macBridgeQuit = 'staging'
  void finishMacBridgeQuit()
}

function setDownloadedStatus(version: string): void {
  setStatus(
    gpuiInstallHeld()
      ? { phase: 'bridge-held', reason: bridgeHold === 'held' ? 'html-banner' : 'banners-unknown' }
      : updateStatusFromEvent({ type: 'downloaded', version })
  )
}

// At the start of every check on the bridge build: point autoUpdater at the GPUI
// app's feed when the install is free, back at Electron's when it is held.
// `false` skips the check: a rehearsal (a feed on this computer) that is held
// after it was free never falls back to videorc.com.
function applyBridgeHold(): boolean {
  checkingGpuiFeed = false
  if (!bridgeFeed) {
    return true
  }
  const free = bridgeHold === 'free'
  if (free && !bridgeFeedApplied) {
    autoUpdater.setFeedURL({ provider: 'generic', url: bridgeFeed.urls.primary })
    feedRoute = 'primary'
    // The GPUI app's releases are not Electron's: a differential download would
    // diff against the wrong blockmap.
    autoUpdater.disableDifferentialDownload = true
    bridgeFeedApplied = true
    updaterLog.info(
      `bridge build (${bridgeFeed.source}): no HTML banner, updates come from the GPUI app's feed ` +
        `${bridgeFeed.urls.primary}${bridgeFeed.local ? ' (on this computer)' : ''}`
    )
  } else if (!free && bridgeFeedApplied) {
    if (bridgeFeed.local) {
      updaterLog.info('bridge rehearsal: held by an HTML banner; this check is skipped')
      return false
    }
    autoUpdater.setFeedURL({ provider: 'generic', url: UPDATE_FEED_URLS.primary })
    feedRoute = 'primary'
    autoUpdater.disableDifferentialDownload = differentialDownloadDisabled
    bridgeFeedApplied = false
    updaterLog.info("bridge build: held by an HTML banner, back on Electron's feed")
  }
  checkingGpuiFeed = free
  return true
}

/**
 * Main's banner list (plan 260 D17, R3): the bridge build hands an install over
 * to the GPUI app only when the list is read and has no HTML banner. `null`
 * while it isn't known. A no-op on every build but the bridge.
 */
export function setBridgeBanners(banners: readonly { kind?: string }[] | null): void {
  const next = bridgeBannerHold(banners)
  if (next === bridgeHold) {
    return
  }
  const was = bridgeHold
  bridgeHold = next
  syncInstallOnQuit()
  if (!bridgeFeed) {
    return
  }
  updaterLog.info(
    next === 'free'
      ? "bridge build: this install has no HTML banner, so it moves to the GPUI app's feed"
      : next === 'held'
        ? "bridge build: this install has an HTML banner, so it stays on Electron's feed"
        : 'bridge build: the banner list is not known'
  )
  if (downloadedGpuiVersion !== null) {
    setDownloadedStatus(downloadedGpuiVersion)
    return
  }
  // The launch check ran held (the backend connects after it): check again now,
  // or as soon as the check still running settles.
  if (next === 'free' && was !== 'free' && runBackgroundCheck) {
    if (!macBridgeCheckBlocked() && shouldBackgroundRecheck(currentStatus)) {
      runBackgroundCheck()
    } else {
      bridgeRecheckPending = true
    }
  }
}

// After a background check: the hand-over recheck that waited for it.
function runPendingBridgeRecheck(): void {
  if (!bridgeRecheckPending) {
    return
  }
  bridgeRecheckPending = false
  if (
    runBackgroundCheck &&
    bridgeHold === 'free' &&
    !bridgeFeedApplied &&
    shouldBackgroundRecheck(currentStatus)
  ) {
    runBackgroundCheck()
  }
}

// A feed pinned in code needs no app-update.yml next to the app.
function feedPinned(): boolean {
  return updaterFeed(bridgeFeed, pilotFeedActive).pinned
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

// A caught updater failure becomes the benign 'unsupported' state when it is
// just an unpublished feed (no channel for this platform yet); otherwise it is
// a real, user-facing error.
function setStatusFromUpdaterError(message: string): void {
  setStatus(
    updateStatusFromEvent(
      isMissingUpdateFeedError(message)
        ? process.platform === 'win32'
          ? { type: 'unsupported', reason: 'windows-feed-unpublished' }
          : { type: 'unsupported' }
        : { type: 'error', message }
    )
  )
}

function setStatus(next: UpdateStatus): void {
  currentStatus = next
  const window = getMainWindow()
  if (window && !window.webContents.isDestroyed()) {
    sendElectronEvent(window.webContents, 'app:update-status', next)
  }
}

// The feed baked into the build is the primary route, so it needs no
// setFeedURL until the first fallback has moved the updater off it.
function switchFeedRoute(route: UpdateFeedRoute): void {
  if (pilotFeedActive || accountPilotActive || feedRoute === route) {
    return
  }
  autoUpdater.setFeedURL({ provider: 'generic', url: feedUrls()[route] })
  feedRoute = route
}

function retriesOnMirror(error: unknown): boolean {
  return shouldRetryUpdateOnMirror({
    message: errorMessage(error),
    pilot: pilotFeedActive || accountPilotActive,
    route: feedRoute
  })
}

// Every check starts on the primary route and falls back to the mirror once
// when the primary fails in transport (a blocked storage origin). If the
// mirror fails too, the primary's error is the one worth reporting.
async function checkForUpdatesWithMirrorFallback(): Promise<void> {
  switchFeedRoute('primary')
  try {
    await autoUpdater.checkForUpdates()
  } catch (error) {
    if (!retriesOnMirror(error)) {
      throw error
    }
    updaterLog.warn(`primary feed failed (${errorMessage(error)}), retrying mirror`)
    switchFeedRoute('mirror')
    try {
      await autoUpdater.checkForUpdates()
    } catch (mirrorError) {
      updaterLog.warn(`mirror feed failed: ${errorMessage(mirrorError)}`)
      throw error
    }
  }
}

function leaveAccountPilotFeed(): void {
  if (!accountPilotActive) {
    return
  }
  accountPilotActive = false
  autoUpdater.requestHeaders = null
  autoUpdater.disableDifferentialDownload = differentialDownloadDisabled
  autoUpdater.setFeedURL({ provider: 'generic', url: feedUrls().primary })
  feedRoute = 'primary'
}

// Returns a fresh pilot bearer for this signed-in install, or null when the
// account is signed out, the pilot is closed, or the backend is unavailable.
async function accountPilotRequestHeaders(): Promise<Record<string, string> | null> {
  if (!requestAccountPilotGrant) {
    return null
  }
  try {
    const grant = await requestAccountPilotGrant()
    return isWindowsPilotUpdateGrant(grant) ? accountPilotUpdaterConfig(grant).requestHeaders : null
  } catch (error) {
    updaterLog.warn(`Windows pilot access unavailable: ${errorMessage(error)}`)
    return null
  }
}

async function enterAccountPilotFeed(): Promise<boolean> {
  const requestHeaders = await accountPilotRequestHeaders()
  if (!requestHeaders) {
    return false
  }
  // The bearer stays on the branded proxy: the pilot route streams bytes and
  // the full downloader never follows a cross-origin redirect with it.
  autoUpdater.setFeedURL({ provider: 'generic', url: WINDOWS_PILOT_UPDATE_URL })
  autoUpdater.requestHeaders = requestHeaders
  autoUpdater.disableDifferentialDownload = true
  accountPilotActive = true
  return true
}

function publicFeedOutcome(error: unknown): PublicFeedOutcome {
  if (error) {
    return isMissingUpdateFeedError(errorMessage(error)) ? 'missing-feed' : 'failed'
  }
  return currentStatus.phase === 'available' ? 'available' : 'not-available'
}

function macBridgeCheckBlocked(): boolean {
  return macBridgeCheckPending || macBridgeDownloadPending || macBridgeQuit !== 'idle'
}

async function checkForUpdatesOnAllFeeds(): Promise<void> {
  if (macBridgeCheckBlocked()) return
  macBridgeCheckPending = isMacBridge()
  try {
    await checkForUpdatesOnSelectedFeed()
  } finally {
    macBridgeCheckPending = false
  }
}

// Public feed first (with its mirror fallback). A signed-in Windows install
// then consults the pilot feed when public has nothing for it; a pilot failure
// restores the public outcome instead of surfacing a pilot-only error.
async function checkForUpdatesOnSelectedFeed(): Promise<void> {
  if (!applyBridgeHold()) {
    setStatus(updateStatusFromEvent({ type: 'not-available', currentVersion: app.getVersion() }))
    return
  }
  leaveAccountPilotFeed()
  let publicError: unknown = null
  try {
    await checkForUpdatesWithMirrorFallback()
  } catch (error) {
    publicError = error
  }
  if (
    shouldProbeAccountPilotFeed({
      operatorPilot: pilotFeedActive,
      platform: process.platform,
      publicOutcome: publicFeedOutcome(publicError)
    }) &&
    (await enterAccountPilotFeed())
  ) {
    const publicStatus = currentStatus
    probingAccountPilot = true
    try {
      await autoUpdater.checkForUpdates()
      return
    } catch (error) {
      updaterLog.warn(`Windows pilot feed check failed: ${errorMessage(error)}`)
      leaveAccountPilotFeed()
      setStatus(publicStatus)
    } finally {
      probingAccountPilot = false
    }
  }
  if (publicError) {
    throw publicError
  }
}

// A download is bound to the update info of the route that was checked, so a
// fallback re-checks on the mirror before downloading from it.
async function downloadUpdateWithMirrorFallback(): Promise<void> {
  if (macBridgeDownloadPending || macBridgeQuit !== 'idle') return
  // Keep the Mac bridge feed choice stable until update-downloaded identifies
  // the archive Squirrel would install. Mirror retries stay on that feed.
  macBridgeDownloadPending = isMacBridge()
  try {
    await downloadUpdateFromSelectedFeed()
  } finally {
    macBridgeDownloadPending = false
  }
}

async function downloadUpdateFromSelectedFeed(): Promise<void> {
  if (accountPilotActive) {
    // The pilot bearer is short-lived; a manual download can come long after
    // the check that found the update.
    const requestHeaders = await accountPilotRequestHeaders()
    if (!requestHeaders) {
      leaveAccountPilotFeed()
      throw new Error('Windows pilot update access ended. Check for updates again.')
    }
    autoUpdater.requestHeaders = requestHeaders
  }
  try {
    await autoUpdater.downloadUpdate()
  } catch (error) {
    if (!retriesOnMirror(error)) {
      throw error
    }
    updaterLog.warn(`primary download failed (${errorMessage(error)}), retrying mirror`)
    switchFeedRoute('mirror')
    try {
      await autoUpdater.checkForUpdates()
      await autoUpdater.downloadUpdate()
    } catch (mirrorError) {
      updaterLog.warn(`mirror download failed: ${errorMessage(mirrorError)}`)
      throw error
    }
  }
}

// One Linux check at a time; a manual check during a background one joins it.
function checkLinuxNotice(): Promise<UpdateStatus> {
  if (!linuxNoticeSource) {
    setStatus(updateStatusFromEvent({ type: 'unsupported' }))
    return Promise.resolve(currentStatus)
  }
  const sourceUrl = linuxNoticeSource
  linuxNoticeInFlight ??= (async () => {
    setStatus(updateStatusFromEvent({ type: 'checking' }))
    const runningVersion = app.getVersion()
    const check = await checkLinuxUpdateNotice({
      sourceUrl,
      runningVersion,
      fetchImpl: (url, init) => net.fetch(url, init)
    })
    updaterLog.info(`Linux version check: ${JSON.stringify(check)}`)
    setStatus(linuxUpdateNoticeStatus(check, runningVersion))
    return currentStatus
  })().finally(() => {
    linuxNoticeInFlight = null
  })
  return linuxNoticeInFlight
}

// Launch check plus the same interval re-check as the other platforms.
// VIDEORC_DISABLE_AUTO_UPDATE=1 turns off the background checks here too.
function initLinuxUpdateNotice(): void {
  if (!linuxNoticeSource) {
    return
  }
  if (process.env.VIDEORC_DISABLE_AUTO_UPDATE === '1') {
    setStatus(updateStatusFromEvent({ type: 'unsupported', reason: 'linux-version-unknown' }))
    return
  }
  void checkLinuxNotice()
  const recheckTimer = setInterval(() => {
    if (shouldBackgroundRecheck(currentStatus)) {
      void checkLinuxNotice()
    }
  }, BACKGROUND_RECHECK_INTERVAL_MS)
  recheckTimer.unref?.()
}

// Attach the autoUpdater event → UpdateStatus mapping exactly once. Safe to call
// from both initAutoUpdater (background) and registerUpdaterIpc (manual).
function attachUpdaterListeners(): void {
  if (listenersAttached) {
    return
  }
  listenersAttached = true

  autoUpdater.logger = updaterLog
  if (process.platform === 'win32') {
    // electron-updater's own check gives PowerShell 20 s, which a busy machine
    // misses on a 200 MB installer (updater-signature.ts).
    const nsisUpdater = autoUpdater as NsisUpdater
    nsisUpdater.verifyUpdateCodeSignature = createWindowsSignatureVerifier({
      log: {
        info: (message) => updaterLog.info(message),
        warn: (message) => updaterLog.warn(message)
      }
    })
    autoUpdater.disableDifferentialDownload = differentialDownloadDisabled
  }

  // Manual + background both drive download explicitly.
  autoUpdater.autoDownload = false
  syncInstallOnQuit()
  if (isMacBridge()) app.on('will-quit', stageMacBridgeUpdateOnQuit)

  autoUpdater.on('checking-for-update', () =>
    setStatus(updateStatusFromEvent({ type: 'checking' }))
  )
  autoUpdater.on('update-available', (info: UpdateInfo) => {
    if (isMacBridge()) {
      macBridgeAvailableFromGpuiFeed = checkingGpuiFeed
      syncInstallOnQuit()
    }
    setStatus(updateStatusFromEvent({ type: 'available', version: info.version }))
  })
  autoUpdater.on('update-not-available', () => {
    setStatus(updateStatusFromEvent({ type: 'not-available', currentVersion: app.getVersion() }))
  })
  autoUpdater.on('download-progress', (progress: ProgressInfo) => {
    setStatus(updateStatusFromEvent({ type: 'progress', percent: progress.percent }))
  })
  autoUpdater.on('update-downloaded', (info: UpdateInfo) => {
    const fromGpuiFeed = isMacBridge() ? macBridgeAvailableFromGpuiFeed : checkingGpuiFeed
    downloadedGpuiVersion = fromGpuiFeed ? info.version : null
    syncInstallOnQuit()
    setDownloadedStatus(info.version)
    if (gpuiInstallHeld()) {
      updaterLog.info(`${info.version} downloaded; installation is on hold.`)
      return
    }
    updaterLog.info(`${info.version} downloaded; ready to install.`)
    // Non-blocking heads-up for the background flow (the user may not be in
    // Settings). Accurate for the manual flow too — they can restart now or it
    // applies on the next quit. Never during a capture (plan 174 I-20).
    const notice = updateReadyNotification(info.version, captureActive())
    if (notice && Notification.isSupported()) {
      new Notification({ ...notice, silent: true }).show()
    }
  })
  autoUpdater.on('error', (error) => {
    const message = errorMessage(error)
    // Update failures are non-fatal.
    updaterLog.warn(`error: ${message}`)
    // A failed pilot probe restores the public outcome; never flash its error.
    if (probingAccountPilot) {
      return
    }
    // A primary transport failure is about to be retried on the mirror; the
    // caller reports the outcome, so the UI never flashes an error in between.
    if (retriesOnMirror(error)) {
      return
    }
    setStatusFromUpdaterError(message)
  })
}

// Background auto-update for packaged, signed builds — ON by default since
// 0.9.10 (the feed has been live and verified since 0.9.0; the old opt-in flag
// dated from before it shipped, so users had to find Settings → Check for
// updates by hand). Every launch checks, downloads in the background, and
// applies on the NEXT quit — never a forced restart, so a recording is never
// cut off; the sidebar chip and Settings reflect the same shared status.
// Escape hatch: VIDEORC_DISABLE_AUTO_UPDATE=1.
export function initAutoUpdater(
  options: {
    requestWindowsPilotUpdateGrant?: () => Promise<unknown>
    /** Where updater lines go besides the bundle ring (main: backend.log). */
    log?: UpdaterLogSink
  } = {}
): void {
  if (options.log) {
    updaterLog.setSink(options.log)
  }
  if (process.platform === 'linux') {
    delete process.env.VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN
    initLinuxUpdateNotice()
    return
  }
  if (!app.isPackaged) {
    delete process.env.VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN
    return
  }

  // The bridge build reads the GPUI feed only: no operator pilot, no account
  // grant (they are Electron's Windows alpha feed). The environment alone never
  // makes a bridge: it counts only with a loopback feed override, and then reads
  // that local feed, never the production one.
  bridgeFeed = bridgeFeedSelection({ env: process.env, resourcesPath: process.resourcesPath })
  if (bridgeFeed) {
    delete process.env.VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN
  }

  let backgroundUpdatesDisabled: boolean
  try {
    const startup = consumeWindowsUpdaterStartupConfig(process.env, process.platform)
    backgroundUpdatesDisabled = startup.backgroundUpdatesDisabled
    const pilot = startup.pilot
    if (pilot) {
      autoUpdater.setFeedURL({ provider: 'generic', url: pilot.url })
      pilotFeedActive = true
      autoUpdater.requestHeaders = pilot.requestHeaders
      // Keep the operator bearer on the branded proxy. electron-updater's
      // differential downloader follows redirects without cross-origin header
      // stripping, so pilot mode always uses the normal full downloader.
      autoUpdater.disableDifferentialDownload = pilot.disableDifferentialDownload
    }
  } catch (error) {
    updaterConfigurationBlocked = true
    updaterLog.warn(`pilot configuration blocked: ${errorMessage(error)}`)
    setStatus(updateStatusFromEvent({ type: 'unsupported' }))
    return
  }

  if (bridgeFeed) {
    // The feed is chosen at each check (applyBridgeHold): the GPUI app's once
    // main has read the banner list and it has no HTML banner, Electron's until
    // then.
    updaterLog.info(
      `bridge build (${bridgeFeed.source}): hands over to the GPUI app's feed ` +
        `${bridgeFeed.urls.primary}${bridgeFeed.local ? ' (on this computer)' : ''} ` +
        'once this install has no HTML banner'
    )
    if (bridgeFeed.ignoredOverride) {
      updaterLog.warn(`${UPDATE_FEED_URL_ENV} is not a feed on this computer; ignored`)
    }
  }

  // Operator mode already pins the pilot feed; otherwise a signed-in Windows
  // install may follow it (manual checks included). The bridge build has none.
  if (process.platform === 'win32' && !pilotFeedActive && !bridgeFeed) {
    requestAccountPilotGrant = options.requestWindowsPilotUpdateGrant ?? null
  }

  // An inactive updater (an AppImage without APPIMAGE, a snap) never checks,
  // so Settings must not promise background updates.
  if (!autoUpdater.isUpdaterActive()) {
    setStatus(updateStatusFromEvent({ type: 'unsupported' }))
    return
  }

  if (!allowsUpdateCheck(feedPinned())) {
    setStatus(updateStatusFromEvent({ type: 'unsupported' }))
    return
  }

  // The opt-out suppresses only silent checks. Pilot feed routing and bearer
  // ownership still apply to the packaged app's explicit manual update flow.
  if (backgroundUpdatesDisabled) return

  attachUpdaterListeners()

  // autoDownload is off, so kick the download ourselves when an update is found.
  autoUpdater.on('update-available', () => {
    void downloadUpdateWithMirrorFallback().catch((error) => {
      const message = errorMessage(error)
      updaterLog.warn(`background download failed: ${message}`)
      setStatusFromUpdaterError(message)
    })
  })

  const backgroundCheck = (): void => {
    void checkForUpdatesOnAllFeeds()
      .catch((error) => {
        const message = errorMessage(error)
        updaterLog.warn(`check failed: ${message}`)
        setStatusFromUpdaterError(message)
      })
      .finally(runPendingBridgeRecheck)
  }

  runBackgroundCheck = backgroundCheck
  backgroundCheck()

  // The launch check alone misses every release shipped while the app stays
  // open — the sidebar chip never appeared until a full relaunch and the user
  // had to check manually in Settings. Re-check on an interval from settled
  // states so a running app surfaces new releases on its own.
  const recheckTimer = setInterval(() => {
    if (shouldBackgroundRecheck(currentStatus)) {
      backgroundCheck()
    }
  }, BACKGROUND_RECHECK_INTERVAL_MS)
  // Don't let the timer keep the process alive after the app quits.
  recheckTimer.unref?.()
}

// Wire the manual update controls (Settings → About & updates). A manual check
// works whenever the app is packaged (explicit user intent) and does NOT require
// VIDEORC_DISABLE_AUTO_UPDATE — that flag only gates the silent background check.
export function registerUpdaterIpc(
  mainWindowGetter: MainWindowGetter,
  captureInstallBlocked: CaptureInstallBlockedGetter,
  acquireInterruption: (
    reason: string,
    action: 'update-install'
  ) => ReturnType<AcquireBackendInterruption>
): void {
  getMainWindow = mainWindowGetter
  captureActive = captureInstallBlocked
  if (process.platform === 'linux') {
    registerLinuxUpdaterIpc()
    return
  }
  if (!updaterConfigurationBlocked) {
    attachUpdaterListeners()
  }

  secureIpcHandle('updates:get-status', () => currentStatus)

  secureIpcHandle('updates:check', async (): Promise<UpdateStatus> => {
    if (macBridgeCheckBlocked()) return currentStatus
    if (!app.isPackaged || updaterConfigurationBlocked || !allowsUpdateCheck(feedPinned())) {
      setStatus(updateStatusFromEvent({ type: 'unsupported' }))
      return currentStatus
    }
    try {
      setStatus(updateStatusFromEvent({ type: 'checking' }))
      await checkForUpdatesOnAllFeeds()
      setStatus(settleStatusAfterCheck(currentStatus))
      // The events above have set the truth by the time checkForUpdates resolves.
      // If an update is available, start downloading immediately for a one-click
      // feel; progress + downloaded states flow through the listeners.
      if (shouldAutoDownload(currentStatus)) {
        void downloadUpdateWithMirrorFallback().catch((error) => {
          setStatus(updateStatusFromEvent({ type: 'error', message: errorMessage(error) }))
        })
      }
      return currentStatus
    } catch (error) {
      const message = errorMessage(error)
      updaterLog.warn(`check failed: ${message}`)
      setStatusFromUpdaterError(message)
      return currentStatus
    }
  })

  secureIpcHandle('updates:download', async (): Promise<UpdateStatus> => {
    if (isMacBridge() && macBridgeCheckBlocked()) return currentStatus
    if (!app.isPackaged || updaterConfigurationBlocked || !allowsUpdateCheck(feedPinned())) {
      setStatus(updateStatusFromEvent({ type: 'unsupported' }))
      return currentStatus
    }
    try {
      await downloadUpdateWithMirrorFallback()
      return currentStatus
    } catch (error) {
      const message = errorMessage(error)
      setStatusFromUpdaterError(message)
      return currentStatus
    }
  })

  // Quit, install, and relaunch. The renderer MUST block this while a capture is
  // live — never interrupt a recording.
  secureIpcHandle('updates:install', async () => {
    if (!app.isPackaged || updaterConfigurationBlocked) {
      return
    }
    if (gpuiInstallHeld()) {
      updaterLog.warn(
        'install refused: the downloaded update is the GPUI app and this install has an HTML banner'
      )
      return
    }
    try {
      const admission = await installUpdateWithInterruptionLease(
        captureInstallBlocked,
        () => acquireInterruption('Installing a downloaded Videorc update.', 'update-install'),
        () => {
          if (hasDownloadedMacBridgeUpdate() || macBridgeAvailableFromGpuiFeed) {
            if (!hasDownloadedMacBridgeUpdate())
              throw new Error('GPUI update is still downloading.')
            // The banner list can change while waiting for backend admission.
            if (gpuiInstallHeld())
              throw new Error('GPUI bridge hold started during install admission.')
            restartAfterMacBridgeQuit = true
            app.quit()
          } else {
            autoUpdater.quitAndInstall()
          }
        }
      )
      if (admission !== 'installing') {
        updaterLog.warn('install deferred because capture is active, starting, or unconfirmed.')
      }
    } catch (error) {
      // Admission transport failures are fail-closed: never quit on a guess.
      updaterLog.warn(`install admission failed: ${errorMessage(error)}`)
    }
  })
}

// Linux: Check for updates asks videorc.com; there is nothing to download or
// install in the app, so those two never touch electron-updater.
function registerLinuxUpdaterIpc(): void {
  secureIpcHandle('updates:get-status', () => currentStatus)
  secureIpcHandle('updates:check', () => checkLinuxNotice())
  secureIpcHandle('updates:download', () => currentStatus)
  secureIpcHandle('updates:install', () => undefined)
}
