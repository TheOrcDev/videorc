// smoke:gpui-updater:windows (plan 260 WC-4.3, gap B7): the pure parts of the
// Windows updater smoke. The runner is scripts/smoke-gpui-updater-windows.mjs;
// everything here is decided without touching the machine, so it is tested on
// every platform (gpui-windows-updater-smoke.test.mjs).
//
// The smoke installs build N into a folder of its own, serves N+1 from a feed
// on 127.0.0.1, and lets the app's own updater do the rest at each quit:
//
//   unsigned          N+1 carries no signature: refused, nothing installed.
//   wrong-publisher   N+1 is signed by a trusted certificate with another name:
//                     refused, nothing installed.
//   locked            N+1 is good, but a file of N is held open (no delete
//                     share), so the installer's swap cannot move it: every
//                     item goes back, N is unchanged, and N still runs.
//   update            N+1 is good: at the quit the installer swaps it in.
//   current           The installed N+1 asks once and downloads nothing.

import path from 'node:path'

/** What the two test builds are released as (far above any real version). */
export const SMOKE_VERSIONS = Object.freeze({ from: '9.0.0', to: '9.0.1' })

/** The trusted test publisher's subject name, and a trusted impostor's. */
export const SMOKE_PUBLISHER = 'Videorc Updater Smoke Publisher'
export const SMOKE_IMPOSTOR = 'Videorc Updater Smoke Impostor'

/** The installed item held open in the `locked` scenario (swapped last, so the most is undone). */
export const DEFAULT_LOCKED_ITEM = 'Uninstall Videorc.exe'

/** The flag that says the machine is disposable: the smoke trusts a test certificate machine-wide. */
export const DISPOSABLE_FLAG = '--disposable-machine'

export const SCENARIOS = Object.freeze([
  {
    name: 'unsigned',
    feed: 'unsigned',
    expect: { verdict: 'unsigned', installs: false, version: SMOKE_VERSIONS.from }
  },
  {
    name: 'wrong-publisher',
    feed: 'impostor',
    expect: { verdict: 'unsigned', installs: false, version: SMOKE_VERSIONS.from }
  },
  {
    name: 'locked',
    feed: 'signed',
    lock: true,
    expect: {
      verdict: 'ready',
      installs: true,
      version: SMOKE_VERSIONS.from,
      runsAfter: true,
      saysKept: true
    }
  },
  {
    name: 'update',
    feed: 'signed',
    expect: { verdict: 'ready', installs: true, version: SMOKE_VERSIONS.to, runsAfter: true }
  },
  {
    name: 'current',
    feed: 'signed',
    expect: { verdict: 'none', installs: false, version: SMOKE_VERSIONS.to, downloads: 0 }
  }
])

export const USAGE = `pnpm smoke:gpui-updater:windows -- ${DISPOSABLE_FLAG} (--binaries <dir> --ffmpeg <dir> | --staging <win-unpacked> | --installers <dir>) [options]

  --binaries <dir>      a build with debug assertions on (the loopback feed and test publisher
                        exist only there): Videorc.exe, videorc-backend.exe (and videorc-mcp.exe),
                        as gpui-windows.yml's debug-build artifact holds them under target/debug
  --ffmpeg <dir>        the bundled FFmpeg folder for --binaries (vendor/ffmpeg/windows-x64)
  --staging <dir>       or: a staged package folder (win-unpacked) of such a build
  --installers <dir>    or: two unsigned installers already built by --build-only,
                        Videorc-${SMOKE_VERSIONS.from}-win-x64.exe and Videorc-${SMOKE_VERSIONS.to}-win-x64.exe
  --makensis <file>     makensis(.exe) for --binaries or --staging (default: on PATH)
  --out <dir>           evidence folder (default output/gpui-updater-windows)
  --quit-after <s>      how long each app run lasts before its quit installs (default 120)
  --lock <item>         the installed item held open in the locked scenario (default ${DEFAULT_LOCKED_ITEM})
  --scenario <name>     run one scenario after the install (${SCENARIOS.map((s) => s.name).join(', ')})
  --build-only          make the two unsigned installers into <out>/unsigned and stop (any platform)
  --dry-run             print the plan and stop: nothing is built, trusted, installed or run
  ${DISPOSABLE_FLAG}  required to run: the smoke adds two test certificates to the
                        machine's Root and TrustedPublisher stores (removed at the end)`

export function parseSmokeArgs(argv) {
  const options = { quitAfter: 120, lock: DEFAULT_LOCKED_ITEM }
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    const value = () => {
      index += 1
      if (index >= argv.length) throw new Error(`${arg} needs a value`)
      return argv[index]
    }
    switch (arg) {
      case '--binaries':
        options.binaries = value()
        break
      case '--ffmpeg':
        options.ffmpeg = value()
        break
      case '--staging':
        options.staging = value()
        break
      case '--installers':
        options.installers = value()
        break
      case '--makensis':
        options.makensis = value()
        break
      case '--out':
        options.out = value()
        break
      case '--quit-after': {
        const seconds = Number(value())
        if (!Number.isFinite(seconds) || seconds < 20)
          throw new Error('--quit-after must be at least 20')
        options.quitAfter = seconds
        break
      }
      case '--lock':
        options.lock = value()
        break
      case '--scenario': {
        const name = value()
        if (!SCENARIOS.some((scenario) => scenario.name === name)) {
          throw new Error(`unknown scenario ${name}`)
        }
        options.scenario = name
        break
      }
      case '--build-only':
        options.buildOnly = true
        break
      case '--dry-run':
        options.dryRun = true
        break
      case DISPOSABLE_FLAG:
        options.disposable = true
        break
      case '-h':
      case '--help':
        options.help = true
        break
      default:
        throw new Error(`unknown argument ${arg}\n\n${USAGE}`)
    }
  }
  const sources = ['binaries', 'staging', 'installers'].filter((name) => options[name])
  if (!options.help && sources.length === 0 && !options.dryRun) {
    throw new Error(`pass --binaries, --staging or --installers\n\n${USAGE}`)
  }
  if (sources.length > 1) throw new Error(`pass one of --${sources.join(', --')}`)
  if (options.binaries && !options.ffmpeg) throw new Error('--binaries needs --ffmpeg')
  if (options.ffmpeg && !options.binaries) throw new Error('--ffmpeg goes with --binaries')
  if (options.buildOnly && options.installers) {
    throw new Error('--build-only builds from --binaries or --staging')
  }
  return options
}

/**
 * Why the smoke must not run here, or null. The full run changes machine-wide
 * trust and installs into the person's per-user registry keys, so it runs only
 * on a disposable Windows machine with no Videorc installed, elevated.
 */
export function smokeRefusal({ options, platform, elevated, installedVersion }) {
  if (options.dryRun || options.buildOnly) return null
  if (platform !== 'win32')
    return 'the updater smoke installs and runs Windows builds: run it on Windows'
  if (!options.disposable) {
    return `pass ${DISPOSABLE_FLAG}: the smoke trusts test certificates machine-wide (a clean VM, never a PC someone uses)`
  }
  if (!elevated)
    return 'run it elevated: trusting the test certificates needs the LocalMachine stores'
  if (installedVersion) {
    return `Videorc ${installedVersion} is installed for this user; the smoke would update it. Use a clean VM.`
  }
  return null
}

/** The installer file names the smoke builds and serves. */
export function installerName(version) {
  return `Videorc-${version}-win-x64.exe`
}

/**
 * The four feed folders: what each serves as N+1, and how its installer is
 * signed. Signing changes the bytes, so each feed is written after signing.
 */
export function feedPlan(out) {
  const to = SMOKE_VERSIONS.to
  return {
    unsigned: { dir: path.join(out, 'feed', 'unsigned'), signer: null },
    impostor: { dir: path.join(out, 'feed', 'impostor'), signer: SMOKE_IMPOSTOR },
    signed: { dir: path.join(out, 'feed', 'signed'), signer: SMOKE_PUBLISHER },
    installer: installerName(to)
  }
}

/** The updater's verdict in the app's lines: the last one wins. */
export function updaterVerdict(lines) {
  let verdict = 'none'
  for (const line of lines) {
    if (!line.includes('[updater]')) continue
    if (/isn't signed by Videorc, so it wasn't installed/.test(line)) verdict = 'unsigned'
    else if (/didn't match what was published/.test(line)) verdict = 'integrity'
    else if (/update \S+ is downloaded, checked and ready/.test(line)) verdict = 'ready'
  }
  return verdict
}

/** The installer the app started at the quit, from its own line. */
export function installerPid(lines) {
  for (const line of lines) {
    const match = /\[updater\] installing \S+ after the quit \(installer pid (\d+)\)/.exec(line)
    if (match) return Number(match[1])
  }
  return null
}

/**
 * Judges one scenario from what the feed saw, the app said, and the install
 * folder looks like afterwards. `install` is
 * `{ version, items, workFolder, displayVersion }` read after the installer
 * finished; `runsAfter` is whether the installed version ran for its full run,
 * and `linesAfter` what it said then (W118: a kept version says why, and only
 * then).
 */
export function judgeScenario(
  scenario,
  { lines, feedRequests, install, runsAfter, linesAfter = [] }
) {
  const failures = []
  const verdict = updaterVerdict(lines)
  const { expect } = scenario
  const feedFile = feedRequests.filter((request) => request.path === 'latest.yml')
  const downloads = feedRequests.filter((request) => request.path.endsWith('.exe'))
  if (feedFile.length === 0) failures.push('the app never asked for latest.yml')
  if (verdict !== expect.verdict)
    failures.push(`the updater said ${verdict}, expected ${expect.verdict}`)
  if (expect.downloads !== undefined && downloads.length !== expect.downloads) {
    failures.push(`${downloads.length} download(s), expected ${expect.downloads}`)
  }
  const pid = installerPid(lines)
  if (expect.installs && pid === null)
    failures.push('the app did not start the installer at the quit')
  if (!expect.installs && pid !== null) failures.push(`the app started an installer (pid ${pid})`)
  if (install.version !== expect.version) {
    failures.push(`version.txt reads ${install.version}, expected ${expect.version}`)
  }
  if (install.displayVersion !== expect.version) {
    failures.push(`Settings > Apps says ${install.displayVersion}, expected ${expect.version}`)
  }
  if (install.workFolder)
    failures.push(`the update's work folder is still there (${install.workFolder})`)
  for (const item of ['Videorc.exe', 'videorc-backend.exe', 'resources', 'Uninstall Videorc.exe']) {
    if (!install.items.includes(item)) failures.push(`${item} is missing from the install`)
  }
  if (expect.runsAfter && runsAfter === false)
    failures.push('the installed version did not run afterwards')
  const saidKept = linesAfter.some((line) => /\[updater\] \S+ was not installed, /.test(line))
  if (expect.runsAfter && saidKept !== Boolean(expect.saysKept)) {
    failures.push(
      saidKept
        ? 'the new version says an update was not installed'
        : 'the kept version does not say the update was not installed'
    )
  }
  return { verdict, installerPid: pid, failures }
}

// PowerShell snippets. Every path and name reaches PowerShell through the
// environment, never inside the script text, so no quoting can break out.

/**
 * Makes one self-signed code-signing certificate in CurrentUser\\My and
 * prints its thumbprint. Trusting it is a separate step (`TRUST_CERT_SCRIPT`),
 * so the smoke knows every certificate it made before any trust can fail.
 */
export const MAKE_CERT_SCRIPT = [
  "$ErrorActionPreference = 'Stop'",
  '$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=$env:VIDEORC_SMOKE_CERT_NAME" -CertStoreLocation Cert:\\CurrentUser\\My -NotAfter (Get-Date).AddDays(2)',
  '[Console]::Out.Write($cert.Thumbprint)'
].join('\n')

/** Trusts one certificate `MAKE_CERT_SCRIPT` made, machine-wide. */
export const TRUST_CERT_SCRIPT = [
  "$ErrorActionPreference = 'Stop'",
  '$cert = Get-Item -LiteralPath (Join-Path Cert:\\CurrentUser\\My $env:VIDEORC_SMOKE_THUMBPRINT)',
  '$file = Join-Path $env:VIDEORC_SMOKE_OUT ("$($cert.Thumbprint).cer")',
  '$null = Export-Certificate -Cert $cert -FilePath $file',
  '$null = Import-Certificate -FilePath $file -CertStoreLocation Cert:\\LocalMachine\\Root',
  '$tp = New-Object Security.Cryptography.X509Certificates.X509Store("TrustedPublisher", "LocalMachine"); $tp.Open("ReadWrite"); $tp.Add((New-Object Security.Cryptography.X509Certificates.X509Certificate2 $file)); $tp.Close()'
].join('\n')

/**
 * Makes and trusts each certificate in turn, recording each thumbprint in
 * `made` as soon as it exists: when a later step throws, `made` still names
 * every certificate to remove.
 */
export function trustCertificates(names, { make, trust }, made) {
  for (const name of names) {
    made[name] = make(name)
    trust(made[name])
  }
  return made
}

/**
 * Only a build with debug assertions honours the loopback feed and the test
 * publisher; any other build would check the real feed. Such a build is a
 * console-subsystem Videorc.exe (`apps/videorc/src/main.rs` sets the GUI
 * subsystem only without debug assertions). `pe` is `readPeFile`'s answer.
 */
export function debugBuildRefusal(pe, file) {
  if (!pe) return `${file} is not a Windows program`
  if (pe.subsystemName !== 'WINDOWS_CUI') {
    return `${file} is a ${pe.subsystemName} build: the smoke needs a build with debug assertions on (a console-subsystem Videorc.exe), the only kind that reads the loopback feed instead of the real one`
  }
  return null
}

/** Removes the certificates the smoke made, from every store it used. */
export const UNTRUST_SCRIPT = [
  "$ErrorActionPreference = 'Continue'",
  "foreach ($thumb in ($env:VIDEORC_SMOKE_THUMBPRINTS -split ',')) {",
  '  if (-not $thumb) { continue }',
  "  foreach ($store in @('Cert:\\CurrentUser\\My', 'Cert:\\LocalMachine\\Root', 'Cert:\\LocalMachine\\TrustedPublisher')) {",
  '    $path = Join-Path $store $thumb',
  '    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }',
  '  }',
  '}'
].join('\n')

/** Signs one file with one of the smoke's certificates; fails unless the signature reads Valid. */
export const SIGN_SCRIPT = [
  "$ErrorActionPreference = 'Stop'",
  '$cert = Get-Item -LiteralPath (Join-Path Cert:\\CurrentUser\\My $env:VIDEORC_SMOKE_THUMBPRINT)',
  '$sig = Set-AuthenticodeSignature -LiteralPath $env:VIDEORC_SMOKE_FILE -Certificate $cert -HashAlgorithm SHA256',
  'if ($sig.Status -ne \'Valid\') { throw "signing $env:VIDEORC_SMOKE_FILE: $($sig.Status) $($sig.StatusMessage)" }'
].join('\n')

/**
 * Holds one file open for reading with no write or delete share (as a
 * program reading it would), prints LOCKED, and keeps it until its input
 * closes. The installer's rename of that item then fails.
 */
export const LOCK_SCRIPT = [
  "$ErrorActionPreference = 'Stop'",
  "$handle = [System.IO.File]::Open($env:VIDEORC_SMOKE_FILE, 'Open', 'Read', 'Read')",
  "[Console]::Out.WriteLine('LOCKED')",
  '[Console]::Out.Flush()',
  '$null = [Console]::In.ReadToEnd()',
  '$handle.Dispose()'
].join('\n')

/** Reads the installed version as Settings > Apps shows it (the Electron GUID's per-user Uninstall key). */
export const DISPLAY_VERSION_SCRIPT = [
  "$ErrorActionPreference = 'SilentlyContinue'",
  "$key = 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\dc132180-0846-56c7-9bcd-5739e177950a'",
  '$value = (Get-ItemProperty -LiteralPath $key -Name DisplayVersion).DisplayVersion',
  'if ($value) { [Console]::Out.Write($value) }'
].join('\n')

/** Whether this PowerShell runs elevated. */
export const ELEVATED_SCRIPT =
  '[Console]::Out.Write(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))'

/** The plan the dry run prints. */
export function describePlan(options, out) {
  const feeds = feedPlan(out)
  const lines = [
    `versions: N ${SMOKE_VERSIONS.from}, N+1 ${SMOKE_VERSIONS.to} (same binaries, version.txt differs)`,
    options.installers
      ? `installers: ${options.installers}`
      : `build: a staging of ${options.binaries ?? options.staging ?? '<--binaries dir>'}, then two unsigned installers with ${options.makensis ?? 'makensis on PATH'}`,
    'check: Videorc.exe must be a console-subsystem build (debug assertions on), before building and again once N is installed; any other build is refused',
    `trust: two self-signed code-signing certificates (CN=${SMOKE_PUBLISHER}, CN=${SMOKE_IMPOSTOR}) in CurrentUser\\My, LocalMachine\\Root and LocalMachine\\TrustedPublisher; removed at the end`,
    `sign: N and N+1 by ${SMOKE_PUBLISHER}; a copy of N+1 by ${SMOKE_IMPOSTOR}; a copy left unsigned`,
    `feeds: ${feeds.unsigned.dir}, ${feeds.impostor.dir}, ${feeds.signed.dir} (latest.yml + ${feeds.installer}), served on 127.0.0.1`,
    `install: N silently into ${path.join(out, 'install')} (/S /D=), never the default folder`,
    `app runs: ${path.join(out, 'install', 'Videorc.exe')} --profile <out>\\<scenario>\\profile --quit-after ${options.quitAfter}, VIDEORC_UPDATE_FEED_URL=<feed>, VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME=${SMOKE_PUBLISHER}`
  ]
  for (const scenario of SCENARIOS) {
    if (options.scenario && options.scenario !== scenario.name) continue
    const e = scenario.expect
    lines.push(
      `scenario ${scenario.name}: feed ${scenario.feed}${scenario.lock ? `, ${options.lock} held open` : ''}; expect updater ${e.verdict}, ${e.installs ? 'installer started at the quit' : 'no installer'}, version.txt and DisplayVersion ${e.version}${e.runsAfter ? ', the installed version runs afterwards' : ''}${e.downloads === 0 ? ', no download' : ''}`
    )
  }
  lines.push("cleanup: the installed copy's uninstaller (/S), then the certificates")
  return lines
}
