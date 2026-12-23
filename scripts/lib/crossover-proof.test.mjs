import assert from 'node:assert/strict'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

import { bridgeConstants } from './bridge-rehearsal.mjs'

import {
  accountView,
  bridgeAppEnv,
  canonicalJson,
  compareStates,
  DEV_API_BASE_MARKER,
  fakeCloudBackendProblems,
  fakeCloudBackends,
  fakeCloudRefusal,
  feedVersionFor,
  grantsView,
  libraryView,
  ownerSteps,
  parseCodesign,
  PROBE_RECORDING,
  PROBE_SETTINGS,
  RECORDINGS_FOLDER_KEY,
  qualification,
  same,
  seedFailures,
  honoursApiOverride,
  settingsView,
  SYNTHETIC_FEED_VERSION
} from './crossover-proof.mjs'

const goodState = () => ({
  settings: settingsView({
    entries: Object.fromEntries(
      Object.entries(PROBE_SETTINGS.put).filter(([key]) => !PROBE_SETTINGS.delete.includes(key))
    ),
    revision: 7
  }),
  account: accountView({
    status: 'signed-in',
    email: 'a@example.invalid',
    displayName: 'A',
    username: 'a',
    plan: 'x'
  }),
  grants: grantsView({
    devices: [
      { kind: 'screen', status: 'available' },
      { kind: 'screen', status: 'available' },
      { kind: 'camera', status: 'available' }
    ],
    warnings: ['b', 'a']
  }),
  library: libraryView({
    items: [
      {
        id: 'b-electron',
        title: PROBE_RECORDING.title,
        mode: 'imported',
        status: 'completed',
        mp4Path: '/p/recordings/crossover-electron-recording.mp4',
        healthEventCount: 0
      },
      {
        id: 'a-older',
        title: 'Monday stream',
        mode: 'record+stream',
        status: 'completed',
        outputPath: '/p/recordings/monday.mkv'
      }
    ]
  })
})

test('the views keep what must survive and drop what may move', () => {
  const state = goodState()
  assert.equal('revision' in state.settings, false)
  assert.deepEqual(state.account, {
    status: 'signed-in',
    email: 'a@example.invalid',
    displayName: 'A',
    username: 'a'
  })
  // Device counts are left out (a hot-plugged camera must not fail the proof).
  assert.deepEqual(state.grants, {
    kinds: { camera: ['available'], screen: ['available'] },
    warnings: ['a', 'b']
  })
})

test('an unchanged profile compares clean, item by item', () => {
  const result = compareStates(goodState(), goodState())
  assert.equal(result.ok, true)
  assert.ok(
    result.items.some((item) => item.area === 'settings' && item.name === 'crossover.large')
  )
  assert.ok(result.items.some((item) => item.area === 'sign-in' && item.name === 'email'))
  assert.ok(result.items.some((item) => item.area === 'grants' && item.name === 'warnings'))
})

test('each kind of loss is its own failed item', () => {
  const lostSetting = goodState()
  delete lostSetting.settings.entries['crossover.theme']
  assert.deepEqual(
    compareStates(goodState(), lostSetting)
      .items.filter((item) => !item.same)
      .map((item) => item.name),
    ['crossover.theme']
  )

  const lostFolder = goodState()
  delete lostFolder.settings.entries[RECORDINGS_FOLDER_KEY]
  assert.deepEqual(
    compareStates(goodState(), lostFolder)
      .items.filter((item) => !item.same)
      .map((item) => item.name),
    [RECORDINGS_FOLDER_KEY],
    'a custom recordings folder the update lost (plan 262 B1)'
  )
  assert.ok(
    seedFailures(lostFolder).includes(
      `the setting ${RECORDINGS_FOLDER_KEY} did not read back as it was set`
    )
  )

  const signedOut = goodState()
  signedOut.account = accountView({ status: 'signed-out' })
  assert.deepEqual(
    compareStates(goodState(), signedOut)
      .items.filter((item) => !item.same)
      .map((item) => item.name),
    ['status', 'email', 'displayName', 'username']
  )

  const lostGrant = goodState()
  lostGrant.grants = grantsView({
    devices: [{ kind: 'screen', status: 'available' }],
    warnings: ['The camera is not allowed.']
  })
  const failed = compareStates(goodState(), lostGrant).items.filter((item) => !item.same)
  assert.deepEqual(
    failed.map((item) => `${item.area}:${item.name}`),
    ['grants:camera', 'grants:warnings']
  )
})

test('the Library view keeps every row, sorted by id, with its file and whether it is on disk', () => {
  const view = libraryView(
    {
      items: [
        { id: 'z', title: 'Z', mode: 'record', status: 'completed', mp4Path: '/r/z.mp4' },
        { id: 'a', title: 'A', mode: 'stream', status: 'failed' }
      ],
      nextCursor: 'c'
    },
    (file) => file === '/r/z.mp4'
  )
  assert.deepEqual(view, {
    rows: [
      { id: 'a', title: 'A', mode: 'stream', status: 'failed', file: null, fileExists: false },
      {
        id: 'z',
        title: 'Z',
        mode: 'record',
        status: 'completed',
        file: '/r/z.mp4',
        fileExists: true
      }
    ],
    more: true
  })
})

test('a Library row the update lost, or whose file went, is its own failed item', () => {
  const lostRow = goodState()
  lostRow.library.rows = lostRow.library.rows.filter((row) => row.id !== 'a-older')
  const lost = compareStates(goodState(), lostRow).items.filter((item) => !item.same)
  assert.deepEqual(
    lost.map((item) => `${item.area}:${item.name}`),
    ['library:a-older']
  )
  assert.equal(lost[0].after, null)

  const lostFile = goodState()
  lostFile.library.rows[1].fileExists = false
  assert.deepEqual(
    compareStates(goodState(), lostFile)
      .items.filter((item) => !item.same)
      .map((item) => item.name),
    ['b-electron']
  )

  // A Library the update emptied (a fresh database) fails on every row.
  const emptied = goodState()
  emptied.library = libraryView({ items: [] })
  assert.equal(compareStates(goodState(), emptied).ok, false)
})

test('a seeded recording missing from the Library, or without its file, is a seed failure', () => {
  const missing = goodState()
  missing.library = libraryView({ items: [] })
  assert.deepEqual(seedFailures(missing), [
    `the Library does not list the recording ${PROBE_RECORDING.title}`
  ])
  const noFile = goodState()
  noFile.library.rows.find((row) => row.title === PROBE_RECORDING.title).fileExists = false
  assert.deepEqual(seedFailures(noFile), [
    `the recording ${PROBE_RECORDING.title} is completed with no file on disk`
  ])
})

test('a deleted setting that comes back is a failure', () => {
  const resurrected = goodState()
  resurrected.settings.entries['crossover.removed'] = 'back'
  const failed = compareStates(goodState(), resurrected).items.filter((item) => !item.same)
  assert.deepEqual(
    failed.map((item) => item.name),
    ['crossover.removed']
  )
})

test('a seeding that did not land is refused before the update', () => {
  assert.deepEqual(seedFailures(goodState()), [])
  const broken = goodState()
  broken.settings.entries['crossover.volume'] = 1
  broken.settings.entries['crossover.removed'] = 'still here'
  broken.account = accountView({ status: 'signed-out' })
  assert.deepEqual(seedFailures(broken), [
    'the setting crossover.volume did not read back as it was set',
    'the deleted setting crossover.removed is still there',
    'the account is signed-out, not signed-in'
  ])
})

test('codesign output is read as ad-hoc, Developer ID, or unsigned', () => {
  assert.deepEqual(
    parseCodesign('Identifier=dev.example\nSignature=adhoc\nTeamIdentifier=not set\n'),
    { signature: 'adhoc', teamId: null, authority: null }
  )
  assert.deepEqual(
    parseCodesign(
      'Identifier=dev.example\nAuthority=Developer ID Application: Someone (ABCDE12345)\nAuthority=Apple Root CA\nTeamIdentifier=ABCDE12345\n'
    ),
    {
      signature: 'developer-id',
      teamId: 'ABCDE12345',
      authority: 'Developer ID Application: Someone (ABCDE12345)'
    }
  )
  assert.equal(parseCodesign('code object is not signed at all').signature, 'unsigned')
  assert.equal(parseCodesign('').signature, 'unsigned')
  // A team without a Developer ID authority (a development certificate) is not enough.
  assert.equal(
    parseCodesign('Identifier=x\nAuthority=Apple Development: A (X)\nTeamIdentifier=ABCDE12345\n')
      .signature,
    'other'
  )
})

const signed = (bundleId = 'dev.example.videorc', teamId = 'ABCDE12345') => ({
  bundleId,
  teamId,
  signature: 'developer-id',
  synthetic: false
})

test('only a signed pair, a real swap, a real account and a clean account qualify', () => {
  assert.deepEqual(
    qualification({
      electron: signed(),
      gpui: signed(),
      swap: 'real',
      signIn: 'existing',
      profileMode: 'account'
    }),
    { qualifies: true, reasons: [] }
  )
})

test('every missing requirement of a dry run is named', () => {
  const dry = qualification({
    electron: { ...signed(), synthetic: true, signature: 'adhoc', teamId: null },
    gpui: { ...signed('dev.example.gpui-try'), signature: 'adhoc', teamId: null },
    swap: 'simulated',
    signIn: 'fake',
    profileMode: 'isolated'
  })
  assert.equal(dry.qualifies, false)
  const text = dry.reasons.join('\n')
  for (const part of [
    /synthetic/,
    /Electron build is adhoc/,
    /GPUI app is adhoc/,
    /bundle ids differ/,
    /team ids differ or are missing/,
    /swap was simulated/,
    /fake cloud/,
    /isolated profile/
  ]) {
    assert.match(text, part)
  }
})

test('a swap the installer refused or never tried is not a swap', () => {
  const base = {
    electron: signed(),
    gpui: signed(),
    signIn: 'existing',
    profileMode: 'account'
  }
  assert.match(
    qualification({ ...base, swap: 'refused' }).reasons.join(),
    /did not swap the app \(refused\)/
  )
  assert.match(qualification({ ...base, swap: 'none' }).reasons.join(), /\(none\)/)
  // Two builds on different teams cannot pass the installer's check either.
  assert.match(
    qualification({
      ...base,
      gpui: signed('dev.example.videorc', 'ZZZZZ99999'),
      swap: 'real'
    }).reasons.join(),
    /team ids differ/
  )
})

test('the owner’s steps never spell the bridge’s marker or variable (the packaging guard)', () => {
  const text = ownerSteps().join('\n')
  assert.match(text, /clean macOS user account/)
  assert.match(text, /--profile-mode account/)
  // The names come from the module that owns them: no script spells either one.
  const { markerFile, bridgeEnv } = bridgeConstants(
    readFileSync(new URL('../../apps/desktop/src/main/updater-bridge.ts', import.meta.url), 'utf8')
  )
  assert.equal(text.includes(markerFile), false)
  assert.equal(text.includes(bridgeEnv), false)
})

const constants = bridgeConstants(
  readFileSync(new URL('../../apps/desktop/src/main/updater-bridge.ts', import.meta.url), 'utf8')
)

test('the update step strips an inherited auto-update switch, feed override and bridge variable', () => {
  const inherited = {
    PATH: '/bin',
    VIDEORC_DISABLE_AUTO_UPDATE: '1',
    [constants.feedEnv]: 'https://elsewhere.invalid/feed',
    [constants.bridgeEnv]: '1'
  }
  const marked = bridgeAppEnv({
    env: inherited,
    constants,
    feedUrl: 'http://127.0.0.1:4100/',
    marked: true,
    synthetic: false
  })
  assert.equal('VIDEORC_DISABLE_AUTO_UPDATE' in marked, false)
  assert.equal(marked[constants.feedEnv], 'http://127.0.0.1:4100/')
  // A build with the marker is the bridge by itself: the variable is not set.
  assert.equal(constants.bridgeEnv in marked, false)
  assert.equal(marked.PATH, '/bin')
  assert.equal('REHEARSAL_HOLD' in marked, false)
  // The caller's own object is untouched.
  assert.equal(inherited.VIDEORC_DISABLE_AUTO_UPDATE, '1')
})

test('a build without the marker gets the rehearsal variable; a synthetic one holds and has its own HOME', () => {
  const out = bridgeAppEnv({
    env: { HOME: '/Users/someone' },
    constants,
    feedUrl: 'http://127.0.0.1:4100/',
    marked: false,
    synthetic: true,
    updateOut: '/run/update',
    home: '/run/home'
  })
  assert.equal(out[constants.bridgeEnv], '1')
  assert.equal(out.REHEARSAL_HOLD, '1')
  assert.equal(out.REHEARSAL_OUT, '/run/update')
  assert.equal(out.HOME, '/run/home')
})

test('the feed serves the GPUI version only when the Electron build would be offered it (I7)', () => {
  assert.equal(
    feedVersionFor({ electronVersion: '0.38.0', gpuiVersion: '0.38.1', synthetic: false }),
    '0.38.1'
  )
  // Numeric per part, as electron-updater compares.
  assert.equal(
    feedVersionFor({ electronVersion: '0.40.9', gpuiVersion: '0.40.10', synthetic: false }),
    '0.40.10'
  )
  // The hand-rolled comparison this replaced accepted a prerelease above the bridge.
  assert.throws(
    () =>
      feedVersionFor({ electronVersion: '0.40.0', gpuiVersion: '0.40.1-rc.1', synthetic: false }),
    /never hand over: .*not a plain x\.y\.z/
  )
  assert.throws(
    () => feedVersionFor({ electronVersion: '0.38.0', gpuiVersion: '0.38.0', synthetic: false }),
    /never hand over: .*not above/
  )
  // A synthetic stand-in is a harness: it gets the rehearsal feed's version.
  assert.equal(
    feedVersionFor({ electronVersion: '0.1.0', gpuiVersion: '0.40.1-rc.1', synthetic: true }),
    SYNTHETIC_FEED_VERSION
  )
})

test("the dev-default marker is the backend's own DEV_API_BASE_URL", () => {
  const source = readFileSync(
    new URL('../../crates/videorc-backend/src/videorc_api.rs', import.meta.url),
    'utf8'
  )
  const constant = /const DEV_API_BASE_URL: &str = "([^"]+)";/.exec(source)?.[1]
  assert.equal(constant, DEV_API_BASE_MARKER)
  // ...and the release path still ignores the override: the reason the marker works.
  assert.match(source, /if !dev_build \{[^}]*return crate::web_host::active_origin\(\)/s)
})

test('a backend honours VIDEORC_API_BASE_URL only when its binary carries the dev default', () => {
  assert.equal(honoursApiOverride(Buffer.from(`\0bin\0${DEV_API_BASE_MARKER}\0`)), true)
  assert.equal(honoursApiOverride(Buffer.from('\0bin\0https://www.videorc.com\0')), false)
})

test('--sign-in fake is refused before any backend starts when one would reach a real host', () => {
  const files = {
    '/debug/videorc-backend': Buffer.from(`..${DEV_API_BASE_MARKER}..`),
    '/release/videorc-backend': Buffer.from('..https://www.videorc.com..')
  }
  const read = (path) => files[path]
  assert.deepEqual(
    fakeCloudBackendProblems(
      [
        { label: 'electron', path: '/debug/videorc-backend' },
        { label: 'gpui', path: '/debug/videorc-backend' }
      ],
      read
    ),
    []
  )
  const problems = fakeCloudBackendProblems(
    [
      { label: 'electron', path: '/debug/videorc-backend' },
      { label: 'gpui', path: '/release/videorc-backend' }
    ],
    read
  )
  assert.equal(problems.length, 1)
  assert.match(
    problems[0],
    /^gpui \(\/release\/videorc-backend\) is a release build, pinned to videorc\.com/
  )
})

test('settings compare as JSON: object key order never matters, array order does', () => {
  const set = {
    active: 'a',
    list: [{ id: 'a', name: 'n', layers: [1, 2], nested: { z: 1, b: [{ y: null, x: 0 }] } }]
  }
  // What a backend without serde_json preserve_order reads back: keys sorted.
  const read = {
    active: 'a',
    list: [{ id: 'a', layers: [1, 2], name: 'n', nested: { b: [{ x: 0, y: null }], z: 1 } }]
  }
  assert.equal(same(set, read), true)
  assert.equal(canonicalJson(read), canonicalJson(set))
  assert.equal(same({ list: [1, 2] }, { list: [2, 1] }), false)
  assert.equal(same({ a: 1 }, { a: 1, b: undefined }), true)
  assert.equal(same({ a: 1 }, { a: '1' }), false)
  assert.equal(same(undefined, null), false)
})

test('a seed read back with sorted keys is not a seed failure', () => {
  const sortedScenes = JSON.parse(canonicalJson(PROBE_SETTINGS.put['crossover.scenes']))
  const entries = { ...PROBE_SETTINGS.put, 'crossover.scenes': sortedScenes }
  delete entries['crossover.removed']
  assert.deepEqual(
    seedFailures({
      settings: { entries },
      account: { status: 'signed-in' },
      library: goodState().library
    }),
    []
  )
})

/** A run folder with a debug GPUI backend, a debug --electron-backend and an installed Electron app. */
function fakeRun({ bundledRelease }) {
  const dir = mkdtempSync(join(tmpdir(), 'crossover-backends-'))
  const debug = Buffer.from(`..${DEV_API_BASE_MARKER}..`)
  const release = Buffer.from('..https://www.videorc.com..')
  const install = join(dir, 'install', 'Videorc.app')
  mkdirSync(join(install, 'Contents', 'Resources'), { recursive: true })
  writeFileSync(
    join(install, 'Contents', 'Resources', 'videorc-backend'),
    bundledRelease ? release : debug
  )
  writeFileSync(join(dir, 'debug-backend'), debug)
  writeFileSync(join(dir, 'gpui-backend'), debug)
  return {
    dir,
    install,
    electronBackend: join(dir, 'debug-backend'),
    gpuiBackend: join(dir, 'gpui-backend')
  }
}

test('a real Electron build with a bundled release backend is refused even with --electron-backend', () => {
  const run = fakeRun({ bundledRelease: true })
  try {
    const backends = fakeCloudBackends({ ...run, synthetic: false, exists: existsSync })
    assert.deepEqual(
      backends.map(({ path, bundled }) => [path, bundled]),
      [
        [run.electronBackend, false],
        [run.gpuiBackend, false],
        [join(run.install, 'Contents', 'Resources', 'videorc-backend'), true]
      ]
    )
    const refusal = fakeCloudRefusal(backends, (path) => readFileSync(path))
    assert.match(refusal, /own bundled backend, which its app starts during the update/)
    assert.match(refusal, /--electron-backend cannot replace it: use --synthetic-electron/)
    assert.doesNotMatch(refusal, /^.*Pass debug backends/s)
  } finally {
    rmSync(run.dir, { recursive: true, force: true })
  }
})

test('a real Electron build whose bundled backend is the one BEFORE runs is checked once, as bundled', () => {
  const run = fakeRun({ bundledRelease: true })
  try {
    const bundled = join(run.install, 'Contents', 'Resources', 'videorc-backend')
    const backends = fakeCloudBackends({
      ...run,
      electronBackend: bundled,
      synthetic: false,
      exists: existsSync
    })
    assert.equal(backends.filter(({ path }) => path === bundled).length, 1)
    assert.match(
      fakeCloudRefusal(backends, (path) => readFileSync(path)),
      /--electron-backend cannot replace it/
    )
  } finally {
    rmSync(run.dir, { recursive: true, force: true })
  }
})

test('the synthetic stand-in never starts a bundled backend, so only the two given ones are checked', () => {
  const run = fakeRun({ bundledRelease: true })
  try {
    const backends = fakeCloudBackends({ ...run, synthetic: true, exists: existsSync })
    assert.equal(backends.length, 2)
    assert.equal(
      fakeCloudRefusal(backends, (path) => readFileSync(path)),
      null
    )
  } finally {
    rmSync(run.dir, { recursive: true, force: true })
  }
})

test('a real Electron build whose bundled backend is a debug build passes; a release --electron-backend gets the plain advice', () => {
  const run = fakeRun({ bundledRelease: false })
  try {
    const backends = fakeCloudBackends({ ...run, synthetic: false, exists: existsSync })
    assert.equal(
      fakeCloudRefusal(backends, (path) => readFileSync(path)),
      null
    )
    writeFileSync(run.electronBackend, '..https://www.videorc.com..')
    const refusal = fakeCloudRefusal(backends, (path) => readFileSync(path))
    assert.match(refusal, /before the update\) \(.*\) is a release build/)
    assert.match(refusal, /Pass debug backends \(--electron-backend, --gpui-build\)/)
  } finally {
    rmSync(run.dir, { recursive: true, force: true })
  }
})
