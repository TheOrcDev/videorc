import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { DEFAULT_INSTALL_DIR, ELECTRON_UNINSTALL_GUID } from './gpui-windows-bundle.mjs'
import {
  DEFAULT_LOCKED_ITEM,
  DISPLAY_VERSION_SCRIPT,
  DISPOSABLE_FLAG,
  LOCK_SCRIPT,
  SCENARIOS,
  SIGN_SCRIPT,
  SMOKE_IMPOSTOR,
  SMOKE_PUBLISHER,
  SMOKE_VERSIONS,
  MAKE_CERT_SCRIPT,
  TRUST_CERT_SCRIPT,
  UNTRUST_SCRIPT,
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
} from './gpui-windows-updater-smoke.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const read = (file) => fs.readFileSync(path.join(root, file), 'utf8')

test('the scenarios are the B7 proof: refuse unsigned and wrong publisher, keep N when a file is held, then N+1', () => {
  const byName = Object.fromEntries(SCENARIOS.map((scenario) => [scenario.name, scenario]))
  assert.deepEqual(Object.keys(byName), [
    'unsigned',
    'wrong-publisher',
    'locked',
    'update',
    'current'
  ])
  assert.equal(byName.unsigned.expect.version, SMOKE_VERSIONS.from)
  assert.equal(byName['wrong-publisher'].feed, 'impostor')
  assert.equal(byName.locked.lock, true)
  assert.equal(byName.locked.expect.installs, true, 'the installer runs and has to put N back')
  assert.equal(byName.locked.expect.version, SMOKE_VERSIONS.from)
  assert.equal(byName.locked.expect.runsAfter, true)
  assert.equal(byName.update.expect.version, SMOKE_VERSIONS.to)
  assert.equal(byName.current.expect.downloads, 0)
  assert.equal(
    DEFAULT_LOCKED_ITEM,
    'Uninstall Videorc.exe',
    'the last item swapped: the most to undo'
  )
})

test('arguments: one source of installers, a disposable machine, sane quits', () => {
  assert.throws(() => parseSmokeArgs([]), /--binaries, --staging or --installers/)
  assert.throws(() => parseSmokeArgs(['--staging', 'a', '--installers', 'b']), /one of/)
  assert.throws(() => parseSmokeArgs(['--installers', 'b', '--build-only']), /builds from/)
  assert.throws(() => parseSmokeArgs(['--binaries', 'b']), /needs --ffmpeg/)
  assert.throws(() => parseSmokeArgs(['--staging', 'a', '--ffmpeg', 'f']), /goes with --binaries/)
  const fromBuild = parseSmokeArgs(['--binaries', 'b', '--ffmpeg', 'f', '--build-only'])
  assert.equal(fromBuild.binaries, 'b')
  assert.equal(fromBuild.ffmpeg, 'f')
  assert.throws(() => parseSmokeArgs(['--staging', 'a', '--quit-after', '5']), /at least 20/)
  assert.throws(() => parseSmokeArgs(['--staging', 'a', '--scenario', 'nope']), /unknown scenario/)
  assert.throws(() => parseSmokeArgs(['--staging', 'a', '--force']), /unknown argument/)
  const options = parseSmokeArgs([
    '--',
    '--staging',
    'C:\\s',
    DISPOSABLE_FLAG,
    '--quit-after',
    '90'
  ])
  assert.equal(options.staging, 'C:\\s')
  assert.equal(options.disposable, true)
  assert.equal(options.quitAfter, 90)
  assert.equal(options.lock, DEFAULT_LOCKED_ITEM)
  assert.equal(parseSmokeArgs(['--dry-run']).dryRun, true)
})

test('the full run refuses anything but an elevated, disposable Windows machine with no Videorc installed', () => {
  const run = parseSmokeArgs(['--installers', 'C:\\i', DISPOSABLE_FLAG])
  const ok = { options: run, platform: 'win32', elevated: true, installedVersion: '' }
  assert.equal(smokeRefusal(ok), null)
  assert.match(smokeRefusal({ ...ok, platform: 'linux' }), /run it on Windows/)
  assert.match(
    smokeRefusal({ ...ok, options: parseSmokeArgs(['--installers', 'C:\\i']) }),
    new RegExp(DISPOSABLE_FLAG)
  )
  assert.match(smokeRefusal({ ...ok, elevated: false }), /elevated/)
  assert.match(smokeRefusal({ ...ok, installedVersion: '0.39.3' }), /0\.39\.3 is installed/)
  // The plan and the unsigned build change nothing on the machine.
  assert.equal(
    smokeRefusal({ ...ok, platform: 'linux', options: parseSmokeArgs(['--dry-run']) }),
    null
  )
  assert.equal(
    smokeRefusal({
      ...ok,
      platform: 'linux',
      options: parseSmokeArgs(['--staging', 'a', '--build-only'])
    }),
    null
  )
})

test("the verdicts read the app's own updater lines", () => {
  // The strings are the Rust sources' own, so a reworded line fails here first.
  const flow = read('crates/videorc-updater/src/flow.rs')
  assert.ok(flow.includes("The downloaded update isn't signed by Videorc, so it wasn't installed."))
  assert.ok(
    flow.includes("The downloaded update didn't match what was published, so it wasn't installed.")
  )
  assert.ok(
    read('crates/videorc-app-core/src/updater/feed.rs').includes('is downloaded, checked and ready')
  )
  assert.ok(
    read('apps/videorc/src/app/update_feed.rs').includes(
      '"[videorc-app] [updater] installing {} after the quit (installer pid {})"'
    )
  )

  assert.equal(updaterVerdict([]), 'none')
  assert.equal(
    updaterVerdict([
      'INFO [updater] Verifying signature of C:\\x.exe',
      "WARN [updater] The downloaded update isn't signed by Videorc, so it wasn't installed."
    ]),
    'unsigned'
  )
  assert.equal(
    updaterVerdict([
      "[updater] The downloaded update didn't match what was published, so it wasn't installed."
    ]),
    'integrity'
  )
  assert.equal(updaterVerdict(['[updater] update 9.0.1 is downloaded, checked and ready']), 'ready')
  assert.equal(
    updaterVerdict(['update 9.0.1 is downloaded, checked and ready']),
    'none',
    'updater lines only'
  )
  assert.equal(
    installerPid(['[videorc-app] [updater] installing 9.0.1 after the quit (installer pid 4242)']),
    4242
  )
  assert.equal(
    installerPid(["[videorc-app] [updater] the Windows installer couldn't start: x"]),
    null
  )
})

const INSTALLED = (version) => ({
  version,
  displayVersion: version,
  workFolder: null,
  items: ['Uninstall Videorc.exe', 'Videorc.exe', 'resources', 'videorc-backend.exe']
})
const feedSaw = (...paths) => paths.map((p) => ({ method: 'GET', path: p, status: 200 }))
const scenario = (name) => SCENARIOS.find((candidate) => candidate.name === name)

test('judging: each scenario passes on what it expects and fails on the B7 regressions', () => {
  const ready = '[updater] update 9.0.1 is downloaded, checked and ready'
  const started = '[videorc-app] [updater] installing 9.0.1 after the quit (installer pid 7)'
  const refused = "[updater] The downloaded update isn't signed by Videorc, so it wasn't installed."

  // Refused: nothing installed.
  for (const name of ['unsigned', 'wrong-publisher']) {
    const good = judgeScenario(scenario(name), {
      lines: [refused],
      feedRequests: feedSaw('latest.yml', installerName('9.0.1')),
      install: INSTALLED('9.0.0')
    })
    assert.deepEqual(good.failures, [], name)
    const installedAnyway = judgeScenario(scenario(name), {
      lines: [ready, started],
      feedRequests: feedSaw('latest.yml', installerName('9.0.1')),
      install: INSTALLED('9.0.1')
    })
    assert.ok(installedAnyway.failures.length >= 3, name)
  }

  // Locked: the installer ran, N stays and still runs.
  const locked = {
    lines: [ready, started],
    feedRequests: feedSaw('latest.yml', installerName('9.0.1')),
    install: INSTALLED('9.0.0'),
    runsAfter: true,
    linesAfter: ['[updater] 9.0.1 was not installed, 9.0.0 kept: NotReplaced']
  }
  assert.deepEqual(judgeScenario(scenario('locked'), locked).failures, [])
  // W118: the kept version says so.
  assert.match(
    judgeScenario(scenario('locked'), { ...locked, linesAfter: [] }).failures.join(),
    /does not say the update was not installed/
  )
  // The old installer's way: half-written (the new version.txt beside a locked file).
  assert.match(
    judgeScenario(scenario('locked'), { ...locked, install: INSTALLED('9.0.1') }).failures.join(),
    /version\.txt reads 9\.0\.1, expected 9\.0\.0/
  )
  // A broken install: an item gone, the work folder left, N no longer runs.
  const broken = judgeScenario(scenario('locked'), {
    ...locked,
    install: {
      ...INSTALLED('9.0.0'),
      items: ['resources', 'Uninstall Videorc.exe'],
      workFolder: 'C:\\i\\.videorc-update'
    },
    runsAfter: false
  }).failures.join('\n')
  assert.match(broken, /Videorc\.exe is missing/)
  assert.match(broken, /work folder is still there/)
  assert.match(broken, /did not run afterwards/)

  // Update and current.
  assert.deepEqual(
    judgeScenario(scenario('update'), {
      ...locked,
      install: INSTALLED('9.0.1'),
      linesAfter: []
    }).failures,
    []
  )
  assert.match(
    judgeScenario(scenario('update'), {
      ...locked,
      install: { ...INSTALLED('9.0.1'), displayVersion: '9.0.0' }
    }).failures.join(),
    /Settings > Apps says 9\.0\.0/
  )
  assert.deepEqual(
    judgeScenario(scenario('current'), {
      lines: [],
      feedRequests: feedSaw('latest.yml'),
      install: INSTALLED('9.0.1')
    }).failures,
    []
  )
  assert.match(
    judgeScenario(scenario('current'), {
      lines: [],
      feedRequests: feedSaw('latest.yml', installerName('9.0.1')),
      install: INSTALLED('9.0.1')
    }).failures.join(),
    /1 download\(s\), expected 0/
  )
  assert.match(
    judgeScenario(scenario('current'), {
      lines: [],
      feedRequests: [],
      install: INSTALLED('9.0.1')
    }).failures.join(),
    /never asked for latest\.yml/
  )
})

test('PowerShell gets every path and name through the environment, and the trust is undone', () => {
  for (const script of [
    MAKE_CERT_SCRIPT,
    TRUST_CERT_SCRIPT,
    UNTRUST_SCRIPT,
    SIGN_SCRIPT,
    LOCK_SCRIPT,
    DISPLAY_VERSION_SCRIPT
  ]) {
    assert.equal(script.includes(SMOKE_PUBLISHER), false)
    assert.equal(script.includes('C:\\'), false)
  }
  assert.ok(MAKE_CERT_SCRIPT.includes('$env:VIDEORC_SMOKE_CERT_NAME'))
  assert.ok(MAKE_CERT_SCRIPT.includes('-Type CodeSigningCert'))
  assert.ok(MAKE_CERT_SCRIPT.includes('Cert:\\CurrentUser\\My'))
  assert.equal(
    MAKE_CERT_SCRIPT.includes('LocalMachine'),
    false,
    'making a certificate trusts nothing'
  )
  assert.ok(TRUST_CERT_SCRIPT.includes('$env:VIDEORC_SMOKE_THUMBPRINT'))
  for (const store of [
    'Cert:\\CurrentUser\\My',
    'Cert:\\LocalMachine\\Root',
    'Cert:\\LocalMachine\\TrustedPublisher'
  ]) {
    assert.ok(UNTRUST_SCRIPT.includes(store), store)
  }
  assert.ok(TRUST_CERT_SCRIPT.includes('Cert:\\LocalMachine\\Root'))
  // Win11 refuses Import-Certificate into LocalMachine\TrustedPublisher even elevated
  // (0x80070005 in the VM); the store API is allowed.
  assert.ok(TRUST_CERT_SCRIPT.includes('X509Store("TrustedPublisher", "LocalMachine")'))
  assert.ok(SIGN_SCRIPT.includes("$sig.Status -ne 'Valid'"))
  // Read share only: a rename (which needs delete access) of the held file fails.
  assert.ok(LOCK_SCRIPT.includes("'Open', 'Read', 'Read'"))
  assert.ok(DISPLAY_VERSION_SCRIPT.includes(ELECTRON_UNINSTALL_GUID))
})

test('every certificate made is known before any trust can fail, so cleanup removes it', () => {
  const names = [SMOKE_PUBLISHER, SMOKE_IMPOSTOR]
  const made = {}
  let count = 0
  const make = () => `THUMB${(count += 1)}`
  // The second certificate's trust fails: both are still recorded.
  assert.throws(
    () =>
      trustCertificates(
        names,
        {
          make,
          trust: (thumbprint) => {
            if (thumbprint === 'THUMB2') throw new Error('Import-Certificate failed')
          }
        },
        made
      ),
    /Import-Certificate failed/
  )
  assert.deepEqual(made, { [SMOKE_PUBLISHER]: 'THUMB1', [SMOKE_IMPOSTOR]: 'THUMB2' })
  // Making the second fails: the first is still recorded.
  const partial = {}
  assert.throws(
    () =>
      trustCertificates(
        names,
        {
          make: (name) => {
            if (name === SMOKE_IMPOSTOR) throw new Error('New-SelfSignedCertificate failed')
            return 'THUMB1'
          },
          trust: () => {}
        },
        partial
      ),
    /New-SelfSignedCertificate failed/
  )
  assert.deepEqual(partial, { [SMOKE_PUBLISHER]: 'THUMB1' })
  // The runner hands cleanup the same object it fills.
  const runner = read('scripts/smoke-gpui-updater-windows.mjs')
  assert.ok(runner.includes('const thumbprints = {}'))
  assert.ok(runner.includes('Object.keys(thumbprints).length > 0'))
  assert.match(
    runner,
    /trustCertificates\(\s*\[SMOKE_PUBLISHER, SMOKE_IMPOSTOR\][\s\S]*?thumbprints\s*\)/
  )
})

test('only a build with debug assertions (a console-subsystem Videorc.exe) is run', () => {
  // main.rs: the GUI subsystem only without debug assertions.
  assert.ok(
    read('apps/videorc/src/main.rs').includes(
      '#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]'
    )
  )
  assert.equal(debugBuildRefusal({ subsystemName: 'WINDOWS_CUI' }, 'Videorc.exe'), null)
  assert.match(
    debugBuildRefusal({ subsystemName: 'WINDOWS_GUI' }, 'Videorc.exe'),
    /WINDOWS_GUI build: the smoke needs a build with debug assertions/
  )
  assert.match(debugBuildRefusal(null, 'Videorc.exe'), /not a Windows program/)
  const runner = read('scripts/smoke-gpui-updater-windows.mjs')
  // Before building, and on the installed copy before the first app run.
  const build = runner.indexOf('function buildInstallers()')
  assert.ok(runner.indexOf('requireDebugBuild(', build) > build)
  const installed = runner.indexOf('requireDebugBuild(path.join(install, EXECUTABLE))')
  assert.ok(installed > 0)
  assert.ok(installed < runner.indexOf('feed = await startFakeUpdateFeed()'))
})

test('the plan names every step and never the default install folder', () => {
  const lines = describePlan(parseSmokeArgs(['--dry-run']), 'C:\\out')
  const text = lines.join('\n')
  for (const scenarioName of SCENARIOS.map((s) => s.name))
    assert.ok(text.includes(`scenario ${scenarioName}:`))
  assert.ok(text.includes(SMOKE_IMPOSTOR))
  assert.ok(text.includes('/S /D='))
  assert.equal(text.includes(DEFAULT_INSTALL_DIR), false)
  assert.ok(text.includes('removed at the end'))
  assert.ok(text.includes('console-subsystem build'))
  const feeds = feedPlan('C:\\out')
  assert.equal(feeds.signed.signer, SMOKE_PUBLISHER)
  assert.equal(feeds.unsigned.signer, null)
  assert.equal(feeds.installer, 'Videorc-9.0.1-win-x64.exe')
  assert.ok(
    JSON.parse(read('package.json')).scripts['smoke:gpui-updater:windows'].includes(
      'scripts/smoke-gpui-updater-windows.mjs'
    )
  )
})
