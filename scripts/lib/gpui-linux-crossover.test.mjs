import assert from 'node:assert/strict'
import test from 'node:test'

import {
  LIGHT_THEME_MIN_LUMA,
  crossoverEnv,
  desktopEntryExecProgram,
  firstRunSkippedEntries,
  mimeappsDefault,
  ppmMeanLuma,
  remoteSnapshot,
  remoteSnapshotProblems,
  throwawayHomeProblem,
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
