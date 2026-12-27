#!/usr/bin/env node
// smoke:gpui-updater: the GPUI app's updater against a feed on this computer
// (plan 260 S5.2). No real feed exists yet (videorc.com has no route for it),
// so this serves one on 127.0.0.1 (`scripts/lib/fake-update-feed.mjs`) and runs
// a copy of a real GPUI .app bundle against it with VIDEORC_UPDATE_FEED_URL.
//
// What it proves, per scenario, from what the feed saw and what the app did:
//
//   newer      A newer version is published. The app asks for latest-mac.yml,
//              downloads the zip, checks its size and SHA-512, unpacks it and
//              checks the app in it. An ad-hoc build cannot pass the team
//              signature check, so the update is REFUSED ("isn't signed by
//              Videorc") and nothing is installed: the app's own files are
//              byte-identical afterwards. (The install itself needs a signed
//              pair of builds: S5.0's crossover proof.)
//   tampered   Same release, bytes changed (same length): refused before
//              unpacking, "didn't match what was published".
//   unpublished  The feed answers 404 (what videorc.com does before the GPUI
//              feed exists): the app asks once, downloads nothing, and says
//              there is no update for this build (the row says this build
//              doesn't update itself).
//   current    The feed has this version: asked once, nothing downloaded.
//   kept       The copy's own helper (what quitting starts) is given the
//              unsigned app to install and refuses it. The next launch says
//              once that the update was not installed; the one after says
//              nothing (kept-again, which runs with it).
//
// Mac only. The app copy lives under VIDEORC_SMOKE_OUTPUT_DIR (never
// /Applications or ~/Applications: the swap must not be able to touch an app
// the owner uses), isolated profile, the app-run lock held only while an app
// runs. Pass `--app <bundle>` (default `~/Applications/Videorc GPUI.app`).
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  appendFileSync,
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { homedir } from 'node:os'
import { join, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as delay } from 'node:timers/promises'

import { repoRoot, stopProcess } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { startFakeUpdateFeed } from './lib/fake-update-feed.mjs'
import { buildMacUpdate } from './lib/gpui-update-feed.mjs'

if (process.platform !== 'darwin') {
  throw new Error('The GPUI updater smoke runs on macOS (the install is the macOS driver).')
}

const argv = process.argv.slice(2)
const appFlag = argv.indexOf('--app')
const sourceBundle = resolve(
  appFlag >= 0 ? argv[appFlag + 1] : join(homedir(), 'Applications', 'Videorc GPUI.app')
)
// `--build <dir>`: run the updater of a newer build than the bundle's own. The
// directory's `Videorc` and `videorc-backend` (the sentinel's published build of
// main) replace the copy's, so the rehearsal runs main's updater code.
const buildFlag = argv.indexOf('--build')
const buildDir = buildFlag >= 0 ? resolve(argv[buildFlag + 1]) : null
const scenarioFlag = argv.indexOf('--scenario')
const only = scenarioFlag >= 0 ? argv[scenarioFlag + 1] : null
if (!existsSync(join(sourceBundle, 'Contents', 'Info.plist'))) {
  throw new Error(`${sourceBundle} is not an app bundle; pass --app <bundle>.`)
}

// Evidence stays in the repo's output/ (untracked), never the system temp folder.
const outputRoot = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(repoRoot, 'output', 'gpui-updater')
)
mkdirSync(outputRoot, { recursive: true })
const output = mkdtempSync(join(outputRoot, 'videorc-gpui-updater-'))
const report = { source: sourceBundle, output, scenarios: [], failures: [] }
const save = () =>
  writeFileSync(join(output, 'report.json'), `${JSON.stringify(report, null, 2)}\n`)
const log = (line) => console.log(`[gpui-updater] ${line}`)

const plist = (bundle, key) =>
  execFileSync('plutil', ['-extract', key, 'raw', join(bundle, 'Contents', 'Info.plist')], {
    encoding: 'utf8'
  }).trim()
// What is in a folder (nothing when it does not exist).
const leftIn = (folder) => {
  try {
    return readdirSync(folder)
  } catch {
    return []
  }
}
const sha256 = (path) => createHash('sha256').update(readFileSync(path)).digest('hex')

const version = plist(sourceBundle, 'CFBundleShortVersionString')
const bundleId = plist(sourceBundle, 'CFBundleIdentifier')
const executable = plist(sourceBundle, 'CFBundleExecutable')
const newerVersion = '9.9.9'
log(`source ${sourceBundle} (${bundleId} ${version}); newer feed version ${newerVersion}`)

// The app under test: a copy, so nothing the updater does can reach the owner's.
const copy = join(output, 'app', 'Videorc.app')
mkdirSync(join(output, 'app'), { recursive: true })
execFileSync('ditto', [sourceBundle, copy])
const appExecutable = join(copy, 'Contents', 'MacOS', executable)
const backendBinary = join(copy, 'Contents', 'MacOS', 'videorc-backend')
if (buildDir) {
  for (const [from, to] of [
    [join(buildDir, 'Videorc'), appExecutable],
    [join(buildDir, 'videorc-backend'), backendBinary]
  ]) {
    if (!existsSync(from)) throw new Error(`--build ${buildDir} has no ${from.split('/').pop()}`)
    copyFileSync(from, to)
    chmodSync(to, 0o755)
  }
  log(`running the updater of ${buildDir}`)
}
const appFingerprint = () => `${sha256(appExecutable)}:${sha256(backendBinary)}`
const before = appFingerprint()

// The update's payload: a small app bundle the zip unpacks to, at the version a
// scenario names, the same bundle id, and no signature (so the check refuses it).
// The zip and the feed file are made by the release's own generator
// (`scripts/lib/gpui-update-feed.mjs`), and the fake feed serves its folder as it is.
async function generateUpdate(releaseVersion) {
  const staging = join(output, 'payload', releaseVersion)
  const app = join(staging, 'Videorc.app', 'Contents')
  rmSync(staging, { recursive: true, force: true })
  mkdirSync(join(app, 'MacOS'), { recursive: true })
  writeFileSync(
    join(app, 'Info.plist'),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>${executable}</string>
<key>CFBundleIdentifier</key><string>${bundleId}</string>
<key>CFBundleShortVersionString</key><string>${releaseVersion}</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>CFBundleVersion</key><string>${releaseVersion}</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
`
  )
  writeFileSync(join(app, 'MacOS', executable), '#!/bin/sh\nexit 0\n', { mode: 0o755 })
  const out = join(output, 'feed', releaseVersion)
  rmSync(out, { recursive: true, force: true })
  // The stand-in executable is a script, not Mach-O: name the architecture.
  await buildMacUpdate({ app: join(staging, 'Videorc.app'), out, arch: 'arm64' })
  return out
}
const newerFeed = await generateUpdate(newerVersion)
const currentFeed = await generateUpdate(version)
const zipName = `Videorc-${newerVersion}-mac-arm64.zip`

const feed = await startFakeUpdateFeed()
log(`feed on ${feed.url}; serving the generator's output for ${newerVersion}`)

const escaped = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

// The install as quitting starts it, on the copy, with an app nobody signed:
// the helper must refuse it and leave the reason in the profile. Nothing is
// reopened (no `--relaunch`): the scenario launches the app itself.
function refuseInstall(profile) {
  const updater = join(profile, 'user-data', 'updater')
  mkdirSync(updater, { recursive: true })
  // The helper waits for this process to be gone; it already is.
  const { pid } = spawnSync('/usr/bin/true')
  const helper = spawnSync(
    appExecutable,
    [
      '--videorc-apply-update',
      '--pid',
      String(pid),
      '--installed',
      copy,
      '--staged',
      join(output, 'payload', newerVersion, 'Videorc.app'),
      '--version',
      newerVersion
    ],
    {
      encoding: 'utf8',
      timeout: 120_000,
      env: { ...process.env, VIDEORC_UPDATE_HELPER_LOG: join(updater, 'last-install.log') }
    }
  )
  const failures = []
  if (helper.status !== 1) {
    failures.push(`the helper ended with ${helper.status ?? helper.signal}: ${helper.stderr}`)
  }
  if (!existsSync(join(updater, 'last-install-failed.json'))) {
    failures.push('the helper left no reason')
  }
  return failures
}

const scenarios = {
  newer: {
    setup: () => feed.publishDir(newerFeed),
    expect: {
      zipRequests: 1,
      lines: [
        /\[updater\] The downloaded update isn't signed by Videorc, so it wasn't installed\.$/
      ],
      refused: true
    }
  },
  tampered: {
    setup: () => {
      feed.publishDir(newerFeed)
      feed.tamperDownloads()
    },
    expect: {
      zipRequests: 1,
      lines: [
        /\[updater\] The downloaded update didn't match what was published, so it wasn't installed\.$/
      ],
      refused: true
    }
  },
  unpublished: {
    setup: () => feed.unpublish(),
    expect: { zipRequests: 0, lines: [/\[updater\] no update for this build/] }
  },
  current: {
    setup: () => feed.publishDir(currentFeed),
    expect: { zipRequests: 0, lines: [] }
  },
  kept: {
    setup: () => feed.publishDir(currentFeed),
    before: refuseInstall,
    expect: {
      zipRequests: 0,
      lines: [
        new RegExp(
          `\\[updater\\] ${escaped(newerVersion)} was not installed, ${escaped(version)} kept: NotAccepted$`
        )
      ]
    }
  },
  'kept-again': {
    after: 'kept',
    setup: () => feed.publishDir(currentFeed),
    expect: { zipRequests: 0, lines: [], never: /was not installed/ }
  }
}

// The app runs in its own process group: a killed smoke must not leave it behind.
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

async function runScenario(name) {
  const scenario = scenarios[name]
  feed.requests.length = 0
  scenario.setup()
  const profile = join(output, scenario.after ?? name)
  mkdirSync(profile, { recursive: true })
  const failures = scenario.before?.(profile) ?? []
  const lines = []
  heldLock = await requireAppRunLock({ lane: `gpui-updater-${name}` })
  let app = null
  try {
    // The bundle is launched as it is (a packaged app prints no smoke markers,
    // and none is needed: the feed and the app's own lines are the evidence).
    // Its own process group, so stopping it takes the backend with it.
    app = runningApp = spawn(appExecutable, ['--backend', backendBinary, '--workspace', repoRoot], {
      cwd: repoRoot,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        ...process.env,
        VIDEORC_APP_DATA_DIR: join(profile, 'app-data'),
        VIDEORC_USER_DATA_DIR: join(profile, 'user-data'),
        VIDEORC_UPDATE_FEED_URL: feed.url,
        RUST_LOG: 'videorc_backend=info'
      }
    })
    for (const stream of [app.stdout, app.stderr]) {
      createInterface({ input: stream }).on('line', (raw) => {
        const line = raw.replace(/\x1b\[[0-9;]*m/g, '')
        lines.push(line)
        appendFileSync(join(profile, 'app.log'), `${line}\n`)
      })
    }
    // The launch check asks at once; give the download, unpack and check time.
    const deadline = Date.now() + 120_000
    const settled = () =>
      feed.requestsFor('latest-mac.yml').length > 0 &&
      (scenario.expect.zipRequests === 0 || feed.requestsFor(zipName).length > 0)
    while (!settled() && Date.now() < deadline) await delay(500)
    // After the download: the verdict (hashing, unpacking and the signature
    // check take longer under load), or a short quiet period when nothing is
    // downloaded.
    if (scenario.expect.zipRequests === 0) {
      await delay(4_000)
    } else {
      // The updater's own lines only: the app and its backend print plenty else.
      const verdict =
        /\[updater\].*(isn't signed|didn't match|couldn't|is downloaded, checked and ready)/
      const verdictDeadline = Date.now() + 120_000
      while (!lines.some((line) => verdict.test(line)) && Date.now() < verdictDeadline) {
        await delay(500)
      }
    }
  } finally {
    if (app) await stopProcess(app)
    runningApp = null
    heldLock.release()
    heldLock = null
  }

  const updaterLines = lines.filter((line) => line.includes('[updater]'))
  const result = {
    name,
    feedRequests: feed.requests.map(
      (request) => `${request.method} ${request.path} ${request.status}`
    ),
    updaterLines,
    appUntouched: appFingerprint() === before
  }
  if (feed.requestsFor('latest-mac.yml').length === 0)
    failures.push('the app never asked for latest-mac.yml')
  if (feed.requestsFor(zipName).length !== scenario.expect.zipRequests && name !== 'current') {
    failures.push(
      `the zip was requested ${feed.requestsFor(zipName).length} time(s), expected ${scenario.expect.zipRequests}`
    )
  }
  if (name === 'current' && feed.requests.some((request) => request.path.endsWith('.zip'))) {
    failures.push('an up-to-date app downloaded something')
  }
  for (const pattern of scenario.expect.lines) {
    if (!updaterLines.some((line) => pattern.test(line))) {
      failures.push(`no updater line matches ${pattern}`)
    }
  }
  const unwanted = updaterLines.find((line) => scenario.expect.never?.test(line))
  if (unwanted) failures.push(`said again: ${unwanted}`)
  // A refused update leaves nothing behind: the download and the staging folders
  // are empty (or gone) afterwards.
  if (scenario.expect.refused) {
    for (const folder of ['download', 'videorc-update']) {
      const left = leftIn(join(profile, 'user-data', 'updater', folder))
      if (left.length > 0) failures.push(`the ${folder} folder still holds ${left.join(', ')}`)
    }
  }
  if (!result.appUntouched) failures.push('the app copy changed: nothing may be installed here')
  result.failures = failures
  report.scenarios.push(result)
  report.failures.push(...failures.map((failure) => `${name}: ${failure}`))
  save()
  log(`${name}: ${failures.length ? `FAIL (${failures.join('; ')})` : 'PASS'}`)
  for (const line of updaterLines.slice(-6)) log(`  ${line}`)
}

try {
  for (const name of Object.keys(scenarios)) {
    if (only && only !== (scenarios[name].after ?? name)) continue
    await runScenario(name)
  }
} finally {
  await feed.close()
  save()
}
log(report.failures.length ? `FAIL (${report.failures.length}): ${output}` : `PASS: ${output}`)
process.exitCode = report.failures.length ? 1 : 0
