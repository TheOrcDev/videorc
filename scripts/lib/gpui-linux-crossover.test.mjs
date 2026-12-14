import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'

import {
  DEFAULT_LEVELDB_DIR,
  buildUnmigrated0371LevelDbFiles,
  encodeChromiumString,
  expectedMigratedEntries,
  loadUnmigrated0371Profile
} from '../fixtures/gpui-linux-crossover-0371/generate.mjs'
import {
  LIGHT_THEME_MIN_LUMA,
  crossoverEnv,
  desktopEntryExecProgram,
  electron0371DesktopEntry,
  electron0371Mimeapps,
  firstRunSkippedEntries,
  labDisplayProblem,
  levelDbUntouchedProblems,
  librarySavingScene,
  migrationLogProblems,
  mimeappsDefault,
  parseCrossoverArgs,
  ppmMeanLuma,
  remoteSnapshot,
  remoteSnapshotProblems,
  seededRecording,
  settingsJournalProblems,
  throwawayHomeProblem,
  unixSocketPaths,
  unmigratedImportProblems,
  windowMatchesEntry
} from './gpui-linux-crossover.mjs'

const payload = (overrides = {}) => ({
  describe: {
    banners: [{ id: 'b1', name: 'Lower third', shown: false }],
    sounds: [{ id: 's1', name: 'Crossover sound', playing: false }],
    takeovers: [],
    layoutPresets: ['screen-camera']
  },
  state: {
    savedScenes: [
      { id: 'default-screen-camera', name: 'Screen + camera' },
      { id: 'scene-9f', name: 'Crossover scene' }
    ],
    recordEnabled: true,
    streamEnabled: false,
    ...overrides
  }
})

test('the same remote surface passes', () => {
  assert.deepEqual(remoteSnapshotProblems(remoteSnapshot(payload()), remoteSnapshot(payload())), [])
})

test('a lost scene, a renamed sound or a flipped switch is named', () => {
  const before = remoteSnapshot(payload())
  const lost = remoteSnapshot(
    payload({ savedScenes: [{ id: 'default-screen-camera', name: 'Screen + camera' }] })
  )
  assert.match(remoteSnapshotProblems(before, lost)[0], /savedScenes differ/)
  const flipped = remoteSnapshot(payload({ streamEnabled: true }))
  assert.match(
    remoteSnapshotProblems(before, flipped)[0],
    /streamEnabled: Electron false, GPUI true/
  )
  const renamed = payload()
  renamed.describe.sounds[0].name = 'Applause'
  assert.match(remoteSnapshotProblems(before, remoteSnapshot(renamed))[0], /sounds differ/)
  // Playing/shown are live state, not data: they never count.
  const playing = payload()
  playing.describe.sounds[0].playing = true
  assert.deepEqual(remoteSnapshotProblems(before, remoteSnapshot(playing)), [])
})

test('an empty Electron surface proves nothing', () => {
  const empty = remoteSnapshot({})
  assert.ok(
    remoteSnapshotProblems(empty, empty).some((problem) => /nothing to compare/.test(problem))
  )
})

test("the desktop entry's program, bare or quoted", () => {
  assert.equal(
    desktopEntryExecProgram('[Desktop Entry]\nExec=/home/ana/Applications/Videorc.AppImage %U\n'),
    '/home/ana/Applications/Videorc.AppImage'
  )
  assert.equal(
    desktopEntryExecProgram('[Desktop Entry]\nExec="/home/ana/My Apps/Vid\\"eorc.AppImage" %U\n'),
    '/home/ana/My Apps/Vid"eorc.AppImage'
  )
  assert.equal(desktopEntryExecProgram('[Other]\nExec=x\n'), null)
  assert.equal(desktopEntryExecProgram(null), null)
})

test('the videorc:// default in mimeapps.list', () => {
  const text =
    '[Added Associations]\nx-scheme-handler/videorc=other.desktop;\n[Default Applications]\nx-scheme-handler/videorc=videorc.desktop\n'
  assert.equal(mimeappsDefault(text, 'x-scheme-handler/videorc'), 'videorc.desktop')
  assert.equal(mimeappsDefault('', 'x-scheme-handler/videorc'), null)
})

test('the throwaway home keeps every XDG folder inside it and only the display outside', () => {
  const env = crossoverEnv('/lab/home', {
    HOME: '/home/orc',
    WAYLAND_DISPLAY: 'wayland-1',
    XDG_RUNTIME_DIR: '/lab/run',
    SSH_AUTH_SOCK: '/run/ssh',
    GNOME_KEYRING_CONTROL: '/run/keyring'
  })
  assert.equal(env.HOME, '/lab/home')
  for (const key of ['XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME', 'XDG_STATE_HOME']) {
    assert.ok(env[key].startsWith('/lab/home/'), key)
  }
  assert.equal(env.WAYLAND_DISPLAY, 'wayland-1')
  assert.equal(env.SSH_AUTH_SOCK, undefined)
  assert.equal(env.GNOME_KEYRING_CONTROL, undefined)
})

test('the rehearsal refuses your own home', () => {
  assert.match(throwawayHomeProblem('/home/orc', '/home/orc'), /your own home/)
  assert.match(throwawayHomeProblem('/home', '/home/orc'), /your own home/)
  assert.match(throwawayHomeProblem('relative', '/home/orc'), /absolute/)
  assert.equal(throwawayHomeProblem('/home/orc/lab/home-1', '/home/orc'), null)
})

test('first-run setup skipped, as completeFirstRun writes it', () => {
  const entries = firstRunSkippedEntries('2026-12-05T00:00:00.000Z')
  assert.deepEqual(JSON.parse(entries['videorc.firstRun']), {
    version: 2,
    status: 'skipped',
    step: 'permissions',
    goal: null,
    updatedAt: '2026-12-05T00:00:00.000Z'
  })
  assert.equal(entries['videorc.onboardingComplete'], 'permissions-v1')
})

test('the saved scene is kept, or put back on top of what the store holds now', () => {
  const saved = { id: 'scene-9f', name: 'Crossover scene' }
  const fallback = { version: 2, scenes: [{ id: 'a', name: 'Screen + camera' }, saved] }
  assert.deepEqual(librarySavingScene(JSON.stringify(fallback), saved, fallback), { kept: true })

  // The renderer's journal sent its library (one more scene, no saved one).
  const journaled = { version: 2, scenes: [{ id: 'a' }, { id: 'b', name: 'Side by side' }] }
  const back = librarySavingScene(JSON.stringify(journaled), saved, fallback)
  assert.equal(back.kept, false)
  assert.deepEqual(JSON.parse(back.text), {
    version: 2,
    scenes: [{ id: 'a' }, { id: 'b', name: 'Side by side' }, saved]
  })

  // Nothing stored, or text that is not a library: the library the rehearsal read.
  for (const stored of [undefined, 'not json', '{"scenes":7}']) {
    const fromFallback = librarySavingScene(stored, saved, fallback)
    assert.equal(fromFallback.kept, false, String(stored))
    assert.deepEqual(JSON.parse(fromFallback.text), fallback, String(stored))
  }
})

test('PPM brightness tells a light window from a dark one', () => {
  const ppm = (rgb, comment = '') =>
    Buffer.concat([
      Buffer.from(`P6\n${comment}2 1\n255\n`, 'latin1'),
      Buffer.from([...rgb, ...rgb])
    ])
  assert.ok(ppmMeanLuma(ppm([250, 250, 250])) > LIGHT_THEME_MIN_LUMA)
  assert.ok(ppmMeanLuma(ppm([24, 24, 27], '# grim\n')) < LIGHT_THEME_MIN_LUMA)
  assert.ok(Math.abs(ppmMeanLuma(ppm([255, 255, 255])) - 1) < 1e-9)
  assert.throws(() => ppmMeanLuma(Buffer.from('P3\n1 1\n255\n0 0 0\n')), /P6/)
  assert.throws(() => ppmMeanLuma(Buffer.from('P6\n4 4\n255\n\0\0\0', 'latin1')), /cut short/)
})

test('a window matches the launcher entry by file name or StartupWMClass', () => {
  const electronEntry = '[Desktop Entry]\nName=Videorc\nStartupWMClass=Videorc\n'
  const gpuiEntry = '[Desktop Entry]\nName=Videorc\nStartupWMClass=dev.theorcdev.videorc\n'
  // Electron: app_id videorc (the file name), WM_CLASS Videorc.
  assert.ok(windowMatchesEntry({ appId: 'videorc' }, electronEntry))
  assert.ok(windowMatchesEntry({ x11Class: 'Videorc' }, electronEntry))
  // GPUI: the app id on both; only an entry that names it matches.
  assert.equal(windowMatchesEntry({ appId: 'dev.theorcdev.videorc' }, electronEntry), false)
  assert.equal(windowMatchesEntry({ x11Class: 'dev.theorcdev.videorc' }, electronEntry), false)
  assert.ok(windowMatchesEntry({ appId: 'dev.theorcdev.videorc' }, gpuiEntry))
  assert.ok(windowMatchesEntry({ x11Class: 'dev.theorcdev.videorc' }, gpuiEntry))
  assert.equal(windowMatchesEntry(null, gpuiEntry), false)
})

test('the rehearsal runs only inside a headless lab, never on a desktop session', () => {
  const lab = '/home/orc/videorc-lab/runs/20261205-1'
  const files = new Set([`${lab}/runtime/wayland-1`, '/tmp/.X11-unix/X0'])
  const exists = (file) => files.has(file)
  // What /proc/net/unix listed inside Warchief's --x11 lab (2026-12-05):
  // the lab's namespace holds only the lab's sockets.
  const labSockets = unixSocketPaths(
    [
      'Num       RefCount Protocol Flags    Type St Inode Path',
      `0000000000000000: 00000002 00000000 00010000 0001 01 101 ${lab}/runtime/sway-ipc.1000.14.sock`,
      `0000000000000000: 00000002 00000000 00010000 0001 01 102 ${lab}/runtime/wayland-1`,
      '0000000000000000: 00000002 00000000 00010000 0001 01 103 /tmp/dbus-xyY2NfnSCG',
      '0000000000000000: 00000002 00000000 00010000 0001 01 104 /tmp/.X11-unix/X0',
      '0000000000000000: 00000002 00000000 00010000 0001 01 105 @/tmp/.X11-unix/X0',
      '0000000000000000: 00000003 00000000 00000000 0001 03 106'
    ].join('\n')
  )
  assert.deepEqual(labSockets, [
    `${lab}/runtime/sway-ipc.1000.14.sock`,
    `${lab}/runtime/wayland-1`,
    '/tmp/dbus-xyY2NfnSCG',
    '/tmp/.X11-unix/X0',
    '@/tmp/.X11-unix/X0'
  ])
  const inLab = { exists, unixSockets: labSockets, netns: 'net:[4026532966]' }
  const wayland = {
    LAB_DIR: lab,
    XDG_RUNTIME_DIR: `${lab}/runtime`,
    SWAYSOCK: `${lab}/runtime/sway-ipc.1000.14.sock`,
    WAYLAND_DISPLAY: 'wayland-1'
  }
  // The lab's private /tmp gives its own Xwayland :0.
  const x11 = {
    LAB_DIR: lab,
    XDG_RUNTIME_DIR: `${lab}/runtime`,
    LAB_X_NUM: '0',
    DISPLAY: ':0',
    HOST_NETNS: 'net:[4026531833]'
  }
  // Both labs pass (the repo's: LAB_DIR and runtime under it, Wayland only,
  // no network namespace of its own).
  assert.equal(labDisplayProblem(wayland, { exists }), null)
  assert.equal(labDisplayProblem(x11, inLab), null)
  // The owner's Hyprland session, as a terminal on it sees it.
  const hostSockets = ['/run/user/1000/bus', '/run/user/1000/wayland-1', '/tmp/.X11-unix/X0']
  const onHost = { exists: () => true, unixSockets: hostSockets, netns: 'net:[4026531833]' }
  const host = {
    XDG_RUNTIME_DIR: '/run/user/1000',
    WAYLAND_DISPLAY: 'wayland-1',
    DISPLAY: ':0',
    HYPRLAND_INSTANCE_SIGNATURE: 'abc_123'
  }
  assert.match(labDisplayProblem(host, onHost), /HYPRLAND_INSTANCE_SIGNATURE/)
  const { HYPRLAND_INSTANCE_SIGNATURE: _signature, ...hostWithoutHyprland } = host
  assert.match(labDisplayProblem(hostWithoutHyprland, onHost), /LAB_DIR is not set/)
  // LAB_DIR set by hand on the host does not make its runtime dir the lab's.
  assert.match(
    labDisplayProblem({ ...hostWithoutHyprland, LAB_DIR: lab }, onHost),
    /XDG_RUNTIME_DIR \(\/run\/user\/1000\) is not inside the lab/
  )
  // A runtime dir that only looks like it (a sibling prefix, a .. escape).
  assert.match(
    labDisplayProblem({ ...wayland, XDG_RUNTIME_DIR: `${lab}-other/runtime` }, inLab),
    /not inside the lab/
  )
  assert.match(
    labDisplayProblem({ ...wayland, XDG_RUNTIME_DIR: `${lab}/../../../../run/user/1000` }, inLab),
    /not inside the lab/
  )
  // The host's Wayland socket by path, or the host's sway socket.
  assert.match(
    labDisplayProblem({ ...wayland, WAYLAND_DISPLAY: '/run/user/1000/wayland-1' }, onHost),
    /is a path/
  )
  assert.match(
    labDisplayProblem({ ...wayland, SWAYSOCK: '/run/user/1000/sway-ipc.sock' }, inLab),
    /SWAYSOCK/
  )
  // The lab's socket not up (the display variable alone proves nothing).
  assert.match(labDisplayProblem(wayland, { exists: () => false }), /Wayland socket .* is not up/)
  // X11 with every lab variable copied onto the host's own :0: its network
  // namespace gives it away, whether HOST_NETNS is its own or made up.
  assert.match(labDisplayProblem(x11, onHost), /needs the lab's own network namespace/)
  assert.match(
    labDisplayProblem({ ...x11, HOST_NETNS: 'net:[1]' }, onHost),
    /a host socket is reachable \(\/run\/user\/1000\/bus\)/
  )
  assert.match(
    labDisplayProblem({ ...x11, HOST_NETNS: undefined }, inLab),
    /needs the lab's own network namespace/
  )
  // An X server that does not listen in the lab's namespace.
  assert.match(
    labDisplayProblem(x11, { ...inLab, unixSockets: labSockets.filter((s) => !s.includes('X11')) }),
    /does not listen in this network namespace/
  )
  // A DISPLAY the lab did not start, or none started.
  assert.match(labDisplayProblem({ ...x11, DISPLAY: ':1' }, inLab), /not the lab's :0/)
  assert.match(labDisplayProblem({ ...x11, LAB_X_NUM: '' }, inLab), /not started by a lab/)
  assert.match(labDisplayProblem({ ...x11, DISPLAY: 'host:0' }, inLab), /not the lab's/)
  assert.match(labDisplayProblem(x11, { ...inLab, exists: () => false }), /X server :0 is not up/)
  // Both displays, or none.
  assert.match(labDisplayProblem({ ...wayland, DISPLAY: ':0' }, inLab), /both/)
  assert.match(
    labDisplayProblem({ LAB_DIR: lab, XDG_RUNTIME_DIR: `${lab}/runtime` }, inLab),
    /no display/
  )
})

test('the seeded recording is listed once, as the same row, completed, with its file', () => {
  const title = 'crossover-electron-recording'
  const row = {
    id: 'r1',
    title,
    mode: 'imported',
    status: 'completed',
    mp4Path: '/h/Videos/Videorc/Recordings/crossover-electron-recording.mp4'
  }
  const page = (...items) => ({ items: [{ id: 'other', title: 'Other' }, ...items] })
  const onDisk = (file) => file === row.mp4Path
  assert.deepEqual(seededRecording(page(row), title, { fileExists: onDisk }), {
    row,
    problem: null
  })
  assert.equal(seededRecording(page(row), title, { id: 'r1', fileExists: onDisk }).problem, null)
  assert.equal(
    seededRecording(page(), title).problem,
    'the Library does not list crossover-electron-recording'
  )
  assert.equal(
    seededRecording(page(row, { ...row, id: 'r2' }), title).problem,
    'the Library lists crossover-electron-recording 2 times'
  )
  assert.equal(
    seededRecording(page({ ...row, id: 'r9' }), title, { id: 'r1' }).problem,
    'crossover-electron-recording is a new row (r9, was r1)'
  )
  assert.equal(
    seededRecording(page({ ...row, status: 'failed' }), title).problem,
    'crossover-electron-recording is failed'
  )
  assert.equal(
    seededRecording(page(row), title, { fileExists: () => false }).problem,
    `crossover-electron-recording has no file on disk (${row.mp4Path})`
  )
})

test('parseCrossoverArgs supports default and --unmigrated-0371 modes', () => {
  const defaultOpts = parseCrossoverArgs([
    '--electron',
    '/a/Electron.AppImage',
    '--gpui',
    '/a/GPUI.AppImage',
    '--home',
    '/tmp/h',
    '--out',
    '/tmp/o'
  ])
  assert.equal(defaultOpts.unmigrated0371, false)
  assert.equal(defaultOpts.electron, '/a/Electron.AppImage')
  assert.equal(defaultOpts.gpui, '/a/GPUI.AppImage')

  assert.throws(
    () => parseCrossoverArgs(['--gpui', '/a/GPUI.AppImage', '--home', '/tmp/h', '--out', '/tmp/o']),
    /--electron is required/
  )

  const unmigratedOpts = parseCrossoverArgs([
    '--unmigrated-0371',
    '--gpui',
    '/a/GPUI.AppImage',
    '--home',
    '/tmp/h',
    '--out',
    '/tmp/o'
  ])
  assert.equal(unmigratedOpts.unmigrated0371, true)
  assert.equal(unmigratedOpts.electron, undefined)

  assert.throws(
    () =>
      parseCrossoverArgs([
        '--unmigrated-0371',
        '--rollback',
        '--gpui',
        '/a/GPUI.AppImage',
        '--home',
        '/tmp/h',
        '--out',
        '/tmp/o'
      ]),
    /--rollback requires --electron/
  )
})

test('synthetic 0.37.1-alpha.1 generator matches the checked-in LevelDB fixture byte-for-byte', () => {
  const profile = loadUnmigrated0371Profile()
  const generated = buildUnmigrated0371LevelDbFiles(profile)
  const onDisk = fs.readdirSync(DEFAULT_LEVELDB_DIR).sort()
  assert.deepEqual(onDisk, Object.keys(generated).sort())
  for (const [name, expectedBytes] of Object.entries(generated)) {
    const actualBytes = fs.readFileSync(path.join(DEFAULT_LEVELDB_DIR, name))
    assert.ok(actualBytes.equals(expectedBytes), `${name} drifted from generate.mjs`)
  }
  // Confirm both Chromium string formats are exercised.
  assert.equal(encodeChromiumString('café')[0], 1, 'Latin-1 format byte')
  assert.equal(encodeChromiumString(profile.customScene.name)[0], 0, 'UTF-16LE format byte')
  const expected = expectedMigratedEntries(profile)
  assert.equal(expected['videorc.theme'], 'light')
  assert.equal(expected['videorc.deletedPad'], undefined)
})

test('unmigratedImportProblems validates migrated flag, keys, custom scene, and post-import writes', () => {
  const profile = loadUnmigrated0371Profile()
  const expectedEntries = expectedMigratedEntries(profile)
  const forbiddenKeys = [...profile.walDeleteKeys, ...Object.keys(profile.ignoredFileOriginEntries)]
  const capture = JSON.parse(expectedEntries['videorc.captureConfig'])
  capture.audio.microphoneMuted = true
  const afterLaunchEntries = {
    ...expectedEntries,
    'videorc.captureConfig': JSON.stringify(capture),
    'videorc.whatsNewLastSeenVersion': '0.38.0',
    'videorc.working-scene.v1': JSON.stringify({
      version: 1,
      origin: 'saved',
      sceneId: profile.customScene.id,
      visual: { layout: { layoutPreset: 'screen-camera' }, sources: {} }
    })
  }
  delete afterLaunchEntries['videorc.screenTakeoverMuteOwnership.v1']
  const goodSnapshot = {
    localStorageMigrated: true,
    entries: afterLaunchEntries
  }
  assert.deepEqual(
    unmigratedImportProblems({
      snapshot: goodSnapshot,
      expectedEntries,
      forbiddenKeys,
      expectedMicMuted: true,
      customScene: profile.customScene
    }),
    []
  )

  // Unmigrated flag caught.
  assert.ok(
    unmigratedImportProblems({
      snapshot: { ...goodSnapshot, localStorageMigrated: false },
      expectedEntries,
      forbiddenKeys,
      expectedMicMuted: true,
      customScene: profile.customScene
    }).some((p) => /localStorageMigrated/.test(p))
  )

  // Held write caught (microphoneMuted stayed false in SQLite).
  assert.ok(
    unmigratedImportProblems({
      snapshot: { localStorageMigrated: true, entries: { ...expectedEntries } },
      expectedEntries,
      forbiddenKeys,
      expectedMicMuted: true,
      customScene: profile.customScene
    }).some((p) => /microphoneMuted.*held in memory/.test(p))
  )

  // Forbidden key caught.
  assert.ok(
    unmigratedImportProblems({
      snapshot: {
        localStorageMigrated: true,
        entries: { ...goodSnapshot.entries, 'videorc.deletedPad': 'leaked' }
      },
      expectedEntries,
      forbiddenKeys,
      expectedMicMuted: true,
      customScene: profile.customScene
    }).some((p) => /forbidden key videorc\.deletedPad/.test(p))
  )
})

test('settingsJournalProblems, migrationLogProblems, levelDbUntouchedProblems, and desktop seed helpers', () => {
  assert.deepEqual(settingsJournalProblems(null), [])
  assert.deepEqual(settingsJournalProblems('{"put":{},"delete":[]}'), [])
  assert.ok(
    settingsJournalProblems('{"put":{"videorc.theme":"dark"},"delete":[]}').some((p) =>
      /pending puts/.test(p)
    )
  )

  assert.deepEqual(
    migrationLogProblems("Studio: carried over Electron's settings: 31 of 31 keys copied", {
      expectImported: true,
      expectedCount: 31
    }),
    []
  )
  assert.ok(
    migrationLogProblems(
      "Studio: Electron's settings were not carried over; settings stay held this run",
      {
        expectImported: true,
        expectedCount: 31
      }
    ).length >= 2
  )
  assert.deepEqual(migrationLogProblems('Studio: ready', { expectImported: false }), [])
  assert.ok(
    migrationLogProblems("Studio: carried over Electron's settings: 0 of 31 keys copied", {
      expectImported: false
    }).some((p) => /second launch unexpectedly ran/.test(p))
  )

  assert.deepEqual(levelDbUntouchedProblems({ CURRENT: 'aaa' }, { CURRENT: 'aaa' }), [])
  assert.ok(
    levelDbUntouchedProblems({ CURRENT: 'aaa' }, { CURRENT: 'bbb', LOG: 'ccc' }).length === 2
  )

  const entry = electron0371DesktopEntry(
    '/h/Applications/Videorc-0.37.1-alpha.1-linux-x64.AppImage'
  )
  assert.equal(
    desktopEntryExecProgram(entry),
    '/h/Applications/Videorc-0.37.1-alpha.1-linux-x64.AppImage'
  )
  assert.equal(
    mimeappsDefault(electron0371Mimeapps(), 'x-scheme-handler/videorc'),
    'videorc.desktop'
  )
})
