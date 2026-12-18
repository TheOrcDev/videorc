// The Windows crossover proof's pure parts (Windows gaps B2/B3, the Windows
// port of plan 260 S5.0's `crossover-proof.mjs`): its options, how the
// Windows-only facts (Settings > Apps, shortcuts, the `videorc://` handler,
// the install folder, Authenticode, the DPAPI secret store) are read and
// judged, how before and after are compared, and when a run is the proof.
// The runner is `scripts/crossover-proof-windows.mjs`; everything here is
// tested on any OS (`crossover-proof-windows.test.mjs`).

import { bridgeHandoffProblems, plainVersion } from './gpui-bridge-version.mjs'
import {
  APP_NAME,
  ELECTRON_UNINSTALL_GUID,
  EXECUTABLE,
  LEGACY_ELECTRON_DIRS,
  LEGACY_ELECTRON_FILES,
  UNINSTALLER_EXE,
  URL_SCHEME
} from './gpui-windows-bundle.mjs'
import {
  canonicalJson,
  compareStates,
  PROBE_RECORDING,
  PROBE_SETTINGS,
  RECORDINGS_FOLDER_KEY,
  same
} from './crossover-proof.mjs'

export { ELECTRON_UNINSTALL_GUID }

/**
 * The settings a Windows run seeds: the macOS proof's shapes, with the custom
 * recordings folder (plan 262 B1) a real Windows folder of this run, so the
 * Electron build's own launch in the update step finds it and leaves it alone.
 */
export function windowsProbeSettings(takesDir) {
  return {
    put: {
      ...PROBE_SETTINGS.put,
      [RECORDINGS_FOLDER_KEY]: JSON.stringify({ path: takesDir, displayName: 'Takes' })
    },
    delete: [...PROBE_SETTINGS.delete]
  }
}

/** The scene library key (`videorc.scenes.v2`, JSON text in a string). */
export const SCENES_KEY = 'videorc.scenes.v2'

/** The scene BEFORE adds to the library Electron wrote, cloned from its first scene. */
export const PROBE_SCENE = Object.freeze({ id: 'crossover-proof-scene', name: 'Crossover scene ✓' })

/**
 * A stream key put in the secret store by the Electron build's backend
 * (`streamTargets.manualKey.store`): on Windows the store is DPAPI, so the GPUI
 * backend reading back the same masked hint proves it can decrypt what
 * Electron wrote, without a real account. The key is a fixture, never a real
 * one, and only its masked tail is ever read back.
 */
export const PROBE_STREAM_KEY = Object.freeze({
  targetId: 'crossover-proof',
  streamKey: 'crossover-proof-fixture-key-7319',
  hint: '7319'
})

/** The first bytes of a DPAPI-protected secret store (`secrets.rs`, `MAGIC`). */
export const DPAPI_STORE_MAGIC = 'videorc-secrets:dpapi:1\n'

/** What electron-updater logs when the downloaded installer is not signed by the app's publisher. */
export const WINDOWS_REFUSAL_PATTERN =
  /not signed by the application owner|signature status \S+ is not Valid|publisherNames: /i

const USAGE = [
  'Usage (Windows, in a clean Windows account or a VM reverted to a clean snapshot):',
  '  node scripts/crossover-proof.mjs --ack-clean-machine',
  '    (--electron-installer <Videorc-X-win-x64.exe> | --electron-installed)',
  '    --gpui-installer <Videorc-Y-win-x64.exe>',
  '    [--path bridge|installer] [--profile-mode isolated|account] [--ack-clean-account]',
  '    [--sign-in none|fake|existing] [--simulate-swap | --no-simulate-swap]',
  '    [--feed-version <x.y.z>] [--gpui-stage <win-unpacked dir>]',
  '    [--first-run-ms <n>] [--skip-first-run] [--download-settle-ms <n>]',
  '  node scripts/crossover-proof.mjs --windows-steps   (what the VM lane and the owner run)'
].join('\n')

/** The options a run takes, checked. Throws with the usage on anything wrong. */
export function parseWindowsArgs(argv) {
  const has = (name) => argv.includes(name)
  const flag = (name, fallback = null) => {
    const at = argv.indexOf(name)
    if (at < 0) return fallback
    const value = argv[at + 1]
    if (value === undefined || value.startsWith('--')) throw new Error(`${name} needs a value.`)
    return value
  }
  const fail = (message) => {
    throw new Error(`${message}\n${USAGE}`)
  }
  if (!has('--ack-clean-machine')) {
    fail(
      'The Windows proof installs Videorc for this Windows account (HKCU, the Start menu, ' +
        '%LOCALAPPDATA%\\Programs\\Videorc), and --electron-installed updates the Videorc installed there. ' +
        'Never run it on a Windows account someone uses day to day: only in a VM reverted to a clean ' +
        'snapshot or a Windows account made for this run, and say so with --ack-clean-machine.'
    )
  }
  const electronInstaller = flag('--electron-installer')
  const electronInstalled = has('--electron-installed')
  if (Boolean(electronInstaller) === electronInstalled) {
    fail('Pass exactly one of --electron-installer <exe> and --electron-installed.')
  }
  const gpuiInstaller = flag('--gpui-installer')
  if (!gpuiInstaller) fail('Pass --gpui-installer <Videorc-Y-win-x64.exe>.')
  const path = flag('--path', 'bridge')
  if (!['bridge', 'installer'].includes(path)) fail('--path is bridge or installer.')
  const profileMode = flag('--profile-mode', 'isolated')
  if (!['isolated', 'account'].includes(profileMode)) fail('--profile-mode is isolated or account.')
  if (profileMode === 'account' && !has('--ack-clean-account')) {
    fail(
      'A run in --profile-mode account reads and writes %APPDATA%\\Videorc of this account. Run it only ' +
        'in a clean Windows account, and say so with --ack-clean-account.'
    )
  }
  const signIn = flag('--sign-in', profileMode === 'account' ? 'existing' : 'none')
  if (!['none', 'fake', 'existing'].includes(signIn)) fail('--sign-in is none, fake or existing.')
  if (has('--simulate-swap') && has('--no-simulate-swap')) {
    fail('Pass at most one of --simulate-swap and --no-simulate-swap.')
  }
  const simulateSwap = path === 'bridge' && has('--simulate-swap')
  const feedVersion = flag('--feed-version')
  if (feedVersion !== null && !plainVersion(feedVersion)) {
    fail('--feed-version is a plain x.y.z.')
  }
  const number = (name, fallback) => {
    const value = Number(flag(name, String(fallback)))
    if (!Number.isFinite(value) || value < 0) fail(`${name} is a number of milliseconds.`)
    return value
  }
  return {
    electronInstaller,
    electronInstalled,
    gpuiInstaller,
    gpuiStage: flag('--gpui-stage'),
    path,
    profileMode,
    signIn,
    simulateSwap,
    feedVersion,
    skipFirstRun: has('--skip-first-run'),
    firstRunMs: number('--first-run-ms', 90_000),
    settleMs: number('--download-settle-ms', 20_000)
  }
}

/** `0.38.0` from `Videorc-0.38.0-win-x64.exe` (the release and GPUI installer names), else null. */
export function installerVersionFromName(fileName) {
  const match = /^Videorc-(\d+\.\d+\.\d+)-win-x64\.exe$/i.exec(String(fileName ?? ''))
  return match && plainVersion(match[1]) ? match[1] : null
}

/**
 * The version the loopback GPUI feed serves. The GPUI installer's own version
 * when the Electron build would be offered it (plain x.y.z, strictly above).
 * `--feed-version` lets a dry run hand over a GPUI installer that is not above
 * the Electron build (a GPUI build of the same commit has the same version;
 * no public Windows Electron Alpha can start the run, the newest, 0.38.0-alpha.1,
 * predates the bridge code): electron-updater compares the feed's version, not
 * the installer's, so the hand-over still runs, and the run is labelled.
 */
export function windowsFeedPlan({ electronVersion, gpuiVersion, feedVersion = null }) {
  if (feedVersion === null) {
    const problems = bridgeHandoffProblems({ bridgeVersion: electronVersion, gpuiVersion })
    if (problems.length > 0) {
      throw new Error(
        `The Electron build would never hand over: ${problems.join('; ')} ` +
          '(for a dry run, pass --feed-version with a version above the Electron build).'
      )
    }
    return { feedVersion: gpuiVersion, matchesInstaller: true }
  }
  const problems = bridgeHandoffProblems({
    bridgeVersion: electronVersion,
    gpuiVersion: feedVersion
  })
  if (problems.length > 0) throw new Error(`--feed-version ${feedVersion}: ${problems.join('; ')}`)
  return { feedVersion, matchesInstaller: feedVersion === gpuiVersion }
}

/**
 * What `Get-AuthenticodeSignature` said, as the proof needs it. `Status` is
 * the enum's number (0 is Valid) or its name. `valid` only for a valid
 * signature with a signer.
 */
export function parseAuthenticode(output) {
  const status = output?.Status
  const subject = typeof output?.Subject === 'string' ? output.Subject.trim() : ''
  const commonName =
    /(?:^|,\s*)CN=("[^"]*"|[^,]*)/.exec(subject)?.[1]?.replace(/^"|"$/g, '') ?? null
  if (status === 0 || status === 'Valid') {
    return subject
      ? { signature: 'valid', subject, commonName }
      : { signature: 'invalid', subject: null, commonName: null }
  }
  if (status === 2 || status === 'NotSigned') {
    return { signature: 'unsigned', subject: null, commonName: null }
  }
  return { signature: 'invalid', subject: subject || null, commonName }
}

const normalizeDir = (value) =>
  String(value ?? '')
    .trim()
    .replace(/^"|"$/g, '')
    .replace(/\//g, '\\')
    .replace(/\\+$/, '')
    .toLowerCase()

/** The Uninstall entries Settings > Apps lists as Videorc (any hive, any key). */
export function videorcAppsEntries(entries) {
  return (entries ?? []).filter((entry) =>
    new RegExp(`^${APP_NAME}\\b`, 'i').test(String(entry?.DisplayName ?? '').trim())
  )
}

/**
 * Settings > Apps after the crossover: exactly one Videorc, under Electron's
 * Uninstall GUID (the GPUI installer reuses it), at the GPUI version, pointing
 * at this install and its uninstaller.
 */
export function appsEntryProblems({ entries, gpuiVersion, installDir }) {
  const videorc = videorcAppsEntries(entries)
  const problems = []
  if (videorc.length !== 1) {
    problems.push(
      `Settings > Apps lists ${videorc.length} Videorc entries (${videorc
        .map((entry) => `${entry.DisplayName} ${entry.DisplayVersion ?? '?'} [${entry.key}]`)
        .join('; ')}), not one`
    )
  }
  const [entry] = videorc
  if (!entry) return problems
  if (String(entry.key ?? '').toLowerCase() !== ELECTRON_UNINSTALL_GUID) {
    problems.push(
      `the Videorc entry is under ${entry.key}, not Electron's ${ELECTRON_UNINSTALL_GUID}`
    )
  }
  if (entry.DisplayVersion !== gpuiVersion) {
    problems.push(`the Videorc entry says version ${entry.DisplayVersion}, not ${gpuiVersion}`)
  }
  if (installDir && normalizeDir(entry.InstallLocation) !== normalizeDir(installDir)) {
    problems.push(
      `the Videorc entry's InstallLocation is ${entry.InstallLocation}, not ${installDir}`
    )
  }
  if (!String(entry.UninstallString ?? '').includes(UNINSTALLER_EXE)) {
    problems.push(`the Videorc entry's UninstallString does not run ${UNINSTALLER_EXE}`)
  }
  return problems
}

/** Start menu and desktop shortcuts named Videorc: one each place at most, each at the GPUI app. */
export function shortcutProblems({ shortcuts, installDir }) {
  const problems = []
  const app = normalizeDir(`${installDir}\\${EXECUTABLE}`)
  const startMenu = (shortcuts ?? []).filter((shortcut) => shortcut.place === 'start-menu')
  if (startMenu.length !== 1) {
    problems.push(
      `the Start menu has ${startMenu.length} Videorc shortcuts (${startMenu.map((s) => s.path).join('; ')}), not one`
    )
  }
  const desktop = (shortcuts ?? []).filter((shortcut) => shortcut.place === 'desktop')
  if (desktop.length > 1) problems.push(`the desktop has ${desktop.length} Videorc shortcuts`)
  for (const shortcut of shortcuts ?? []) {
    if (normalizeDir(shortcut.target) !== app) {
      problems.push(`${shortcut.path} opens ${shortcut.target}, not ${installDir}\\${EXECUTABLE}`)
    }
  }
  return problems
}

/** `videorc://` opens the GPUI app in this install. */
export function protocolProblems({ command, installDir }) {
  const app = `${installDir}\\${EXECUTABLE}`.toLowerCase()
  const text = String(command ?? '').toLowerCase()
  if (!text) return [`${URL_SCHEME}:// has no open command`]
  return text.includes(app) ? [] : [`${URL_SCHEME}:// opens ${command}, not ${app}`]
}

const toPosix = (file) => String(file).replace(/\\/g, '/').replace(/^\/+/, '')
const legacyFiles = LEGACY_ELECTRON_FILES.map((file) => toPosix(file).toLowerCase())
const legacyDirs = LEGACY_ELECTRON_DIRS.map((dir) => `${toPosix(dir).toLowerCase()}/`)
const ELECTRON_SHAPES = [
  /\.pak$/i,
  /\.asar$/i,
  /^locales\//i,
  /^swiftshader\//i,
  /^LICENSES?\.(electron|chromium)/i
]

/**
 * Files in the install folder after the crossover that belong to Electron.
 * Always: anything on the GPUI installer's own clean-up list
 * (`LEGACY_ELECTRON_FILES`/`DIRS`) and anything Electron-shaped (`.pak`,
 * `.asar`, `locales\`, ...). With the GPUI staging tree (`--gpui-stage`):
 * every file the GPUI install does not ship, but its uninstaller.
 */
export function electronLeftovers({ files, stageFiles = null }) {
  const stage = stageFiles ? new Set(stageFiles.map((file) => toPosix(file).toLowerCase())) : null
  const uninstaller = UNINSTALLER_EXE.toLowerCase()
  return (files ?? [])
    .map(toPosix)
    .filter((file) => {
      const lower = file.toLowerCase()
      if (lower === uninstaller) return false
      if (legacyFiles.includes(lower)) return true
      if (legacyDirs.some((dir) => lower.startsWith(dir))) return true
      if (ELECTRON_SHAPES.some((shape) => shape.test(file))) return true
      return stage !== null && !stage.has(lower)
    })
    .sort()
}

/** Which app the install folder holds: `gpui`, `electron` or `other`. */
export function installedApp({ versionTxt, gpuiVersion, appAsarExists, gpuiBackendExists }) {
  if (appAsarExists) return 'electron'
  if (String(versionTxt ?? '').trim() === gpuiVersion && gpuiBackendExists) return 'gpui'
  return 'other'
}

/** How the secret store's file starts: `dpapi`, `plaintext`, `missing` or `unknown`. */
export function secretStoreFormat(bytes) {
  if (bytes === null || bytes === undefined) return 'missing'
  const buffer = Buffer.from(bytes)
  if (buffer.subarray(0, DPAPI_STORE_MAGIC.length).toString('latin1') === DPAPI_STORE_MAGIC) {
    return 'dpapi'
  }
  const text = buffer.toString('utf8').trimStart()
  return text.startsWith('{') ? 'plaintext' : 'unknown'
}

/** The scene library as the proof judges it: ids and names, and the probe scene itself. */
export function scenesView(entries) {
  let library = null
  try {
    library = JSON.parse(entries?.[SCENES_KEY] ?? 'null')
  } catch {
    library = null
  }
  const scenes = Array.isArray(library?.scenes) ? library.scenes : []
  return {
    list: scenes.map((scene) => ({ id: scene?.id ?? null, name: scene?.name ?? null })),
    probe: scenes.find((scene) => scene?.id === PROBE_SCENE.id) ?? null
  }
}

/**
 * The library text with the probe scene added: Electron's own first scene,
 * cloned, with the probe's id and name, so it is a scene Electron itself
 * reads back. Null when Electron has written no scene library yet.
 */
export function libraryWithProbeScene(text) {
  let library = null
  try {
    library = JSON.parse(text ?? 'null')
  } catch {
    return null
  }
  if (!Array.isArray(library?.scenes) || library.scenes.length === 0) return null
  const scenes = library.scenes.filter((scene) => scene?.id !== PROBE_SCENE.id)
  return JSON.stringify({
    ...library,
    scenes: [...scenes, { ...structuredClone(library.scenes[0]), ...PROBE_SCENE }]
  })
}

/** The stream key as the store answers for it: present, and its masked tail. */
export function streamKeyView(result) {
  const hint = typeof result?.streamKeyHint === 'string' ? result.streamKeyHint : null
  return {
    present: result?.streamKeyPresent === true,
    tail: hint ? hint.replace(/[^0-9A-Za-z]/g, '').slice(-4) : null
  }
}

/**
 * Before against after. The settings this run set, the scene it saved, the
 * sign-in, the stream key, the grants and the Library are judged exactly
 * (`compareStates`). Every other setting must still be there; its value may
 * change, because the Electron build itself runs once more (the bridge launch)
 * between the before-read and the swap, and is listed, not judged. The secret
 * store must be DPAPI-protected on both sides.
 */
export function compareWindowsStates(before, after, probeSettings) {
  const base = compareStates(before, after)
  const judgedKeys = new Set([
    ...Object.keys(probeSettings.put),
    ...probeSettings.delete,
    SCENES_KEY
  ])
  const items = base.items.map((item) => {
    if (item.area !== 'settings' || judgedKeys.has(item.name)) return { ...item, judged: true }
    // A setting the update lost always counts; one that only changed or was added is listed.
    const lost = item.before !== null && item.after === null
    return { ...item, judged: lost }
  })
  // The whole library text is listed; its scenes are judged one by one.
  const sceneItem = items.find((item) => item.area === 'settings' && item.name === SCENES_KEY)
  if (sceneItem) sceneItem.judged = false
  const add = (area, name, was, now) =>
    items.push({ area, name, before: was, after: now, same: same(was, now), judged: true })
  add('scenes', 'scene ids and names', before.scenes.list, after.scenes.list)
  add('scenes', PROBE_SCENE.name, before.scenes.probe, after.scenes.probe)
  add('secrets', 'stream key', before.streamKey, after.streamKey)
  add('secrets', 'store format', before.secretStore, after.secretStore)
  const judged = items.filter((item) => item.judged)
  return {
    items,
    ok: judged.every((item) => item.same) && after.secretStore === 'dpapi'
  }
}

/** What the seeding must have left, or why it did not: checked before the update. */
export function windowsSeedFailures(state, { signIn, probeSettings }) {
  const failures = []
  for (const [key, value] of Object.entries(probeSettings.put)) {
    if (probeSettings.delete.includes(key)) continue
    if (canonicalJson(state.settings.entries[key]) !== canonicalJson(value)) {
      failures.push(`the setting ${key} did not read back as it was set`)
    }
  }
  for (const key of probeSettings.delete) {
    if (key in state.settings.entries) failures.push(`the deleted setting ${key} is still there`)
  }
  if (signIn !== 'none' && state.account.status !== 'signed-in') {
    failures.push(`the account is ${state.account.status ?? 'unknown'}, not signed-in`)
  }
  if (!state.scenes.probe) failures.push(`the scene library has no ${PROBE_SCENE.name}`)
  if (!state.streamKey.present || state.streamKey.tail !== PROBE_STREAM_KEY.hint) {
    failures.push('the stream key did not read back from the secret store')
  }
  if (state.secretStore !== 'dpapi') {
    failures.push(`the secret store is ${state.secretStore}, not DPAPI-protected`)
  }
  const probe = (state.library?.rows ?? []).find((row) => row.title === PROBE_RECORDING.title)
  if (!probe) failures.push('the Library does not list the imported recording')
  else if (probe.status !== 'completed' || !probe.fileExists) {
    failures.push(
      `the imported recording is ${probe.status}${probe.fileExists ? '' : ' with no file'}`
    )
  }
  return failures
}

/**
 * Whether a run is the proof: an installed, signed Electron build updates
 * into the signed GPUI app by itself (the bridge path, the updater running the
 * GPUI installer), in a clean Windows account, with a real test account
 * signed in, and every judged item the same. Anything less is a dry run; the
 * reasons say what it lacks. `installer` runs (the streamer runs the new
 * installer by hand) are the #3010 check, never the bridge proof.
 */
export function windowsQualification({
  electron,
  gpui,
  swap,
  signIn,
  profileMode,
  feed,
  path,
  marked
}) {
  const reasons = []
  if (electron.signature !== 'valid')
    reasons.push(`the Electron build is ${electron.signature}, not signed`)
  if (gpui.signature !== 'valid')
    reasons.push(`the GPUI installer is ${gpui.signature}, not signed`)
  if (
    electron.signature === 'valid' &&
    gpui.signature === 'valid' &&
    electron.subject !== gpui.subject
  ) {
    reasons.push(`the signers differ (${electron.subject} and ${gpui.subject})`)
  }
  if (path !== 'bridge') {
    reasons.push(
      'the GPUI installer was run by hand (--path installer), not by the bridge build’s updater'
    )
  } else if (swap !== 'real') {
    reasons.push(
      swap === 'simulated'
        ? 'the swap was simulated (the GPUI installer was run directly), not run by the updater'
        : `the updater did not install the GPUI app (${swap})`
    )
  }
  if (!feed.matchesInstaller) {
    reasons.push(
      `the feed served the GPUI installer as ${feed.feedVersion}, not its own version ${gpui.version}`
    )
  }
  if (signIn !== 'existing') {
    reasons.push(
      signIn === 'fake'
        ? 'sign-in used the fake cloud; the proof signs in a real test account by hand'
        : 'nobody was signed in (--sign-in none): the sign-in was not carried over'
    )
  }
  if (profileMode !== 'account') {
    reasons.push('it ran in an isolated profile, not the account’s own %APPDATA%\\Videorc')
  }
  // Not a reason: until the owner sets a Windows floor, no released Windows
  // build carries the marker, and the rehearsal variable makes the same code
  // read the loopback feed.
  const notes = marked
    ? []
    : [
        'the Electron build has no bridge marker: the rehearsal variable and a loopback feed made it the bridge'
      ]
  return { qualifies: reasons.length === 0, reasons, notes }
}

/** What the VM lane and the owner run, in order. Printed by `--windows-steps`. */
export function windowsSteps() {
  return [
    'Windows crossover proof (Windows gaps B2/B3). Nothing is published; the feed is on 127.0.0.1.',
    '',
    'NEVER run it on a Windows account someone uses day to day. It installs Videorc for the account it runs in,',
    'and --electron-installed updates the Videorc already installed there into the GPUI app. --ack-clean-machine',
    'is only your word that the machine is clean; nothing checks it. Use a VM reverted to a clean snapshot, or a',
    'Windows account made for this run and deleted afterwards.',
    '',
    'What it needs:',
    '  - A clean Windows 11 x64 account or VM snapshot with no Videorc installed (no Videorc in Settings > Apps,',
    '    no %LOCALAPPDATA%\\Programs\\Videorc, no %APPDATA%\\Videorc for --profile-mode account).',
    '  - Node 22 or later and this repository (or its scripts folder with its node_modules).',
    '  - An Electron Windows installer built from main at or after d93d3ad58 (#2612, 2026-11-28), the first',
    '    commit with the bridge code as it ships. NO public Windows Alpha has it: the newest, 0.38.0-alpha.1,',
    '    predates it. Until a Windows bridge release exists, build one on a Windows box (docs/windows-dev-loop.md):',
    '      pnpm package:backend; node scripts/fetch-ffmpeg-windows.mjs; pnpm ffmpeg:build:capture:windows',
    '      $env:VIDEORC_WINDOWS_PUBLISHER_NAME = "<the signer CN of the GPUI installer>"',
    '      pnpm --filter @videorc/desktop package:windows:unsigned',
    '      pnpm --filter @videorc/desktop exec electron-builder --win nsis --prepackaged release/win-unpacked --publish never',
    '    It is named Videorc-<desktop version>-win-x64.exe. Its app-update.yml names that publisher, so',
    '    electron-updater accepts only a GPUI installer signed by it (the signed gpui-windows artifact is). With no',
    '    publisher set, the updater checks no signature at all. It runs as the bridge through the rehearsal',
    '    variable and a loopback feed (no marker: no Windows floor is set).',
    '    Its first check, before the hand-over is free, reads Electron\u2019s own production Windows feed; that',
    '    feed must hold nothing newer than this build, or the run installs that Electron update instead and fails.',
    '  - A GPUI Windows installer (Videorc-Y-win-x64.exe, from a gpui-windows.yml run). The proof needs Y above',
    '    the Electron version. A GPUI build of the same commit has the same version, so a dry run passes',
    '    --feed-version (one patch above) and report.md says so.',
    '  - If the updater refuses the GPUI installer (an unsigned one against a publisher-pinned Electron build),',
    '    add --simulate-swap to finish a dry run (labelled SIMULATED).',
    '  - Run it in the interactive desktop session (the Electron app needs a desktop; over SSH, start it with',
    '    schtasks /IT), with the display awake.',
    '',
    'VM dry run (no account, isolated profile, DPAPI stream key in place of a sign-in):',
    '  node scripts/crossover-proof.mjs --ack-clean-machine \\',
    '    --electron-installer C:\\proof\\electron\\Videorc-0.39.3-win-x64.exe \\',
    '    --gpui-installer C:\\proof\\gpui\\Videorc-0.39.3-win-x64.exe --feed-version 0.39.4',
    '  Then revert the VM to its clean snapshot.',
    '',
    'Install over Electron by hand (issue #3010 item 5, no updater):',
    '  node scripts/crossover-proof.mjs --ack-clean-machine --path installer \\',
    '    --electron-installer <Electron installer> --gpui-installer <GPUI installer>',
    '',
    'The proof (owner, a clean Windows account on a real PC), with a SIGNED Electron Windows build that has the',
    '  bridge code (a candidate from the owner-only Windows release workflow, or the first Windows bridge release)',
    '  and a signed GPUI installer above it, from the same publisher:',
    '  1. Install the Electron build, open it once, grant the camera and microphone, sign in with a TEST account',
    '     (not yours), quit it.',
    '  2. node scripts/crossover-proof.mjs --ack-clean-machine --electron-installed \\',
    '       --gpui-installer <signed GPUI installer, version above Electron> \\',
    '       --profile-mode account --ack-clean-account --sign-in existing --skip-first-run --no-simulate-swap',
    '  3. Open Videorc from the Start menu and look: still signed in, scenes there, one Videorc in Settings > Apps.',
    '  report.md says QUALIFYING RUN only when every requirement is met.'
  ]
}
