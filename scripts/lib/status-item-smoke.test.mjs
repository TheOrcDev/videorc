import assert from 'node:assert/strict'
import { mkdtempSync, rmSync } from 'node:fs'
import { DatabaseSync } from 'node:sqlite'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

import { FIXTURE_CAMERA_ID } from './smoke-fixture-devices.mjs'
import {
  MENU_SCENES,
  menuProblems,
  menuSceneLibrary,
  realSourceProblem,
  seedMenuProfile
} from './status-item-smoke.mjs'

const state = (sources = {}, library = menuSceneLibrary().scenes) => ({
  library,
  working: { sources }
})
const pattern = { testPattern: true }

test('the seeded profile holds only scenes that show the test pattern', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'status-item-seed-'))
  try {
    await seedMenuProfile(dir)
    const database = new DatabaseSync(join(dir, 'videorc.sqlite3'))
    const row = database.prepare('SELECT key, value_json FROM app_settings').get()
    database.close()
    assert.equal(row.key, 'ui:videorc.scenes.v2')
    const library = JSON.parse(JSON.parse(row.value_json))
    assert.equal(library.version, 2)
    assert.deepEqual(
      library.scenes.map((scene) => scene.name),
      MENU_SCENES
    )
    assert.equal(realSourceProblem(state({}, library.scenes), pattern), null)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('test sources pass: the test pattern, the fixture camera and the synthetic microphone', () => {
  assert.equal(realSourceProblem(state(), pattern), null)
  assert.equal(
    realSourceProblem(
      state({ cameraId: FIXTURE_CAMERA_ID, microphoneId: 'microphone:coreaudio:4294967295' }),
      pattern
    ),
    null
  )
})

test('anything real, or unknown, stops the smoke', () => {
  const [first, ...others] = menuSceneLibrary().scenes
  for (const kind of ['display', 'window', 'app', 'none', undefined]) {
    const library = [...others, { ...first, shows: { kind, screenId: '' } }]
    assert.match(realSourceProblem(state({}, library), pattern), /"Test picture" shows/, `${kind}`)
  }
  for (const [sources, reason] of [
    [{ screenId: 'screen:screencapturekit:1' }, /screenId/],
    [{ screenName: 'Built-in Display' }, /screenName/],
    [{ screenUuid: 'UUID-A' }, /screenUuid/],
    [{ windowId: 'window:screencapturekit:9' }, /windowId/],
    [{ app: { bundleId: 'com.example' } }, /app/],
    [{ cameraId: 'camera:avfoundation-native:30' }, /cameraId/],
    [{ microphoneId: 'microphone:coreaudio:81' }, /microphoneId/]
  ]) {
    assert.match(realSourceProblem(state(sources), pattern), reason)
  }
  assert.match(realSourceProblem(state(), { testPattern: false }), /test pattern is off/)
  assert.match(realSourceProblem(state(), null), /test pattern is off/)
  assert.match(realSourceProblem(null, pattern), /not loaded/)
  assert.match(realSourceProblem(state({}, []), pattern), /not loaded/)
  assert.match(
    realSourceProblem({ library: menuSceneLibrary().scenes }, pattern),
    /sources are unknown/
  )
})

const row = (title, command, overrides = {}) => ({
  separator: false,
  title,
  enabled: true,
  command,
  entries: null,
  ...overrides
})
const menu = ({ hide = {}, list = {}, scene = {} } = {}) => [
  row('Ready', null, { enabled: false }),
  row('Start recording', 'record'),
  { separator: true },
  row('Hide screen', 'hideScreen', hide),
  row('Switch scene', null, {
    entries: [row('Menu one', 'switchScene'), row('Menu two', 'switchScene', scene)],
    ...list
  })
]
const expected = [
  ['Start recording', 'record'],
  ['Hide screen', 'hideScreen'],
  ['Switch scene', ['Menu one', 'Menu two']]
]

test('a menu whose rows each run their own command has no problems', () => {
  assert.deepEqual(menuProblems(menu(), expected), [])
})

test('a wrong, missing or dimmed command is named, also inside the scene list', () => {
  for (const [parts, problem] of [
    [{ hide: { command: 'openVideorc' } }, /"Hide screen" runs openVideorc, not hideScreen/],
    [{ hide: { command: null } }, /"Hide screen" runs nothing of ours/],
    [{ hide: { enabled: false } }, /"Hide screen" is dimmed/],
    [{ hide: { entries: [] } }, /"Hide screen" opens a list/],
    [{ list: { enabled: false } }, /"Switch scene" is dimmed/],
    [{ list: { command: 'switchScene' } }, /"Switch scene" runs switchScene itself/],
    [{ list: { entries: null } }, /"Switch scene" lists \[\]/],
    [
      { list: { entries: [{ separator: true }, { separator: true }] } },
      /"Switch scene" lists \[\]/
    ],
    [{ scene: { command: 'openVideorc' } }, /"Menu two" runs openVideorc, not switchScene/],
    [{ scene: { command: null } }, /"Menu two" runs nothing of ours/],
    [{ scene: { enabled: false } }, /"Menu two" is dimmed/]
  ]) {
    const problems = menuProblems(menu(parts), expected)
    assert.equal(problems.length, 1, JSON.stringify(problems))
    assert.match(problems[0], problem)
  }
})

test('a row too many, too few or out of place is a problem', () => {
  const [line, start, ...rest] = menu()
  for (const entries of [
    [line, ...rest],
    [line, start, row('Surprise', 'quit'), ...rest],
    [line, ...rest, start],
    [],
    null
  ]) {
    assert.match(menuProblems(entries, expected)[0], /^the rows are/)
  }
})
