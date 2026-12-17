import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import { PROBE_SETTINGS, RECORDINGS_FOLDER_KEY } from './crossover-proof.mjs'
import {
  appsEntryProblems,
  compareWindowsStates,
  DPAPI_STORE_MAGIC,
  electronLeftovers,
  ELECTRON_UNINSTALL_GUID,
  installedApp,
  installerVersionFromName,
  libraryWithProbeScene,
  parseAuthenticode,
  parseWindowsArgs,
  PROBE_SCENE,
  PROBE_STREAM_KEY,
  protocolProblems,
  scenesView,
  SCENES_KEY,
  secretStoreFormat,
  shortcutProblems,
  streamKeyView,
  WINDOWS_REFUSAL_PATTERN,
  windowsFeedPlan,
  windowsProbeSettings,
  windowsQualification,
  windowsSeedFailures,
  windowsSteps
} from './crossover-proof-windows.mjs'

const INSTALL = 'C:\\Users\\proof\\AppData\\Local\\Programs\\Videorc'
const BASE = ['--ack-clean-machine', '--electron-installer', 'e.exe', '--gpui-installer', 'g.exe']

describe('the Windows crossover proof: options', () => {
  it('runs only on a machine said to be clean, from exactly one Electron install', () => {
    assert.throws(() => parseWindowsArgs(BASE.slice(1)), /day to day/)
    assert.throws(
      () => parseWindowsArgs([...BASE, '--electron-installed']),
      /exactly one of --electron-installer/
    )
    assert.throws(
      () => parseWindowsArgs(['--ack-clean-machine', '--electron-installed']),
      /--gpui-installer/
    )
    const options = parseWindowsArgs(BASE)
    assert.equal(options.path, 'bridge')
    assert.equal(options.profileMode, 'isolated')
    assert.equal(options.signIn, 'none')
    assert.equal(options.simulateSwap, false)
    assert.equal(options.feedVersion, null)
  })

  it('needs a second acknowledgement for the account’s own profile, and signs in by hand there', () => {
    assert.throws(
      () => parseWindowsArgs([...BASE, '--profile-mode', 'account']),
      /--ack-clean-account/
    )
    const options = parseWindowsArgs([...BASE, '--profile-mode', 'account', '--ack-clean-account'])
    assert.equal(options.signIn, 'existing')
  })

  it('refuses unknown values and a non-plain feed version', () => {
    assert.throws(() => parseWindowsArgs([...BASE, '--path', 'zip']), /--path/)
    assert.throws(() => parseWindowsArgs([...BASE, '--sign-in', 'maybe']), /--sign-in/)
    assert.throws(() => parseWindowsArgs([...BASE, '--feed-version', '0.40.0-beta.1']), /plain/)
    assert.throws(() => parseWindowsArgs([...BASE, '--simulate-swap', '--no-simulate-swap']))
    assert.throws(() => parseWindowsArgs([...BASE, '--first-run-ms', 'soon']), /milliseconds/)
    // A simulated swap only means something on the bridge path.
    assert.equal(
      parseWindowsArgs([...BASE, '--path', 'installer', '--simulate-swap']).simulateSwap,
      false
    )
  })
})

describe('the Windows crossover proof: builds and the feed', () => {
  it('reads the version from the installer name', () => {
    assert.equal(installerVersionFromName('Videorc-0.39.3-win-x64.exe'), '0.39.3')
    assert.equal(installerVersionFromName('Videorc-0.39.3-beta.1-win-x64.exe'), null)
    assert.equal(installerVersionFromName('Videorc-0.39.3-mac-arm64.zip'), null)
  })

  it('serves the GPUI installer at its own version when the Electron build would take it', () => {
    assert.deepEqual(windowsFeedPlan({ electronVersion: '0.39.3', gpuiVersion: '0.39.4' }), {
      feedVersion: '0.39.4',
      matchesInstaller: true
    })
    // Same commit, same version: electron-updater would never offer it.
    assert.throws(
      () => windowsFeedPlan({ electronVersion: '0.39.3', gpuiVersion: '0.39.3' }),
      /--feed-version/
    )
    // A dry run names a version above Electron, and the plan says it is not the installer's.
    assert.deepEqual(
      windowsFeedPlan({ electronVersion: '0.39.3', gpuiVersion: '0.39.3', feedVersion: '0.39.4' }),
      { feedVersion: '0.39.4', matchesInstaller: false }
    )
    assert.throws(() =>
      windowsFeedPlan({ electronVersion: '0.39.3', gpuiVersion: '0.38.0', feedVersion: '0.39.3' })
    )
  })

  it('reads Get-AuthenticodeSignature by number or name', () => {
    assert.deepEqual(
      parseAuthenticode({ Status: 0, Subject: 'CN=Uros Miric, O=Uros Miric, C=RS' }),
      {
        signature: 'valid',
        subject: 'CN=Uros Miric, O=Uros Miric, C=RS',
        commonName: 'Uros Miric'
      }
    )
    assert.equal(parseAuthenticode({ Status: 'Valid', Subject: 'CN="A, B"' }).commonName, 'A, B')
    assert.equal(parseAuthenticode({ Status: 2, Subject: null }).signature, 'unsigned')
    assert.equal(parseAuthenticode({ Status: 1, Subject: 'CN=X' }).signature, 'invalid')
    assert.equal(parseAuthenticode({ Status: 0, Subject: '' }).signature, 'invalid')
    assert.equal(parseAuthenticode(null).signature, 'invalid')
  })

  it('recognises electron-updater’s publisher refusal', () => {
    assert.match(
      'New version 0.39.4 is not signed by the application owner: publisherNames: Uros Miric, signer: none',
      WINDOWS_REFUSAL_PATTERN
    )
    assert.match('signature status 2 is not Valid', WINDOWS_REFUSAL_PATTERN)
    assert.doesNotMatch('update-downloaded 0.39.4', WINDOWS_REFUSAL_PATTERN)
  })
})

describe('the Windows crossover proof: Windows after the crossover', () => {
  const entry = {
    key: ELECTRON_UNINSTALL_GUID,
    DisplayName: 'Videorc Beta',
    DisplayVersion: '0.39.4',
    InstallLocation: `${INSTALL}\\`,
    UninstallString: `"${INSTALL}\\Uninstall Videorc.exe" /currentuser`
  }

  it('wants exactly one Videorc in Settings > Apps, the GPUI one under Electron’s GUID', () => {
    assert.deepEqual(
      appsEntryProblems({
        entries: [entry, { DisplayName: 'Other App' }],
        gpuiVersion: '0.39.4',
        installDir: INSTALL
      }),
      []
    )
    const two = appsEntryProblems({
      entries: [
        entry,
        { ...entry, key: 'another', DisplayName: 'Videorc', DisplayVersion: '0.39.3' }
      ],
      gpuiVersion: '0.39.4',
      installDir: INSTALL
    })
    assert.match(two[0], /lists 2 Videorc entries/)
    const stale = appsEntryProblems({
      entries: [{ ...entry, DisplayVersion: '0.39.3', key: 'x' }],
      gpuiVersion: '0.39.4',
      installDir: INSTALL
    })
    assert.equal(stale.length, 2)
    assert.match(
      appsEntryProblems({ entries: [], gpuiVersion: '0.39.4', installDir: INSTALL })[0],
      /0 Videorc/
    )
    // "Videorcade" is not Videorc.
    assert.match(
      appsEntryProblems({
        entries: [entry, { DisplayName: 'Videorcade' }],
        gpuiVersion: '0.39.4',
        installDir: INSTALL
      }).join(''),
      /^$/
    )
  })

  it('wants one Start menu shortcut, and every shortcut at the GPUI app', () => {
    const start = { place: 'start-menu', path: 'S\\Videorc.lnk', target: `${INSTALL}\\Videorc.exe` }
    assert.deepEqual(shortcutProblems({ shortcuts: [start], installDir: INSTALL }), [])
    assert.equal(shortcutProblems({ shortcuts: [start, start], installDir: INSTALL }).length, 1)
    assert.match(
      shortcutProblems({
        shortcuts: [
          start,
          { place: 'desktop', path: 'D\\Videorc.lnk', target: 'C:\\old\\Videorc.exe' }
        ],
        installDir: INSTALL
      })[0],
      /opens C:\\old/
    )
    assert.match(shortcutProblems({ shortcuts: [], installDir: INSTALL })[0], /0 Videorc shortcuts/)
  })

  it('wants videorc:// at the GPUI app', () => {
    assert.deepEqual(
      protocolProblems({ command: `"${INSTALL}\\Videorc.exe" "%1"`, installDir: INSTALL }),
      []
    )
    assert.equal(protocolProblems({ command: null, installDir: INSTALL }).length, 1)
    assert.equal(
      protocolProblems({ command: '"C:\\x\\Electron.exe" "%1"', installDir: INSTALL }).length,
      1
    )
  })

  it('finds Electron files left in the install folder', () => {
    const gpuiFiles = [
      'Videorc.exe',
      'videorc-backend.exe',
      'Uninstall Videorc.exe',
      'resources\\version.txt',
      'resources\\ffmpeg\\bin\\ffmpeg.exe'
    ]
    assert.deepEqual(electronLeftovers({ files: gpuiFiles }), [])
    assert.deepEqual(
      electronLeftovers({
        files: [
          ...gpuiFiles,
          'resources\\app.asar',
          'resources\\bridge-to-gpui',
          'locales\\en-US.pak',
          'chrome_100_percent.pak',
          'resources\\app.asar.unpacked\\x.node',
          'LICENSES.chromium.html'
        ]
      }),
      [
        'LICENSES.chromium.html',
        'chrome_100_percent.pak',
        'locales/en-US.pak',
        'resources/app.asar',
        'resources/app.asar.unpacked/x.node',
        'resources/bridge-to-gpui'
      ]
    )
    // Against the GPUI staging tree, anything the GPUI install does not ship is left over.
    assert.deepEqual(
      electronLeftovers({
        files: [...gpuiFiles, 'resources\\electron-only.png'],
        stageFiles: gpuiFiles.filter((file) => file !== 'Uninstall Videorc.exe')
      }),
      ['resources/electron-only.png']
    )
  })

  it('tells the GPUI app from Electron in the install folder', () => {
    const gpui = {
      versionTxt: '0.39.4\n',
      gpuiVersion: '0.39.4',
      appAsarExists: false,
      gpuiBackendExists: true
    }
    assert.equal(installedApp(gpui), 'gpui')
    assert.equal(installedApp({ ...gpui, appAsarExists: true }), 'electron')
    assert.equal(installedApp({ ...gpui, versionTxt: '0.39.3' }), 'other')
    assert.equal(installedApp({ ...gpui, gpuiBackendExists: false }), 'other')
  })

  it('reads the secret store’s format', () => {
    assert.equal(
      secretStoreFormat(Buffer.concat([Buffer.from(DPAPI_STORE_MAGIC), Buffer.from([1, 0, 0, 0])])),
      'dpapi'
    )
    assert.equal(secretStoreFormat(Buffer.from('  {"a":"b"}')), 'plaintext')
    assert.equal(secretStoreFormat(null), 'missing')
    assert.equal(secretStoreFormat(Buffer.from([1, 0, 0, 0])), 'unknown')
  })
})

describe('the Windows crossover proof: before and after', () => {
  const library = {
    version: 2,
    activeSceneId: 'a',
    scenes: [{ id: 'a', name: 'Main', layers: [{ kind: 'camera' }] }]
  }
  const probeSettings = windowsProbeSettings('C:\\proof\\run\\Takes')
  const withScene = libraryWithProbeScene(JSON.stringify(library))

  const state = (overrides = {}) => {
    const entries = {
      ...probeSettings.put,
      [SCENES_KEY]: withScene,
      'videorc.theme': 'dark',
      ...(overrides.entries ?? {})
    }
    for (const key of probeSettings.delete) delete entries[key]
    return {
      settings: { entries },
      account: { status: 'signed-out', email: null, displayName: null, username: null },
      grants: { kinds: { camera: ['available'] }, warnings: [] },
      library: {
        rows: [
          {
            id: '1',
            title: 'crossover-electron-recording',
            mode: 'import',
            status: 'completed',
            file: 'x',
            fileExists: true
          }
        ],
        more: false
      },
      scenes: scenesView(entries),
      streamKey: { present: true, tail: PROBE_STREAM_KEY.hint },
      secretStore: 'dpapi',
      ...overrides.state
    }
  }

  it('seeds a Windows recordings folder and adds a cloned scene', () => {
    assert.equal(JSON.parse(probeSettings.put[RECORDINGS_FOLDER_KEY]).path, 'C:\\proof\\run\\Takes')
    assert.deepEqual(probeSettings.delete, PROBE_SETTINGS.delete)
    const scenes = JSON.parse(withScene).scenes
    assert.equal(scenes.length, 2)
    assert.deepEqual(scenes[1], { ...library.scenes[0], ...PROBE_SCENE })
    assert.equal(JSON.parse(withScene).activeSceneId, 'a')
    // Again: still one probe scene.
    assert.equal(JSON.parse(libraryWithProbeScene(withScene)).scenes.length, 2)
    assert.equal(libraryWithProbeScene(null), null)
    assert.equal(libraryWithProbeScene('{"scenes":[]}'), null)
    assert.equal(libraryWithProbeScene('not json'), null)
  })

  it('reads the stream key’s masked tail only', () => {
    assert.deepEqual(streamKeyView({ streamKeyPresent: true, streamKeyHint: '••••7319' }), {
      present: true,
      tail: '7319'
    })
    assert.deepEqual(streamKeyView({ streamKeyPresent: false }), { present: false, tail: null })
  })

  it('checks the seed before the update', () => {
    assert.deepEqual(windowsSeedFailures(state(), { signIn: 'none', probeSettings }), [])
    assert.match(
      windowsSeedFailures(state(), { signIn: 'existing', probeSettings }).join(';'),
      /not signed-in/
    )
    assert.match(
      windowsSeedFailures(state({ state: { secretStore: 'plaintext' } }), {
        signIn: 'none',
        probeSettings
      }).join(';'),
      /not DPAPI/
    )
    assert.match(
      windowsSeedFailures(state({ state: { streamKey: { present: false, tail: null } } }), {
        signIn: 'none',
        probeSettings
      }).join(';'),
      /stream key/
    )
  })

  it('passes when every judged item is the same, and lists Electron’s own later writes', () => {
    const after = state({ entries: { 'videorc.theme': 'light', 'videorc.lastWindow': '{"x":1}' } })
    const result = compareWindowsStates(state(), after, probeSettings)
    assert.equal(result.ok, true)
    const theme = result.items.find((item) => item.name === 'videorc.theme')
    assert.equal(theme.same, false)
    assert.equal(theme.judged, false)
    // The whole library text is listed; its scenes are judged.
    assert.equal(result.items.find((item) => item.name === SCENES_KEY).judged, false)
    assert.equal(result.items.find((item) => item.name === PROBE_SCENE.name).judged, true)
  })

  it('fails on a lost setting, a lost scene, a lost stream key or a store that is not DPAPI', () => {
    const before = state()
    const lostTheme = structuredClone(before)
    delete lostTheme.settings.entries['videorc.theme']
    assert.equal(compareWindowsStates(before, lostTheme, probeSettings).ok, false)

    const changedProbe = state({ entries: { 'crossover.volume': 0.9 } })
    assert.equal(compareWindowsStates(before, changedProbe, probeSettings).ok, false)

    const noScene = state({ entries: { [SCENES_KEY]: JSON.stringify(library) } })
    assert.equal(compareWindowsStates(before, noScene, probeSettings).ok, false)

    const noKey = state({ state: { streamKey: { present: false, tail: null } } })
    assert.equal(compareWindowsStates(before, noKey, probeSettings).ok, false)

    const plain = state({ state: { secretStore: 'plaintext' } })
    assert.equal(compareWindowsStates(before, plain, probeSettings).ok, false)

    const lostRecording = structuredClone(before)
    lostRecording.library.rows = []
    assert.equal(compareWindowsStates(before, lostRecording, probeSettings).ok, false)
  })
})

describe('the Windows crossover proof: when a run is the proof', () => {
  const signed = { signature: 'valid', subject: 'CN=Uros Miric', version: '0.39.3' }
  const proof = {
    electron: signed,
    gpui: { ...signed, version: '0.39.4' },
    swap: 'real',
    signIn: 'existing',
    profileMode: 'account',
    feed: { feedVersion: '0.39.4', matchesInstaller: true },
    path: 'bridge',
    marked: true
  }

  it('qualifies a signed pair the updater swapped, in the account, with a real sign-in', () => {
    assert.deepEqual(windowsQualification(proof), { qualifies: true, reasons: [], notes: [] })
    // No marker is a note, not a reason: no Windows bridge release exists yet.
    const unmarked = windowsQualification({ ...proof, marked: false })
    assert.equal(unmarked.qualifies, true)
    assert.equal(unmarked.notes.length, 1)
  })

  it('names every reason a dry run is not the proof', () => {
    const dry = windowsQualification({
      ...proof,
      electron: { signature: 'unsigned' },
      swap: 'simulated',
      signIn: 'none',
      profileMode: 'isolated',
      feed: { feedVersion: '0.39.4', matchesInstaller: false }
    })
    assert.equal(dry.qualifies, false)
    assert.equal(dry.reasons.length, 5)
    assert.match(windowsQualification({ ...proof, path: 'installer' }).reasons[0], /by hand/)
    assert.match(
      windowsQualification({ ...proof, gpui: { ...proof.gpui, subject: 'CN=Someone Else' } })
        .reasons[0],
      /signers differ/
    )
  })

  it('prints the steps the VM lane and the owner run', () => {
    const text = windowsSteps().join('\n')
    assert.match(text, /--ack-clean-machine/)
    assert.match(text, /NEVER run it on a Windows account someone uses day to day/)
    assert.match(text, /--electron-installed updates the Videorc already installed there/)
    assert.match(text, /d93d3ad58/)
    assert.match(text, /--feed-version/)
    assert.match(text, /--path installer/)
    // The rehearsal variable's name is read from updater-bridge.ts, never spelled.
    assert.doesNotMatch(text, /UPDATE_BRIDGE/)
  })
})
