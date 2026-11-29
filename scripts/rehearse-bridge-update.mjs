#!/usr/bin/env node
// rehearse:bridge-update: the bridge build, end to end, on this computer (plan 260
// S5.2, E2). Nothing is published and nothing leaves 127.0.0.1.
//
// The real apps/desktop updater.ts (with the real electron-updater) is bundled
// next to a tiny main process and run in a scratch copy of Electron whose
// executable is not called "electron", so `app.isPackaged` is true. The copy's
// resources hold what an installed build's do: an app-update.yml baked with
// "Electron's feed" (a fake on this computer), and, for a bridge, the marker file
// the bridge release's packaging will add. A second fake stands in for the GPUI
// app's feed and serves a real GPUI app bundle as the update.
//
//   marker          marker file + a loopback feed override: asks the GPUI feed,
//                   downloads the GPUI app's archive; never asks Electron's feed.
//   rehearsal       the rehearsal variable + a loopback feed: the same.
//   plain           no marker, the override pointing at the GPUI feed: still asks
//                   only Electron's feed, never the GPUI one.
//   variable-alone  the rehearsal variable and nothing else: Electron's feed only.
//   html-banner     the marker, a loopback feed override, and an HTML banner in the
//                   install (plan 260 D17, R3): Electron's feed only, never the GPUI one.
//
// What it cannot show: Squirrel.Mac's swap. It needs the new app signed by the same
// team as the running one, and these are ad-hoc builds. The download, its SHA-512
// and size check (electron-updater's own), and the archive holding the GPUI app
// are shown; the hand-off's result is reported as it is. The swap is S5.0's
// crossover on a signed pair.
//
// Usage: node scripts/rehearse-bridge-update.mjs [--scenario <name>]
//          [--electron <Electron.app>] [--gpui-app <bundle>]
// Evidence: $VIDEORC_SMOKE_OUTPUT_DIR (default <repo>/output/bridge-rehearsal).
import { execFileSync, spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from 'node:fs'
import { homedir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'
import { createInterface } from 'node:readline'

import { repoRoot, stopProcess } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { bridgeConstants, judge, scenarioBanners, SCENARIOS } from './lib/bridge-rehearsal.mjs'
import { sha512Base64, startFakeUpdateFeed } from './lib/fake-update-feed.mjs'
import {
  bundleUpdater,
  plistValue as plist,
  syntheticElectronCopy
} from './lib/synthetic-electron.mjs'

if (process.platform !== 'darwin') {
  throw new Error('The bridge rehearsal runs on macOS (a copy of Electron.app).')
}

const argv = process.argv.slice(2)
const flag = (name, fallback) => {
  const at = argv.indexOf(name)
  return at >= 0 ? argv[at + 1] : fallback
}
const desktop = join(repoRoot, 'apps', 'desktop')
const electronApp = resolve(
  flag('--electron', join(desktop, 'node_modules', 'electron', 'dist', 'Electron.app'))
)
const gpuiApp = resolve(flag('--gpui-app', join(homedir(), 'Applications', 'Videorc GPUI.app')))
const only = flag('--scenario', null)
if (only && !SCENARIOS[only]) {
  throw new Error(`unknown scenario ${only}; one of ${Object.keys(SCENARIOS).join(', ')}`)
}
for (const [path, what] of [
  [electronApp, 'Electron.app (pnpm install in apps/desktop); pass --electron'],
  [gpuiApp, 'a GPUI app bundle; pass --gpui-app']
]) {
  if (!existsSync(join(path, 'Contents', 'Info.plist'))) throw new Error(`${path} is not ${what}`)
}

const outputRoot = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(repoRoot, 'output', 'bridge-rehearsal')
)
mkdirSync(outputRoot, { recursive: true })
const output = mkdtempSync(join(outputRoot, 'run-'))
const log = (line) => console.log(`[bridge-rehearsal] ${line}`)
const report = { output, electronApp, gpuiApp, scenarios: [], failures: [] }
const save = () =>
  writeFileSync(join(output, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)

const bridgeSource = readFileSync(join(desktop, 'src', 'main', 'updater-bridge.ts'), 'utf8')
const constants = bridgeConstants(bridgeSource)
const gpuiBundleId = plist(gpuiApp, 'CFBundleIdentifier')
const electronVersion = '0.38.0'
const gpuiVersion = '9.9.9'
const zipName = `Videorc-${gpuiVersion}-mac-arm64.zip`

// 1. The real updater, bundled (scripts/lib/synthetic-electron.mjs).
const harness = join(output, 'harness')
const updaterCjs = await bundleUpdater({ desktop, outDir: harness })
log(`bundled updater.ts (${statSync(updaterCjs).size} bytes)`)

// 2. The update the GPUI feed serves: a real GPUI app bundle, zipped.
const zipPath = join(harness, zipName)
execFileSync('ditto', ['-c', '-k', '--keepParent', gpuiApp, zipPath])
const zipBytes = readFileSync(zipPath)
const gpuiFeed = await startFakeUpdateFeed()
const electronFeed = await startFakeUpdateFeed()
gpuiFeed.publish({ version: gpuiVersion, files: [{ name: zipName, bytes: zipBytes }] })
// Electron's own feed has this build's version: nothing to download there.
electronFeed.publish({
  version: electronVersion,
  files: [{ name: `Videorc-${electronVersion}-mac-arm64.zip`, bytes: Buffer.from('current') }]
})
log(`GPUI feed ${gpuiFeed.url} (${zipBytes.length} bytes); Electron's feed ${electronFeed.url}`)

// 3. One run per scenario, each on a fresh copy.
let runningApp = null
let heldLock = null
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.once(signal, () => {
    const done = () => {
      heldLock?.release()
      process.exit(130)
    }
    if (runningApp) stopProcess(runningApp).then(done, done)
    else done()
  })
}

function packagedCopy(name, scenario) {
  const bundle = join(output, name, 'Videorc.app')
  const executable = syntheticElectronCopy({
    electronApp,
    bundle,
    bundleId: gpuiBundleId,
    version: electronVersion,
    updaterCjs,
    feedUrl: electronFeed.url,
    markerFile: scenario.marker ? constants.markerFile : null
  })
  return { bundle, executable }
}

function findDownloaded(home) {
  const found = []
  const walk = (dir) => {
    let entries
    try {
      entries = readdirSync(dir, { withFileTypes: true })
    } catch {
      return
    }
    for (const entry of entries) {
      const path = join(dir, entry.name)
      if (entry.isDirectory()) walk(path)
      else if (entry.name.endsWith('.zip') && path.includes('updater')) found.push(path)
    }
  }
  walk(join(home, 'Library', 'Caches'))
  return found
}

function describeDownload(path) {
  const bytes = readFileSync(path)
  let bundleId = null
  try {
    const info = execFileSync('unzip', ['-p', path, `${basename(gpuiApp)}/Contents/Info.plist`])
    bundleId = execFileSync('plutil', ['-extract', 'CFBundleIdentifier', 'raw', '-o', '-', '-'], {
      input: info,
      encoding: 'utf8'
    }).trim()
  } catch {
    // not an archive holding the GPUI app
  }
  return {
    path,
    size: bytes.length,
    sha512: createHash('sha512').update(bytes).digest('base64'),
    matchesFeed: sha512Base64(bytes) === sha512Base64(zipBytes),
    bundleId
  }
}

async function runScenario(name) {
  const scenario = SCENARIOS[name]
  log(`${name}: ${scenario.title}`)
  gpuiFeed.requests.length = 0
  electronFeed.requests.length = 0
  const profile = join(output, name, 'profile')
  mkdirSync(profile, { recursive: true })
  const { executable } = packagedCopy(name, scenario)
  const env = {
    ...process.env,
    HOME: profile,
    REHEARSAL_OUT: join(output, name),
    REHEARSAL_BANNERS: JSON.stringify(scenarioBanners(name))
  }
  for (const key of [constants.bridgeEnv, constants.feedEnv, 'VIDEORC_DISABLE_AUTO_UPDATE']) {
    delete env[key]
  }
  if (scenario.bridgeVar) env[constants.bridgeEnv] = '1'
  if (scenario.gpuiFeed) env[constants.feedEnv] = gpuiFeed.url
  env.REHEARSAL_LATE_BANNERS = scenario.lateBanners ? JSON.stringify(scenario.lateBanners) : ''

  // Squirrel keeps its state in ~/Library/Caches/<bundle id>.ShipIt (HOME does not
  // move it). Remove what this run made, only that.
  // Its HTTP cache is in ~/Library/Caches/<bundle id>.
  const caches = join(homedir(), 'Library', 'Caches')
  const ownState = [join(caches, `${gpuiBundleId}.ShipIt`), join(caches, gpuiBundleId)].filter(
    (path) => !existsSync(path)
  )
  heldLock = await requireAppRunLock({ lane: `bridge-rehearsal-${name}` })
  const lines = []
  try {
    const app = (runningApp = spawn(executable, [], {
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
      env
    }))
    for (const stream of [app.stdout, app.stderr]) {
      createInterface({ input: stream }).on('line', (line) => {
        lines.push(line)
        appendFileSync(join(output, name, 'process.log'), `${line}\n`)
      })
    }
    const exited = new Promise((resolveExit) => app.once('exit', resolveExit))
    await Promise.race([exited, new Promise((r) => setTimeout(r, 180_000).unref())])
    await stopProcess(app)
  } finally {
    runningApp = null
    heldLock.release()
    heldLock = null
    for (const path of ownState) rmSync(path, { recursive: true, force: true })
  }

  const verdictPath = join(output, name, 'verdict.json')
  const verdict = existsSync(verdictPath) ? JSON.parse(readFileSync(verdictPath, 'utf8')) : null
  const downloads = findDownloaded(profile).map(describeDownload)
  const failures = []
  if (!verdict) failures.push('the rehearsal app wrote no verdict (it never settled or crashed)')
  failures.push(
    ...judge(name, {
      gpuiRequests: gpuiFeed.requests.map((request) => request.path),
      electronRequests: electronFeed.requests.map((request) => request.path),
      zipName,
      download: downloads[0] ?? null,
      gpuiBundleId,
      isPackaged: verdict?.isPackaged === true,
      nativeChecksBeforeQuit: verdict?.nativeChecksBeforeQuit,
      nativeChecks: verdict?.nativeChecks
    })
  )
  const result = {
    name,
    title: scenario.title,
    gpuiFeedRequests: gpuiFeed.requests.map((r) => `${r.method} ${r.path} ${r.status}`),
    electronFeedRequests: electronFeed.requests.map((r) => `${r.method} ${r.path} ${r.status}`),
    status: verdict?.status ?? null,
    nativeChecksBeforeQuit: verdict?.nativeChecksBeforeQuit ?? null,
    nativeChecks: verdict?.nativeChecks ?? null,
    downloads,
    updaterLines: (verdict?.events ?? []).map((event) => `${event.level} ${event.message}`),
    failures
  }
  report.scenarios.push(result)
  report.failures.push(...failures.map((failure) => `${name}: ${failure}`))
  save()
  log(
    `${name}: ${failures.length === 0 ? 'ok' : 'FAILED'}; GPUI feed ${result.gpuiFeedRequests.length} request(s), Electron's ${result.electronFeedRequests.length}; status ${JSON.stringify(result.status)}`
  )
  // The scratch app and its profile are not evidence; the logs and verdict are.
  rmSync(join(output, name, 'Videorc.app'), { recursive: true, force: true })
  for (const download of downloads) rmSync(download.path, { force: true })
}

try {
  for (const name of only ? [only] : Object.keys(SCENARIOS)) await runScenario(name)
} finally {
  await gpuiFeed.close()
  await electronFeed.close()
  rmSync(zipPath, { force: true })
  save()
}
log(`evidence ${output}`)
if (report.failures.length > 0) {
  for (const failure of report.failures) console.error(`[bridge-rehearsal] FAIL ${failure}`)
  process.exit(1)
}
log('PASS')
