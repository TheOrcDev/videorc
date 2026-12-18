#!/usr/bin/env node
// crossover-proof (Windows): an installed Electron build updates into the GPUI
// app and keeps settings, scenes, the sign-in, the DPAPI secret store and the
// Library, with one Videorc in Settings > Apps and no Electron files left
// (Windows gaps B2/B3, the Windows port of plan 260 S5.0). Nothing is
// published: the GPUI feed is on 127.0.0.1. `scripts/crossover-proof.mjs`
// runs this on Windows; `--windows-steps` prints what a run needs.
//
// What a run does:
//   1. INSTALL: installs the Electron build with its own silent installer
//      (`--electron-installer`), or takes the one installed by hand
//      (`--electron-installed`), and reads both builds' Authenticode.
//   2. FIRST RUN: opens the installed Electron app once and quits it, so its
//      renderer writes what a used install has (its scene library), unless
//      `--skip-first-run` (the owner already used it).
//   3. BEFORE: starts the installed Electron build's backend on the profile,
//      signs in (`fake` on a debug backend, `existing` by hand, `none`), sets
//      known settings, adds a scene to the library Electron wrote, stores a
//      stream key in the secret store (DPAPI on Windows), imports a short clip
//      into the Library, reads it all back, stops it.
//   4. UPDATE (`--path bridge`, the default): runs the installed Electron app
//      as the bridge against a feed on 127.0.0.1 that serves the GPUI
//      installer, waits for the download, quits it the way a user does
//      (closing its window: Electron quits, and electron-updater runs the
//      downloaded installer with `--updated /S`), and waits for the GPUI app
//      in the install folder. A refused installer (the updater's publisher
//      check) is reported as it is; `--simulate-swap` then runs the GPUI
//      installer directly and labels the run SIMULATED.
//      `--path installer` instead runs the GPUI installer over the Electron
//      install by hand (issue #3010 item 5).
//   5. AFTER: starts the GPUI app's backend on the same profile, reads the
//      same things, compares, and checks Windows itself: one Videorc in
//      Settings > Apps at the GPUI version, one Start menu shortcut at the GPUI
//      app, `videorc://` at the GPUI app, no Electron file in the install
//      folder, no Electron process left.
//
// A run is THE PROOF only when report.md says QUALIFYING RUN. Every other run
// is a DRY RUN and the report lists what it lacks.
// Evidence: $VIDEORC_SMOKE_OUTPUT_DIR (default <repo>/output/crossover-proof).

import { execFileSync, spawn, spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync
} from 'node:fs'
import { basename, join, relative, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'

import { repoRoot } from './lib/app-launcher.mjs'
import { backendEnv, startBackend } from './lib/backend-process.mjs'
import { bridgeConstants } from './lib/bridge-rehearsal.mjs'
import {
  accountView,
  bridgeAppEnv,
  fakeCloudRefusal,
  grantsView,
  libraryView,
  PROBE_ACCOUNT,
  PROBE_RECORDING,
  settingsView
} from './lib/crossover-proof.mjs'
import {
  appsEntryProblems,
  compareWindowsStates,
  electronLeftovers,
  ELECTRON_UNINSTALL_GUID,
  installedApp,
  installerVersionFromName,
  libraryWithProbeScene,
  parseAuthenticode,
  parseWindowsArgs,
  PROBE_STREAM_KEY,
  protocolProblems,
  scenesView,
  SCENES_KEY,
  secretStoreFormat,
  shortcutProblems,
  streamKeyView,
  videorcAppsEntries,
  WINDOWS_REFUSAL_PATTERN,
  windowsFeedPlan,
  windowsProbeSettings,
  windowsQualification,
  windowsSeedFailures,
  windowsSteps
} from './lib/crossover-proof-windows.mjs'
import { startFakeUpdateFeed } from './lib/fake-update-feed.mjs'
import { startFakeVideorcCloud } from './lib/fake-videorc-cloud.mjs'
import { BACKEND, EXECUTABLE } from './lib/gpui-windows-bundle.mjs'

const argv = process.argv.slice(2)
if (argv.includes('--windows-steps')) {
  console.log(windowsSteps().join('\n'))
  process.exit(0)
}
if (process.platform !== 'win32') {
  throw new Error(
    'The Windows crossover proof runs on Windows (it installs Videorc for this account).'
  )
}
const options = parseWindowsArgs(argv)

const log = (line) => console.log(`[crossover:windows] ${line}`)
const steps = []
const step = (name, result, detail = '') => {
  steps.push({ name, result, detail })
  log(`${name}: ${result}${detail ? ` (${detail})` : ''}`)
}
const sleep = (ms) => new Promise((resolveWait) => setTimeout(resolveWait, ms))
const isRunning = (child) => child && child.exitCode === null && child.signalCode === null

/** One PowerShell command, its stdout parsed as JSON (`ConvertTo-Json`). */
function powershellJson(script) {
  const out = execFileSync(
    'powershell.exe',
    ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', script],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true }
  ).trim()
  return out ? JSON.parse(out) : null
}
const psLiteral = (value) => `'${String(value).replace(/'/g, "''")}'`

function authenticode(path) {
  const raw = powershellJson(
    `$s = Get-AuthenticodeSignature -LiteralPath ${psLiteral(path)}; ` +
      `[pscustomobject]@{ Status = [int]$s.Status; Subject = $s.SignerCertificate.Subject } | ConvertTo-Json -Compress`
  )
  return parseAuthenticode(raw)
}

function uninstallEntries() {
  const raw = powershellJson(
    `$roots = 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall',` +
      `'HKLM:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall',` +
      `'HKLM:\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall'; ` +
      `$out = foreach ($r in $roots) { if (Test-Path $r) { Get-ChildItem $r | ForEach-Object { ` +
      `$p = Get-ItemProperty $_.PSPath; if ($p.DisplayName -like '*Videorc*') { [pscustomobject]@{ ` +
      `root = $r; key = $_.PSChildName; DisplayName = $p.DisplayName; DisplayVersion = $p.DisplayVersion; ` +
      `Publisher = $p.Publisher; InstallLocation = $p.InstallLocation; UninstallString = $p.UninstallString } } } } }; ` +
      `ConvertTo-Json -InputObject @($out) -Compress -Depth 3`
  )
  return Array.isArray(raw) ? raw : raw ? [raw] : []
}

function shortcuts() {
  const raw = powershellJson(
    `$sh = New-Object -ComObject WScript.Shell; ` +
      `$places = @(@{ d = [Environment]::GetFolderPath('Programs'); p = 'start-menu' }, ` +
      `@{ d = [Environment]::GetFolderPath('CommonPrograms'); p = 'start-menu' }, ` +
      `@{ d = [Environment]::GetFolderPath('Desktop'); p = 'desktop' }, ` +
      `@{ d = [Environment]::GetFolderPath('CommonDesktopDirectory'); p = 'desktop' }); ` +
      `$out = foreach ($x in $places) { if ($x.d -and (Test-Path -LiteralPath $x.d)) { ` +
      `Get-ChildItem -LiteralPath $x.d -Filter '*.lnk' -Recurse -ErrorAction SilentlyContinue | ` +
      `Where-Object { $_.BaseName -like '*Videorc*' } | ForEach-Object { ` +
      `[pscustomobject]@{ path = $_.FullName; target = $sh.CreateShortcut($_.FullName).TargetPath; place = $x.p } } } }; ` +
      `ConvertTo-Json -InputObject @($out) -Compress -Depth 3`
  )
  return Array.isArray(raw) ? raw : raw ? [raw] : []
}

function protocolCommand() {
  return powershellJson(
    `$k = 'HKCU:\\Software\\Classes\\videorc\\shell\\open\\command'; ` +
      `if (Test-Path $k) { (Get-ItemProperty -LiteralPath $k).'(default)' | ConvertTo-Json -Compress } else { 'null' }`
  )
}

/** Where the Videorc install is: the installer's own key, else the per-user default. */
function installDir() {
  const fromKey = powershellJson(
    `$k = 'HKCU:\\Software\\${ELECTRON_UNINSTALL_GUID}'; ` +
      `if (Test-Path $k) { (Get-ItemProperty -LiteralPath $k).InstallLocation | ConvertTo-Json -Compress } else { 'null' }`
  )
  return fromKey || join(process.env.LOCALAPPDATA ?? '', 'Programs', 'Videorc')
}

function listFiles(root) {
  const files = []
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name)
      if (statSync(path).isDirectory()) walk(path)
      else files.push(relative(root, path))
    }
  }
  if (existsSync(root)) walk(root)
  return files
}

/** Runs an installer silently and waits for it (NSIS `/S` installs in its own process). */
function runInstaller(path, args, label) {
  const result = spawnSync(path, args, { stdio: 'ignore', timeout: 600_000, windowsHide: true })
  if (result.error) throw new Error(`${label} did not run: ${result.error.message}`)
  if (result.status !== 0) throw new Error(`${label} exited ${result.status}`)
}

/** Asks our own app process to close its windows (no /F): Electron's own quit. */
function closeApp(child) {
  spawnSync('taskkill.exe', ['/PID', String(child.pid)], { stdio: 'ignore', windowsHide: true })
}
/** Our own pid only, never a tree: the updater's installer must outlive the app. */
function killApp(child) {
  if (!isRunning(child)) return
  try {
    process.kill(child.pid)
  } catch {
    // already gone
  }
}

function launchApp(exe, env) {
  const child = spawn(exe, [], { detached: true, stdio: ['ignore', 'pipe', 'pipe'], env })
  const output = []
  for (const stream of [child.stdout, child.stderr])
    stream.on('data', (c) => output.push(String(c)))
  const exited = new Promise((resolveExit) => child.once('exit', () => resolveExit()))
  let spawnError = null
  child.once('error', (error) => {
    spawnError = error
  })
  return { child, output, exited, spawnError: () => spawnError }
}

async function quitApp(app, label) {
  closeApp(app.child)
  await Promise.race([app.exited, sleep(30_000)])
  if (isRunning(app.child)) {
    killApp(app.child)
    throw new Error(`${label} was still running 30 s after its window was closed.`)
  }
}

// --- Setup
const outputRoot = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(repoRoot, 'output', 'crossover-proof')
)
mkdirSync(outputRoot, { recursive: true })
const run = mkdtempSync(join(outputRoot, 'windows-run-'))
const constants = bridgeConstants(
  readFileSync(join(repoRoot, 'apps', 'desktop', 'src', 'main', 'updater-bridge.ts'), 'utf8')
)
const gpuiInstaller = resolve(options.gpuiInstaller)
const gpuiVersion = installerVersionFromName(basename(gpuiInstaller))
if (!existsSync(gpuiInstaller)) throw new Error(`No GPUI installer at ${gpuiInstaller}.`)
if (!gpuiVersion) {
  throw new Error(`${basename(gpuiInstaller)} is not named Videorc-<x.y.z>-win-x64.exe.`)
}
const gpui = { path: gpuiInstaller, version: gpuiVersion, ...authenticode(gpuiInstaller) }

const existing = videorcAppsEntries(uninstallEntries())
if (options.electronInstaller && existing.length > 0) {
  throw new Error(
    `Videorc is already installed (${existing.map((e) => `${e.DisplayName} ${e.DisplayVersion}`).join('; ')}). ` +
      'Start from a clean machine, or pass --electron-installed to use that install.'
  )
}
if (options.electronInstalled && existing.length !== 1) {
  throw new Error(`--electron-installed needs one installed Videorc, found ${existing.length}.`)
}

const profileDir = join(run, 'profile')
mkdirSync(profileDir, { recursive: true })
const takesDir = join(run, 'Takes')
mkdirSync(takesDir, { recursive: true })
const probeSettings = windowsProbeSettings(takesDir)
const cloud = options.signIn === 'fake' ? await startFakeVideorcCloud({ ...PROBE_ACCOUNT }) : null
// The whole environment every backend and app runs with: the profile overrides
// removed, then the isolated profile's with the secret store DPAPI, as a real
// Windows install has it (or none, in the account's own profile).
const baseEnv = backendEnv({
  base: process.env,
  profileMode: options.profileMode,
  profileDir,
  extra: {
    ...(options.profileMode === 'isolated' ? { VIDEORC_SECRET_STORE: 'dpapi' } : {}),
    ...(cloud ? { VIDEORC_API_BASE_URL: cloud.url } : {})
  }
})
const dataDir =
  options.profileMode === 'isolated'
    ? join(profileDir, 'app-data')
    : join(process.env.APPDATA ?? '', 'Videorc')
const secretsPath = join(dataDir, 'videorc-secrets.json')
const databasePath = join(dataDir, 'videorc.sqlite3')
const readSecretStore = () =>
  secretStoreFormat(existsSync(secretsPath) ? readFileSync(secretsPath) : null)

async function capture(backend) {
  const settings = await backend.rpc('ui.settings.get', {})
  const account = await backend.rpc('account.get', {})
  const devices = await backend.rpc('devices.list', {})
  const library = await backend.rpc('sessions.list', { limit: 200 })
  const key = await backend.rpc('streamTargets.manualKey.inspect', {
    targetId: PROBE_STREAM_KEY.targetId
  })
  return {
    settings: settingsView(settings),
    account: accountView(account),
    grants: grantsView(devices),
    library: libraryView(library, existsSync),
    scenes: scenesView(settings?.entries),
    streamKey: streamKeyView(key),
    secretStore: readSecretStore()
  }
}

const report = { run, options: { ...options }, gpui }
let electron = null
let install = null
let marked = false
let feedPlan = null
let failure = null
let before = null
let after = null
let swap = 'none'
let windowsChecks = null
let running = null
const feed = await startFakeUpdateFeed()

try {
  // --- 1. INSTALL
  if (options.electronInstaller) {
    const installer = resolve(options.electronInstaller)
    electron = {
      path: installer,
      version: installerVersionFromName(basename(installer)),
      ...authenticode(installer)
    }
    if (!electron.version)
      throw new Error(`${basename(installer)} is not named Videorc-<x.y.z>-win-x64.exe.`)
    runInstaller(installer, ['/S', '/currentuser'], 'The Electron installer')
  }
  install = installDir()
  const electronExe = join(install, EXECUTABLE)
  const electronBackend = join(install, 'resources', BACKEND)
  if (!existsSync(join(install, 'resources', 'app.asar'))) {
    throw new Error(`${install} holds no Electron build (no resources\\app.asar).`)
  }
  const entry = videorcAppsEntries(uninstallEntries())[0]
  electron = {
    ...(electron ?? { path: install, ...authenticode(electronExe) }),
    version: electron?.version ?? entry?.DisplayVersion ?? null
  }
  marked = existsSync(join(install, 'resources', constants.markerFile))
  const electronFiles = listFiles(install)
  writeFileSync(join(run, 'electron-files.txt'), `${electronFiles.join('\n')}\n`)
  step(
    'install',
    'ok',
    `Electron ${electron.version} (${electron.signature}${electron.commonName ? `, ${electron.commonName}` : ''}) in ${install}; ` +
      `GPUI installer ${gpui.version} (${gpui.signature}${gpui.commonName ? `, ${gpui.commonName}` : ''}); ` +
      `bridge marker ${marked ? 'present' : 'absent (rehearsal variable used)'}`
  )
  if (options.signIn === 'fake') {
    const refusal = fakeCloudRefusal(
      [{ label: 'the Electron build’s backend', path: electronBackend, bundled: true }],
      (path) => readFileSync(path)
    )
    if (refusal) throw new Error(refusal)
  }
  feedPlan = windowsFeedPlan({
    electronVersion: electron.version,
    gpuiVersion,
    feedVersion: options.feedVersion
  })

  // --- 2. FIRST RUN: Electron writes what a used install has.
  if (!options.skipFirstRun) {
    const env = { ...baseEnv, VIDEORC_DISABLE_AUTO_UPDATE: '1' }
    delete env[constants.bridgeEnv]
    delete env[constants.feedEnv]
    const app = (running = launchApp(electronExe, env))
    const deadline = Date.now() + options.firstRunMs
    let wrote = false
    while (Date.now() < deadline && !wrote) {
      if (app.spawnError()) throw new Error(`Electron did not start: ${app.spawnError().message}`)
      if (!isRunning(app.child)) throw new Error('Electron exited during its first run.')
      await sleep(2000)
      wrote = sceneLibraryWritten()
    }
    await sleep(3000)
    await quitApp(app, 'The Electron app (first run)')
    running = null
    if (!wrote) {
      throw new Error(
        `Electron wrote no scene library (${SCENES_KEY}) in ${options.firstRunMs} ms. Open it by hand ` +
          'once, finish or skip setup, quit it, and pass --skip-first-run.'
      )
    }
    step('first-run', 'ok', 'Electron opened, wrote its scene library, and quit')
  }

  // --- 3. BEFORE
  const backend = await startBackend({ binary: electronBackend, env: baseEnv, log })
  try {
    if (options.signIn === 'fake') {
      const intent = await backend.rpcMain('account.auth.begin_intent', {})
      await backend.rpcMain('account.complete_sign_in', {
        code: 'crossover-code',
        state: 'crossover-state',
        verifier: 'crossover-verifier',
        intentGeneration: intent.intentGeneration
      })
    }
    await backend.rpc('ui.settings.set', { put: { ...probeSettings.put } })
    await backend.rpc('ui.settings.set', { delete: [...probeSettings.delete] })
    const stored = await backend.rpc('ui.settings.get', {})
    const withScene = libraryWithProbeScene(stored?.entries?.[SCENES_KEY])
    if (!withScene) {
      throw new Error(
        `The store has no scene library (${SCENES_KEY}): Electron has not run here. Drop --skip-first-run.`
      )
    }
    await backend.rpc('ui.settings.set', { put: { [SCENES_KEY]: withScene } })
    await backend.rpc('streamTargets.manualKey.store', {
      targetId: PROBE_STREAM_KEY.targetId,
      streamKey: PROBE_STREAM_KEY.streamKey
    })
    // A recording in Electron's Library, as Library > Import makes one, from a
    // clip made with Electron's own bundled FFmpeg.
    const ffmpeg = join(install, 'resources', 'ffmpeg', 'bin', 'ffmpeg.exe')
    const clip = join(run, 'fixtures', `${PROBE_RECORDING.title}.mp4`)
    mkdirSync(join(run, 'fixtures'), { recursive: true })
    const clipArgs = [
      ...['-y', '-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30'],
      ...['-f', 'lavfi', '-i', 'sine=frequency=440', '-t', '2'],
      ...['-c:v', 'mpeg4', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', clip]
    ]
    try {
      execFileSync(ffmpeg, clipArgs, { stdio: 'pipe' })
    } catch {
      // Electron's bundled FFmpeg may lack lavfi: any FFmpeg on PATH makes the clip.
      execFileSync('ffmpeg', clipArgs, { stdio: 'pipe' })
    }
    const source = await backend.rpcMain('resource.capability.issue', {
      kind: 'input-file',
      path: clip
    })
    await backend.rpc('sessions.import', { sourceCapability: source.capabilityId }, 120_000)
    before = await capture(backend)
  } finally {
    await backend.stop()
  }
  writeFileSync(join(run, 'before.json'), `${JSON.stringify(before, null, 2)}\n`)
  const seeded = windowsSeedFailures(before, { signIn: options.signIn, probeSettings })
  if (seeded.length > 0)
    throw new Error(`The before state is not what was set: ${seeded.join('; ')}`)
  step(
    'before',
    'ok',
    `${Object.keys(before.settings.entries).length} settings, ${before.scenes.list.length} scenes, ` +
      `${before.account.status}, stream key ${before.streamKey.present ? 'stored' : 'missing'}, ` +
      `secret store ${before.secretStore}, ${before.library.rows.length} Library row(s)`
  )

  // --- 4. UPDATE
  const swapStarted = Date.now()
  if (options.path === 'installer') {
    runInstaller(gpuiInstaller, ['/S'], 'The GPUI installer')
    swap = 'installer'
    step('swap', 'installer', 'the GPUI installer was run over the Electron install by hand')
  } else {
    const installerName = `Videorc-${feedPlan.feedVersion}-win-x64.exe`
    feed.publish({
      version: feedPlan.feedVersion,
      files: [{ name: installerName, bytes: readFileSync(gpuiInstaller) }]
    })
    const env = bridgeAppEnv({
      env: baseEnv,
      constants,
      feedUrl: feed.url,
      marked,
      synthetic: false,
      updateOut: null,
      home: null
    })
    const app = (running = launchApp(electronExe, env))
    const deadline = Date.now() + 180_000
    while (
      Date.now() < deadline &&
      feed.requestsFor(installerName).filter((request) => request.status === 200).length === 0
    ) {
      if (app.spawnError()) throw new Error(`Electron did not start: ${app.spawnError().message}`)
      if (!isRunning(app.child)) {
        throw new Error(
          `Electron exited before it downloaded the GPUI installer:\n${app.output.join('').slice(-2000)}`
        )
      }
      await sleep(500)
    }
    if (feed.requestsFor(installerName).length === 0) {
      throw new Error(
        'The installed Electron build never downloaded the GPUI installer from the feed.'
      )
    }
    await sleep(options.settleMs)
    step('download', 'ok', feed.requests.map((r) => `${r.path} ${r.status}`).join(', '))
    writeFileSync(join(run, 'app-process.log'), app.output.join(''))
    // Close its window as a user does: Electron quits, and electron-updater runs
    // the downloaded installer with --updated /S.
    await quitApp(app, 'The installed Electron build')
    running = null
    const swapDeadline = Date.now() + 240_000
    while (
      Date.now() < swapDeadline &&
      currentApp() !== 'gpui' &&
      !WINDOWS_REFUSAL_PATTERN.test(updaterEvidence())
    ) {
      await sleep(2000)
    }
    writeFileSync(
      join(run, 'updater-evidence.log'),
      updaterEvidence().split('\n').slice(-80).join('\n')
    )
    if (currentApp() === 'gpui') {
      swap = 'real'
      step(
        'swap',
        'real',
        `electron-updater ran the GPUI installer (${Math.round((Date.now() - swapStarted) / 1000)} s)`
      )
    } else {
      swap = WINDOWS_REFUSAL_PATTERN.test(updaterEvidence()) ? 'refused' : 'none'
      step(
        'swap',
        swap,
        swap === 'refused'
          ? 'electron-updater refused the GPUI installer (its signature is not the app publisher’s)'
          : `the install folder holds ${currentApp()}, not the GPUI app`
      )
      if (!options.simulateSwap) {
        throw new Error(
          `The updater did not install the GPUI app (${swap}); pass --simulate-swap to finish a dry run.`
        )
      }
      runInstaller(gpuiInstaller, ['/S'], 'The GPUI installer')
      swap = 'simulated'
      step('swap', 'simulated', 'the GPUI installer was run directly')
    }
  }
  if (currentApp() !== 'gpui')
    throw new Error(`After the swap the install folder holds ${currentApp()}.`)

  // --- 5. AFTER
  const gpuiBackend = join(install, BACKEND)
  if (options.signIn === 'fake') {
    const refusal = fakeCloudRefusal(
      [{ label: 'the GPUI app’s backend', path: gpuiBackend, bundled: false }],
      (path) => readFileSync(path)
    )
    if (refusal) throw new Error(refusal)
  }
  const afterBackend = await startBackend({ binary: gpuiBackend, env: baseEnv, log })
  try {
    after = await capture(afterBackend)
  } finally {
    await afterBackend.stop()
  }
  writeFileSync(join(run, 'after.json'), `${JSON.stringify(after, null, 2)}\n`)
  step('after', 'ok', `${after.account.status}, secret store ${after.secretStore}`)

  const files = listFiles(install)
  writeFileSync(join(run, 'gpui-files.txt'), `${files.join('\n')}\n`)
  const stageFiles = options.gpuiStage ? listFiles(resolve(options.gpuiStage)) : null
  const entries = uninstallEntries()
  const links = shortcuts()
  const command = protocolCommand()
  const electronProcesses = powershellJson(
    `$p = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith(${psLiteral(install)}, 'OrdinalIgnoreCase') } | ` +
      `ForEach-Object { [pscustomobject]@{ id = $_.Id; path = $_.Path } }; ConvertTo-Json -InputObject @($p) -Compress`
  )
  windowsChecks = {
    apps: {
      entries: videorcAppsEntries(entries),
      problems: appsEntryProblems({ entries, gpuiVersion, installDir: install })
    },
    shortcuts: { links, problems: shortcutProblems({ shortcuts: links, installDir: install }) },
    protocol: { command, problems: protocolProblems({ command, installDir: install }) },
    leftovers: {
      judgedAgainstStage: stageFiles !== null,
      files: electronLeftovers({ files, stageFiles })
    },
    processes: Array.isArray(electronProcesses) ? electronProcesses : []
  }
  step(
    'windows',
    windowsProblems().length === 0 ? 'ok' : 'FAILED',
    windowsProblems().join('; ') ||
      'one Videorc in Settings > Apps, one Start menu shortcut, videorc:// and no Electron files'
  )
} catch (error) {
  failure = error instanceof Error ? error.message : String(error)
  step('run', 'FAILED', failure)
} finally {
  if (running) killApp(running.child)
  await feed.close()
  await cloud?.close()
}

function sceneLibraryWritten() {
  if (!existsSync(databasePath)) return false
  let database = null
  try {
    database = new DatabaseSync(databasePath, { readOnly: true })
    const row = database
      .prepare('select value from app_settings where key = ?')
      .get(`ui:${SCENES_KEY}`)
    return Boolean(row?.value)
  } catch {
    return false
  } finally {
    database?.close()
  }
}

function currentApp() {
  const readText = (path) => (existsSync(path) ? readFileSync(path, 'utf8') : null)
  return installedApp({
    versionTxt: readText(join(install, 'resources', 'version.txt')),
    gpuiVersion,
    appAsarExists: existsSync(join(install, 'resources', 'app.asar')),
    gpuiBackendExists: existsSync(join(install, BACKEND))
  })
}

/** What the updater said: Electron's backend.log (updater lines go there) and the app's own output. */
function updaterEvidence() {
  // Every backend.log under the run's profile (wherever Electron's userData
  // put its logs folder), or the account's own logs folder.
  const root =
    options.profileMode === 'isolated'
      ? profileDir
      : join(process.env.APPDATA ?? '', 'Videorc', 'logs')
  const logs = listFiles(root)
    .filter((file) => basename(file).startsWith('backend.log'))
    .map((file) => readFileSync(join(root, file), 'utf8'))
  const appLog = join(run, 'app-process.log')
  return [existsSync(appLog) ? readFileSync(appLog, 'utf8') : '', ...logs].join('\n')
}

function windowsProblems() {
  if (!windowsChecks) return ['Windows was not checked']
  return [
    ...windowsChecks.apps.problems,
    ...windowsChecks.shortcuts.problems,
    ...windowsChecks.protocol.problems,
    ...windowsChecks.leftovers.files.map((file) => `Electron file left: ${file}`),
    ...windowsChecks.processes.map(
      (p) => `still running from the install folder: ${p.path} (${p.id})`
    )
  ]
}

// --- Report
const comparison = before && after ? compareWindowsStates(before, after, probeSettings) : null
const verdict =
  electron && feedPlan
    ? windowsQualification({
        electron,
        gpui,
        swap,
        signIn: options.signIn,
        profileMode: options.profileMode,
        feed: feedPlan,
        path: options.path,
        marked
      })
    : { qualifies: false, reasons: ['the run stopped before both builds were read'], notes: [] }
const passed = failure === null && comparison?.ok === true && windowsProblems().length === 0
Object.assign(report, {
  electron,
  install,
  marked,
  feed: feedPlan,
  steps,
  swap,
  comparison,
  windowsChecks,
  qualification: verdict,
  failure
})
writeFileSync(join(run, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)

const cell = (value) => `\`${JSON.stringify(value)?.slice(0, 80).replaceAll('|', '/') ?? 'null'}\``
const md = [
  `# Windows crossover proof: ${passed ? (verdict.qualifies ? 'QUALIFYING RUN' : 'DRY RUN (passed, not the proof)') : 'FAILED'}`,
  '',
  failure ? `Failure: ${failure}` : '',
  '',
  verdict.qualifies ? 'Every requirement of the proof is met.' : 'Not the proof, because:',
  ...verdict.reasons.map((reason) => `- ${reason}`),
  ...verdict.notes.map((note) => `- Note: ${note}`),
  '',
  '## Builds',
  `- Electron: ${electron?.version ?? '?'}, ${electron?.signature ?? '?'}${electron?.subject ? ` (${electron.subject})` : ''}, installed in ${install ?? '?'}`,
  `- GPUI installer: ${gpui.version}, ${gpui.signature}${gpui.subject ? ` (${gpui.subject})` : ''}`,
  `- Feed version: ${feedPlan?.feedVersion ?? '?'}${feedPlan && !feedPlan.matchesInstaller ? ' (not the installer’s own: a dry run)' : ''}`,
  `- Path: ${options.path}; swap: ${swap}; profile: ${options.profileMode}; sign-in: ${options.signIn}`,
  '',
  '## Steps',
  ...steps.map((s) => `- ${s.name}: ${s.result}${s.detail ? ` (${s.detail})` : ''}`),
  '',
  '## Windows after the crossover',
  ...(windowsChecks
    ? [
        `- Settings > Apps: ${windowsChecks.apps.entries.map((e) => `${e.DisplayName} ${e.DisplayVersion} [${e.key}]`).join('; ') || 'none'}`,
        `- Shortcuts: ${windowsChecks.shortcuts.links.map((l) => `${l.place} ${l.path} -> ${l.target}`).join('; ') || 'none'}`,
        `- videorc:// opens: ${windowsChecks.protocol.command ?? 'nothing'}`,
        `- Electron files left (${windowsChecks.leftovers.judgedAgainstStage ? 'against the GPUI staging tree' : 'Electron-shaped and on the installer’s clean-up list; pass --gpui-stage for every file'}): ${windowsChecks.leftovers.files.join(', ') || 'none'}`,
        ...windowsProblems().map((problem) => `- **${problem}**`)
      ]
    : ['- not checked']),
  '',
  '## Before and after (judged items are compared; the rest are listed)',
  '| area | item | before | after | same | judged |',
  '|---|---|---|---|---|---|',
  ...(comparison?.items ?? []).map(
    (item) =>
      `| ${item.area} | ${item.name} | ${cell(item.before)} | ${cell(item.after)} | ${item.same ? 'yes' : '**NO**'} | ${item.judged ? 'yes' : 'listed'} |`
  ),
  '',
  '## What the run needs, and the proof',
  ...windowsSteps().map((line) => `    ${line}`),
  ''
].join('\n')
writeFileSync(join(run, 'report.md'), md)
log(`evidence ${run}`)
log(
  passed
    ? verdict.qualifies
      ? 'PASS: QUALIFYING RUN'
      : `PASS (dry run, not the proof): ${verdict.reasons.length} reason(s) in report.md`
    : `FAIL: ${failure ?? (windowsProblems()[0] || 'a judged item changed')}`
)
process.exit(passed ? 0 : 1)
