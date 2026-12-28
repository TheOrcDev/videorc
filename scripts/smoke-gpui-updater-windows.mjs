#!/usr/bin/env node
// smoke:gpui-updater:windows (plan 260 WC-4.3, gap B7): the GPUI app updates
// itself on Windows from N to N+1 at the quit, refuses an unsigned or
// wrong-publisher N+1, and keeps N runnable when the installer cannot swap a
// file in. The Mac recipe (package + sign + loopback feed + quit), on Windows:
//
//   1. Two unsigned installers from one staged package (N and N+1 differ only
//      in version.txt), or two given with --installers.
//   2. Two self-signed code-signing certificates trusted machine-wide (the
//      publisher and an impostor); N and N+1 signed by the publisher, a copy
//      of N+1 by the impostor, a copy left unsigned.
//   3. N installed silently into a folder of the smoke's own (/S /D=).
//   4. Per scenario (lib/gpui-windows-updater-smoke.mjs): a feed on
//      127.0.0.1, the installed app run with --quit-after so its own quit
//      starts the installer, then the install folder, Settings > Apps'
//      version and the app's lines judged.
//   5. The installed copy uninstalled, the certificates removed.
//
// Disposable Windows machines only (the Win11 VM): it changes machine-wide
// certificate trust and the per-user Videorc registry keys. It never reads or
// writes a real feed, storage or release. The app must be a build with debug
// assertions on: only those honour VIDEORC_UPDATE_FEED_URL and the test
// publisher (release builds compile both out).
//
// --dry-run prints the plan on any platform; --build-only makes the two
// unsigned installers on any platform with a makensis (Linux makensis works).
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'

import { startFakeUpdateFeed } from './lib/fake-update-feed.mjs'
import { buildWindowsUpdate } from './lib/gpui-update-feed.mjs'
import {
  BRIDGE,
  EXECUTABLE,
  UNINSTALLER_EXE,
  UPDATE_WORK_DIR,
  VERSION_FILE,
  WER_HELPER,
  bundleCopies,
  matchesFilter,
  renderNsisScript
} from './lib/gpui-windows-bundle.mjs'
import {
  DISPLAY_VERSION_SCRIPT,
  ELEVATED_SCRIPT,
  LOCK_SCRIPT,
  SCENARIOS,
  SIGN_SCRIPT,
  SMOKE_IMPOSTOR,
  SMOKE_PUBLISHER,
  SMOKE_VERSIONS,
  MAKE_CERT_SCRIPT,
  TRUST_CERT_SCRIPT,
  UNTRUST_SCRIPT,
  USAGE,
  debugBuildRefusal,
  describePlan,
  feedPlan,
  installerName,
  installerPid,
  judgeScenario,
  parseSmokeArgs,
  smokeRefusal,
  trustCertificates,
  updaterVerdict
} from './lib/gpui-windows-updater-smoke.mjs'
import { readPeFile } from './lib/windows-pe-imports.mjs'

const log = (line) => console.log(`[gpui-updater-windows] ${line}`)
// Only Node's own modules: the VM needs Node and this checkout's scripts/, no pnpm install.
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

const options = parseSmokeArgs(process.argv.slice(2))
if (options.help) {
  console.log(USAGE)
  process.exit(0)
}
const out = path.resolve(options.out ?? path.join(repoRoot, 'output', 'gpui-updater-windows'))

function powershell(script, env = {}) {
  const result = spawnSync(
    'powershell.exe',
    ['-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', script],
    { encoding: 'utf8', env: { ...process.env, ...env } }
  )
  if (result.status !== 0) {
    throw new Error(
      `PowerShell failed (${result.status}): ${result.stderr?.trim() || result.stdout?.trim()}`
    )
  }
  return result.stdout.trim()
}

if (options.dryRun) {
  for (const line of describePlan(options, out)) log(line)
  log('dry run: nothing built, trusted, installed or run')
  process.exit(0)
}

const refusal = smokeRefusal({
  options,
  platform: process.platform,
  elevated: process.platform === 'win32' ? powershell(ELEVATED_SCRIPT) === 'True' : false,
  installedVersion: process.platform === 'win32' ? powershell(DISPLAY_VERSION_SCRIPT) : ''
})
if (refusal) {
  console.error(`[gpui-updater-windows] refused: ${refusal}`)
  process.exit(2)
}

fs.mkdirSync(out, { recursive: true })
const report = { out, versions: SMOKE_VERSIONS, scenarios: [], failures: [] }
const save = () =>
  fs.writeFileSync(path.join(out, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)

// 1. Two unsigned installers.
function filesUnder(dir, base = dir) {
  const files = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) files.push(...filesUnder(full, base))
    else if (entry.isFile()) files.push(path.relative(base, full).split(path.sep).join('/'))
  }
  return files
}

/**
 * The package's layout from `--binaries`, with the packager's own copy list
 * (`bundleCopies`). Not `pnpm package:gpui:windows`: that refuses a build
 * with debug assertions on (a console-subsystem Videorc.exe), which is the
 * only kind that honours the loopback feed.
 */
function stageFromBinaries() {
  const binaries = path.resolve(options.binaries)
  const staging = path.join(out, 'stage', 'base')
  fs.rmSync(staging, { recursive: true, force: true })
  const copies = bundleCopies({
    root: repoRoot,
    binaries,
    bridge: path.join(binaries, BRIDGE),
    werHelper: path.join(binaries, WER_HELPER),
    ffmpeg: path.resolve(options.ffmpeg)
  })
  for (const copy of copies) {
    if (!fs.existsSync(copy.from)) {
      if (copy.required) throw new Error(`missing ${copy.from} (for ${copy.to})`)
      continue
    }
    const target = path.join(staging, ...copy.to.split('/'))
    const taken = copy.files
      ? filesUnder(copy.from).filter((file) => matchesFilter(file, copy.files, copy.exclude))
      : [null]
    const absent = (copy.requiredFiles ?? []).filter((file) => !taken.includes(file))
    if (absent.length > 0) throw new Error(`missing ${absent.join(', ')} in ${copy.from}`)
    for (const file of taken) {
      const from = file ? path.join(copy.from, ...file.split('/')) : copy.from
      const to = file ? path.join(target, ...file.split('/')) : target
      fs.mkdirSync(path.dirname(to), { recursive: true })
      fs.copyFileSync(from, to)
    }
  }
  log(`staged ${staging} from ${binaries}`)
  return staging
}

/** Refuses (throws) unless `file` is a build with debug assertions on: see `debugBuildRefusal`. */
function requireDebugBuild(file) {
  let pe = null
  try {
    pe = readPeFile(file)
  } catch {
    // not a PE file: refused below
  }
  const refusal = debugBuildRefusal(pe, file)
  if (refusal) throw new Error(`refused: ${refusal}`)
}

function buildInstallers() {
  requireDebugBuild(path.join(path.resolve(options.binaries ?? options.staging), EXECUTABLE))
  const staging = options.binaries ? stageFromBinaries() : path.resolve(options.staging)
  if (!fs.existsSync(path.join(staging, EXECUTABLE))) {
    throw new Error(`${staging} holds no ${EXECUTABLE}: pass a staged package (win-unpacked)`)
  }
  const makensis = options.makensis ?? 'makensis'
  const built = path.join(out, 'unsigned')
  fs.mkdirSync(built, { recursive: true })
  for (const version of [SMOKE_VERSIONS.from, SMOKE_VERSIONS.to]) {
    const stage = path.join(out, 'stage', version)
    fs.rmSync(stage, { recursive: true, force: true })
    fs.cpSync(staging, stage, { recursive: true })
    fs.writeFileSync(path.join(stage, ...VERSION_FILE.split('/')), `${version}\n`)
    const nsi = path.join(out, 'stage', `${version}.nsi`)
    const exe = path.join(built, installerName(version))
    fs.writeFileSync(
      nsi,
      renderNsisScript({
        version,
        stagingDir: stage,
        outputExe: exe,
        iconPath: path.join(stage, 'resources', 'icon.ico')
      }),
      'utf8'
    )
    execFileSync(makensis, ['-V2', nsi], { stdio: 'inherit' })
    log(`built ${exe} (unsigned)`)
  }
  return built
}

let installersDir
try {
  installersDir = options.installers ? path.resolve(options.installers) : buildInstallers()
} catch (error) {
  console.error(`[gpui-updater-windows] ${error instanceof Error ? error.message : error}`)
  process.exit(2)
}
for (const version of [SMOKE_VERSIONS.from, SMOKE_VERSIONS.to]) {
  if (!fs.existsSync(path.join(installersDir, installerName(version)))) {
    throw new Error(`${installersDir} has no ${installerName(version)}`)
  }
}
if (options.buildOnly) {
  log(`build only: ${installersDir}`)
  process.exit(0)
}

const install = path.join(out, 'install')
/** Every certificate made so far (name -> thumbprint), filled in as each is made. */
const thumbprints = {}
let feed = null
const children = new Set()

async function cleanup() {
  for (const child of children) child.kill()
  if (fs.existsSync(path.join(install, UNINSTALLER_EXE))) {
    // The NSIS uninstaller copies itself to %TEMP% and returns at once; wait for the folder.
    spawnSync(path.join(install, UNINSTALLER_EXE), ['/S'], { stdio: 'ignore' })
    const deadline = Date.now() + 60_000
    while (fs.existsSync(path.join(install, EXECUTABLE)) && Date.now() < deadline) {
      await delay(500)
    }
    log(
      `uninstalled the smoke's copy (${fs.existsSync(path.join(install, EXECUTABLE)) ? 'files left' : 'clean'})`
    )
  }
  if (Object.keys(thumbprints).length > 0) {
    try {
      powershell(UNTRUST_SCRIPT, {
        VIDEORC_SMOKE_THUMBPRINTS: Object.values(thumbprints).join(',')
      })
      log('removed the test certificates')
    } catch (error) {
      report.failures.push(`removing the test certificates failed: ${error.message}`)
    }
  }
}

function readInstall() {
  const versionFile = path.join(install, ...VERSION_FILE.split('/'))
  const work = path.join(install, UPDATE_WORK_DIR)
  return {
    version: fs.existsSync(versionFile) ? fs.readFileSync(versionFile, 'utf8').trim() : null,
    items: fs.existsSync(install) ? fs.readdirSync(install).sort() : [],
    workFolder: fs.existsSync(work) ? work : null,
    displayVersion: powershell(DISPLAY_VERSION_SCRIPT) || null
  }
}

async function waitForExit(pid, ms) {
  const deadline = Date.now() + ms
  for (;;) {
    try {
      process.kill(pid, 0)
    } catch {
      return true
    }
    if (Date.now() > deadline) return false
    await delay(500)
  }
}

/** Runs the installed app for one quit; returns its lines and whether it ran to its quit. */
async function runInstalledApp(name, quitAfter) {
  const profile = path.join(out, name, 'profile')
  fs.mkdirSync(profile, { recursive: true })
  const lines = []
  const app = spawn(
    path.join(install, EXECUTABLE),
    ['--profile', profile, '--quit-after', String(quitAfter)],
    {
      cwd: out,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        ...process.env,
        VIDEORC_UPDATE_FEED_URL: feed.url,
        VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME: SMOKE_PUBLISHER
      }
    }
  )
  children.add(app)
  for (const stream of [app.stdout, app.stderr]) {
    createInterface({ input: stream }).on('line', (raw) => {
      const line = raw.replace(/\x1b\[[0-9;]*m/g, '')
      lines.push(line)
      fs.appendFileSync(path.join(out, name, 'app.log'), `${line}\n`)
    })
  }
  const started = Date.now()
  const code = await new Promise((resolve) => app.once('exit', resolve))
  children.delete(app)
  const ranMs = Date.now() - started
  // The app's own log files too (the updater writes through the app log).
  for (const file of walkLogs(profile)) {
    for (const line of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
      if (line.includes('[updater]') && !lines.includes(line)) lines.push(line)
    }
  }
  return { lines, code, ranToQuit: code === 0 && ranMs >= (quitAfter - 5) * 1000 }
}

function walkLogs(dir) {
  const found = []
  for (const entry of fs.existsSync(dir) ? fs.readdirSync(dir, { withFileTypes: true }) : []) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) found.push(...walkLogs(full))
    else if (entry.name.endsWith('.log')) found.push(full)
  }
  return found
}

function holdOpen(file) {
  const holder = spawn(
    'powershell.exe',
    ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', LOCK_SCRIPT],
    { stdio: ['pipe', 'pipe', 'inherit'], env: { ...process.env, VIDEORC_SMOKE_FILE: file } }
  )
  children.add(holder)
  return new Promise((resolve, reject) => {
    createInterface({ input: holder.stdout }).on('line', (line) => {
      if (line.trim() === 'LOCKED') {
        resolve({
          release: async () => {
            holder.stdin.end()
            await new Promise((done) => holder.once('exit', done))
            children.delete(holder)
          }
        })
      }
    })
    holder.once('exit', (code) => reject(new Error(`the lock on ${file} ended early (${code})`)))
  })
}

try {
  // 2. Trust and sign.
  fs.mkdirSync(path.join(out, 'certs'), { recursive: true })
  trustCertificates(
    [SMOKE_PUBLISHER, SMOKE_IMPOSTOR],
    {
      make: (name) => powershell(MAKE_CERT_SCRIPT, { VIDEORC_SMOKE_CERT_NAME: name }),
      trust: (thumbprint) =>
        powershell(TRUST_CERT_SCRIPT, {
          VIDEORC_SMOKE_THUMBPRINT: thumbprint,
          VIDEORC_SMOKE_OUT: path.join(out, 'certs')
        })
    },
    thumbprints
  )
  log(`trusted test certificates ${Object.keys(thumbprints).join(', ')}`)
  const sign = (file, signer) =>
    powershell(SIGN_SCRIPT, {
      VIDEORC_SMOKE_THUMBPRINT: thumbprints[signer],
      VIDEORC_SMOKE_FILE: file
    })

  const signedDir = path.join(out, 'signed')
  fs.rmSync(signedDir, { recursive: true, force: true })
  fs.mkdirSync(signedDir, { recursive: true })
  const fromInstaller = path.join(signedDir, installerName(SMOKE_VERSIONS.from))
  fs.copyFileSync(path.join(installersDir, installerName(SMOKE_VERSIONS.from)), fromInstaller)
  sign(fromInstaller, SMOKE_PUBLISHER)

  const feeds = feedPlan(out)
  for (const kind of ['unsigned', 'impostor', 'signed']) {
    const { dir, signer } = feeds[kind]
    fs.rmSync(dir, { recursive: true, force: true })
    const copy = path.join(out, 'signed', `${kind}-${feeds.installer}`)
    fs.copyFileSync(path.join(installersDir, feeds.installer), copy)
    if (signer) sign(copy, signer)
    await buildWindowsUpdate({ installer: copy, out: dir, version: SMOKE_VERSIONS.to, force: true })
    log(`feed ${kind}: ${dir}`)
  }

  // 3. Install N into the smoke's own folder.
  fs.rmSync(install, { recursive: true, force: true })
  const installed = spawnSync(fromInstaller, ['/S', `/D=${install}`], { stdio: 'inherit' })
  const first = readInstall()
  report.install = { exit: installed.status, ...first }
  if (installed.status !== 0 || first.version !== SMOKE_VERSIONS.from) {
    throw new Error(`installing N failed: exit ${installed.status}, version.txt ${first.version}`)
  }
  log(`installed ${SMOKE_VERSIONS.from} into ${install}`)
  // The app the scenarios run must read the loopback feed, never the real one.
  requireDebugBuild(path.join(install, EXECUTABLE))

  // 4. Scenarios.
  feed = await startFakeUpdateFeed()
  for (const scenario of SCENARIOS) {
    if (options.scenario && options.scenario !== scenario.name) continue
    fs.mkdirSync(path.join(out, scenario.name), { recursive: true })
    feed.requests.length = 0
    feed.publishDir(feeds[scenario.feed].dir)
    const lock = scenario.lock ? await holdOpen(path.join(install, options.lock)) : null
    if (lock) log(`${scenario.name}: holding ${options.lock} open`)
    let run
    let installerFinished = null
    try {
      run = await runInstalledApp(scenario.name, options.quitAfter)
      const pid = installerPid(run.lines)
      if (pid !== null) installerFinished = await waitForExit(pid, 180_000)
    } finally {
      await lock?.release()
    }
    const feedRequests = feed.requests.map(({ method, path: requested, status }) => ({
      method,
      path: requested,
      status
    }))
    const afterInstall = readInstall()
    // Does the installed version still run (and its quit install nothing)?
    let runsAfter
    let linesAfter = []
    if (scenario.expect.runsAfter) {
      feed.unpublish()
      const after = await runInstalledApp(`${scenario.name}-after`, 25)
      runsAfter = after.ranToQuit
      linesAfter = after.lines
    }
    const judged = judgeScenario(scenario, {
      lines: run.lines,
      feedRequests,
      install: afterInstall,
      runsAfter,
      linesAfter
    })
    if (installerFinished === false)
      judged.failures.push('the installer was still running after 180 s')
    report.scenarios.push({
      name: scenario.name,
      appExit: run.code,
      feedRequests,
      updaterLines: run.lines.filter((line) => line.includes('[updater]')),
      install: afterInstall,
      runsAfter,
      ...judged
    })
    report.failures.push(...judged.failures.map((failure) => `${scenario.name}: ${failure}`))
    save()
    log(
      `${scenario.name}: ${judged.failures.length ? `FAIL (${judged.failures.join('; ')})` : 'PASS'} (updater ${updaterVerdict(run.lines)}, version ${afterInstall.version})`
    )
  }
} catch (error) {
  report.failures.push(error instanceof Error ? error.message : String(error))
} finally {
  await feed?.close()
  await cleanup()
  save()
}
log(report.failures.length ? `FAIL (${report.failures.length}): ${out}` : `PASS: ${out}`)
process.exitCode = report.failures.length ? 1 : 0
