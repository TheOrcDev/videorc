import assert from 'node:assert/strict'
import { test } from 'node:test'

import { anchorInView, inView, rawNodes, viewport } from './input-proof-view.mjs'

/** A window 1180 x 751 whose scrolled column runs on far below the fold. */
const tree = {
  role: 'window',
  bounds: { x: 0, y: 0, width: 1180, height: 751 },
  children: [
    { role: 'heading', label: 'Destinations', bounds: { x: 224, y: 9, width: 120, height: 20 } },
    {
      role: 'group',
      label: 'Setup',
      bounds: { x: 224, y: 50, width: 700, height: 2400 },
      children: [
        { role: 'button', label: 'YouTube', bounds: { x: 250, y: 300, width: 200, height: 28 } },
        // Prepainted below the fold, as a scroll container's children are.
        {
          role: 'group',
          label: 'Kick destination',
          bounds: { x: 250, y: 1900, width: 600, height: 120 }
        }
      ]
    }
  ]
}

const node = (label) => rawNodes(tree).find((n) => n.label === label)

test('a node inside the viewport is in view', () => {
  assert.equal(inView(tree, node('YouTube')), true)
})

test('a node below the viewport is not in view, though the column holding it reaches it', () => {
  assert.equal(inView(tree, node('Kick destination')), false)
  // The column's own bounds run past the fold: the viewport, not the lowest
  // node, is the edge.
  assert.equal(inView(tree, node('Setup')), false)
})

test('a node above the viewport, or with no bounds, is not in view', () => {
  assert.equal(inView(tree, { bounds: { x: 250, y: -40, width: 100, height: 28 } }), false)
  assert.equal(inView(tree, { label: 'no bounds' }), false)
  assert.equal(inView(tree, undefined), false)
})

test('a tree without a viewport fails closed instead of guessing', () => {
  const bare = { ...tree, bounds: null }
  assert.throws(() => viewport(bare), /no viewport/)
  assert.throws(() => inView(bare, node('YouTube')), /no viewport/)
  assert.throws(() => anchorInView(bare, { minX: 240, maxX: 900 }), /no viewport/)
})

test('the scroll anchor is a node shown inside the viewport, never one below it', () => {
  const anchor = anchorInView(tree, { minX: 240, maxX: 900 })
  assert.equal(anchor.label, 'YouTube')
  const onlyBelow = {
    ...tree,
    children: [
      { role: 'group', label: 'Kick destination', bounds: node('Kick destination').bounds }
    ]
  }
  assert.equal(anchorInView(onlyBelow, { minX: 240, maxX: 900 }), undefined)
})

test('the window tree may come wrapped, as ui.tree() answers it', () => {
  assert.equal(viewport({ tree }).height, 751)
})
