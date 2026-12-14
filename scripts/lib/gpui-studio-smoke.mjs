// Pure helpers for `smoke:gpui-studio` (plan 260 Phase 3), kept here for the unit test.

/** Every word under a tree node: labels and the values text nodes carry. */
export function nodeWords(node) {
  if (!node) return ''
  const words = []
  const walk = (current) => {
    if (current.visible === false) return
    if (typeof current.label === 'string' && current.label) words.push(current.label)
    if (typeof current.value === 'string' && current.value) words.push(current.value)
    for (const child of current.children ?? []) walk(child)
  }
  walk(node)
  return words.join(' ')
}

/**
 * Whether a `ui-tree` answer carries GPUI element ids, which the smoke's
 * selectors (`{ id: 'session-record' }`) match. gpui-pre 0.3.14 puts an
 * element id in the accessibility dump only under `debug_assertions`, so a
 * release binary's tree has buttons but no ids.
 *
 * - `'ids'`: some node has an id.
 * - `'no-ids'`: the window has drawn content (a button) and no node has an id.
 * - `'not-ready'`: no content yet, so nothing to judge.
 */
export function elementIdSupport(tree) {
  if (!tree) return 'not-ready'
  let content = false
  const stack = [tree]
  while (stack.length > 0) {
    const node = stack.pop()
    if (typeof node.id === 'string' && node.id) return 'ids'
    if (node.role === 'button') content = true
    stack.push(...(node.children ?? []))
  }
  return content ? 'no-ids' : 'not-ready'
}

/** The failure for a GPUI build whose accessibility tree has no element ids. */
export function missingElementIdsMessage(binary) {
  const which = binary ? ` (${binary})` : ''
  return (
    `gpui-studio: FAIL — the app's accessibility tree has no element ids${which}, ` +
    'so this is a release build. gpui-pre only puts element ids in that tree in a ' +
    'debug build (debug_assertions), and this smoke finds controls by id ' +
    '(session-record), so it cannot drive a release build. Use a debug build: ' +
    'unset VIDEORC_GPUI_APP_BINARY and VIDEORC_DEV_BACKEND_PROFILE=release, or ' +
    'point VIDEORC_GPUI_APP_BINARY at a target/debug build.'
  )
}

/** Whether the preview has converged: the committed scene is on screen. */
export function previewConverged(first, latest) {
  if (!latest || latest.sceneRevision == null) return false
  if (latest.sceneRevision !== latest.frameSceneRevision) return false
  return Number(latest.framesRendered ?? 0) > Number(first?.framesRendered ?? 0)
}
