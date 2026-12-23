/**
 * The rules `smoke:status-item` keeps, apart from the app it drives: a profile
 * whose scenes all show the test pattern, the check that nothing real can be
 * captured, and what each row of the menu must run.
 */
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'

import { isFixtureDeviceId } from './smoke-fixture-devices.mjs'

/** The scenes the profile starts with, the first one on stream. */
export const MENU_SCENES = ['Test picture', 'Menu one', 'Menu two']

/** A built-in layout without a camera, so a switch never needs one. */
const layout = (layoutPreset) => ({
  layoutPreset,
  cameraTransformMode: 'preset',
  cameraTransform: null,
  cameraCorner: 'bottom-right',
  cameraSize: 'medium',
  cameraShape: 'rectangle',
  cameraMargin: 32,
  cameraFit: 'fill',
  cameraMirror: false,
  cameraZoom: 100,
  cameraOffsetX: 0,
  cameraOffsetY: 0,
  arrangementMode: 'preset',
  sourceTransformOverrides: {}
})

/** The scene library as Videorc stores it (`videorc.scenes.v2`). */
export function menuSceneLibrary(now = new Date().toISOString()) {
  return {
    version: 2,
    onStreamId: 'menu-scene-0',
    verticalLayoutsRepaired: true,
    scenes: MENU_SCENES.map((name, index) => ({
      id: `menu-scene-${index}`,
      name,
      createdAt: now,
      updatedAt: now,
      shows: { kind: 'test-pattern' },
      layouts: {
        horizontal: layout('screen-only'),
        vertical: layout('vertical-screen-only')
      },
      background: null
    }))
  }
}

/**
 * Writes those scenes into a profile no app has opened yet. A fresh profile's
 * own scenes show the main display, and the Studio's scene cards take a still
 * of it as soon as the window opens.
 */
export async function seedMenuProfile(profileDir) {
  const { DatabaseSync } = await import('node:sqlite')
  mkdirSync(profileDir, { recursive: true })
  const database = new DatabaseSync(join(profileDir, 'videorc.sqlite3'))
  try {
    database.exec(
      'CREATE TABLE app_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL)'
    )
    const now = new Date().toISOString()
    // The store holds each UI setting as the text the app wrote.
    database
      .prepare('INSERT INTO app_settings (key, value_json, updated_at) VALUES (?, ?, ?)')
      .run('ui:videorc.scenes.v2', JSON.stringify(JSON.stringify(menuSceneLibrary(now))), now)
  } finally {
    database.close()
  }
}

/**
 * Why the app could capture something real, or null while it can't: every
 * scene shows the test pattern, the test pattern is on, no screen, window or
 * app is picked, and a picked camera or microphone is a fixture. Anything it
 * can't read is a reason too. `scenes` is `studio-scenes-state`, `studio` is
 * `studio-state`.
 */
export function realSourceProblem(scenes, studio) {
  const library = scenes?.library
  if (!Array.isArray(library) || library.length === 0) return 'the scenes are not loaded'
  for (const scene of library) {
    if (scene?.shows?.kind !== 'test-pattern') {
      return `the scene "${scene?.name}" shows ${scene?.shows?.kind ?? 'something unknown'}, not the test pattern`
    }
  }
  if (studio?.testPattern !== true) return 'the test pattern is off'
  const sources = scenes?.working?.sources
  if (!sources || typeof sources !== 'object') return 'the picked sources are unknown'
  for (const key of ['screenId', 'screenName', 'screenUuid', 'windowId', 'windowName', 'app']) {
    if (sources[key]) return `${key} is picked: ${JSON.stringify(sources[key])}`
  }
  for (const key of ['cameraId', 'microphoneId']) {
    if (sources[key] && !isFixtureDeviceId(sources[key])) {
      return `${key} is not a test device: ${JSON.stringify(sources[key])}`
    }
  }
  return null
}

/**
 * What is wrong with the menu's rows under its status line; empty when each is
 * there, in order, enabled and wired to its own command. `expected` is
 * `[title, command]` per row, or `[title, [scene names]]` for the row that
 * opens the scene list: it runs nothing itself, its scenes do.
 */
export function menuProblems(entries, expected) {
  const rows = (list) => (list ?? []).filter((row) => !row.separator)
  const titles = (list) => list.map((row) => row.title)
  const problems = []
  const found = rows(entries).slice(1)
  const wanted = expected.map(([title]) => title)
  if (JSON.stringify(titles(found)) !== JSON.stringify(wanted)) {
    return [`the rows are ${JSON.stringify(titles(found))}, not ${JSON.stringify(wanted)}`]
  }
  const plain = (row, command) => {
    if (row.enabled !== true) problems.push(`"${row.title}" is dimmed`)
    if (row.command !== command) {
      problems.push(`"${row.title}" runs ${row.command ?? 'nothing of ours'}, not ${command}`)
    }
    if (row.entries !== null) problems.push(`"${row.title}" opens a list`)
  }
  expected.forEach(([title, runs], index) => {
    const row = found[index]
    if (typeof runs === 'string') {
      plain(row, runs)
      return
    }
    if (row.enabled !== true) problems.push(`"${title}" is dimmed`)
    if (row.command !== null) problems.push(`"${title}" runs ${row.command} itself`)
    const listed = rows(row.entries)
    if (JSON.stringify(titles(listed)) !== JSON.stringify(runs)) {
      problems.push(
        `"${title}" lists ${JSON.stringify(titles(listed))}, not ${JSON.stringify(runs)}`
      )
    }
    for (const scene of listed) plain(scene, 'switchScene')
  })
  return problems
}
