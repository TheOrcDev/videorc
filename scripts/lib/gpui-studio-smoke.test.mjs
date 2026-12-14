import assert from 'node:assert/strict'
import test from 'node:test'

import {
  elementIdSupport,
  missingElementIdsMessage,
  nodeWords,
  previewConverged
} from './gpui-studio-smoke.mjs'

const window = (children) => ({ role: 'window', label: 'Videorc', children })

test('a debug build tree carries element ids', () => {
  const tree = window([
    { role: 'group', children: [{ role: 'button', label: 'Record', id: 'session-record' }] }
  ])
  assert.equal(elementIdSupport(tree), 'ids')
})

test('a release build tree has buttons but no element ids', () => {
  const tree = window([
    { role: 'group', children: [{ role: 'button', label: 'Record', children: [] }] },
    { role: 'button', label: 'Settings', id: '' }
  ])
  assert.equal(elementIdSupport(tree), 'no-ids')
})

test('a tree with no drawn content yet is not judged', () => {
  assert.equal(elementIdSupport(null), 'not-ready')
  assert.equal(elementIdSupport(window([])), 'not-ready')
  assert.equal(elementIdSupport(window([{ role: 'label', value: 'Loading' }])), 'not-ready')
})

test('the no-ids failure names the cause, the binary and the debug build', () => {
  const message = missingElementIdsMessage('/builds/release/Videorc')
  assert.match(message, /no element ids/)
  assert.match(message, /\/builds\/release\/Videorc/)
  assert.match(message, /debug build/)
  assert.match(message, /session-record/)
  assert.doesNotMatch(missingElementIdsMessage(undefined), /\(undefined\)/)
})

test('a button reads the words of its text nodes, not hidden ones', () => {
  const record = {
    role: 'button',
    children: [
      { role: 'label', value: 'Record' },
      { role: 'label', value: 'Space', visible: false }
    ]
  }
  assert.equal(nodeWords(record), 'Record')
  assert.equal(nodeWords(null), '')
})

test('the preview converges once the committed scene is drawn and frames advance', () => {
  const first = { sceneRevision: 3, frameSceneRevision: 2, framesRendered: 10 }
  assert.equal(previewConverged(first, first), false)
  assert.equal(
    previewConverged(first, { sceneRevision: 3, frameSceneRevision: 3, framesRendered: 10 }),
    false,
    'no new frame yet'
  )
  assert.equal(
    previewConverged(first, { sceneRevision: 3, frameSceneRevision: 3, framesRendered: 12 }),
    true
  )
  assert.equal(previewConverged(first, { sceneRevision: null }), false)
})
