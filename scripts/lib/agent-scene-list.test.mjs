import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import { sceneListFault } from './agent-scene-list.mjs'

const catalog = JSON.parse(
  readFileSync(new URL('../../protocol-fixtures/agent-tools.json', import.meta.url), 'utf8')
)
const electron = (position) => ({
  id: `scene-${position}`,
  name: 'Screen',
  position,
  key: 'Ctrl+Alt+Shift+1',
  shows: 'Test pattern',
  onStream: position === 1
})
const gpui = (position) => ({
  ...electron(position),
  appScene: false,
  followsApp: false,
  savesAudio: false,
  layout: 'screen-camera'
})

test('both apps answer list_scenes as the catalog says', () => {
  assert.equal(sceneListFault(catalog, [electron(1), electron(2)], { gpui: false }), null)
  assert.equal(sceneListFault(catalog, [gpui(1), gpui(2)], { gpui: true }), null)
  // A scene without a layout of its own leaves it out.
  const { layout: _layout, ...bare } = gpui(1)
  assert.equal(sceneListFault(catalog, [bare], { gpui: true }), null)
})

test('a field the catalog does not name is a leak, on both apps', () => {
  const leaking = { ...gpui(2), windowTitle: 'Bank' }
  for (const isGpui of [true, false]) {
    assert.equal(
      sceneListFault(catalog, [gpui(1), leaking], { gpui: isGpui }),
      'scene 2: windowTitle is not in the catalog'
    )
  }
})

test('a missing field, a wrong type and a wrong order are named', () => {
  const { shows: _shows, ...silent } = electron(1)
  assert.equal(sceneListFault(catalog, [silent], { gpui: false }), 'scene 1: shows is missing')
  assert.equal(
    sceneListFault(catalog, [electron(1)], { gpui: true }),
    'scene 1: appScene is missing'
  )
  assert.equal(
    sceneListFault(catalog, [{ ...gpui(1), followsApp: 'com.app' }], { gpui: true }),
    'scene 1: followsApp is not a boolean'
  )
  assert.equal(
    sceneListFault(catalog, [electron(2)], { gpui: false }),
    'scene 1: position is 2, not 1'
  )
})
