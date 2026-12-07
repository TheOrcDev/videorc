// Whether a node of a GPUI window's tree (the UI driver's `ui-tree`) is on
// screen. A node inside a scroll container is prepainted at its unclipped,
// scrolled place, and the tree marks every node visible, so neither a node's
// own bounds nor `visible` say it is shown: only the window's viewport does.
// The window node carries it as its bounds (`parse_gpui_tree`, from the
// frame's `viewport_size`). A tree without it throws: no check passes on a
// guess.

/** Every node of the raw tree, with its bounds (collectNodes keeps none). */
export function rawNodes(tree) {
  const out = []
  const walk = (node) => {
    if (!node || typeof node !== 'object') return
    out.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return out
}

/** The window's viewport (the root node's bounds); throws without one. */
export function viewport(tree) {
  const root = tree?.tree ?? tree
  const b = root?.bounds
  if (!b || !(b.width > 0) || !(b.height > 0)) {
    throw new Error("The window's tree has no viewport (its root has no bounds).")
  }
  return b
}

/** Whether a node lies wholly inside the window's viewport. */
export function inView(tree, node) {
  const win = viewport(tree)
  const b = node?.bounds
  if (!b) return false
  return (
    b.x >= win.x &&
    b.y >= win.y &&
    b.x + b.width <= win.x + win.width &&
    b.y + b.height <= win.y + win.height
  )
}

/**
 * A labelled node in view whose left edge lies between `minX` and `maxX`,
 * at least `margin` points inside the viewport's top and bottom: somewhere to
 * put the pointer and scroll a column.
 */
export function anchorInView(tree, { minX, maxX, margin = 100 }) {
  const win = viewport(tree)
  return rawNodes(tree).find(
    (n) =>
      n.label &&
      n.bounds &&
      n.bounds.x > minX &&
      n.bounds.x < maxX &&
      n.bounds.y > win.y + margin &&
      n.bounds.y + n.bounds.height < win.y + win.height - margin
  )
}
