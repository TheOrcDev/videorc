// Linux proof of P100: the palette's "Hide Stream Manager from stream" row
// is off on Linux (no window can be hidden from screen capture there), and
// a screen reader reads why, as cmdk reads the row's context in Electron.
// The row's accessible description carries the reason (videorc-ui's
// CommandItem::accessibility_description).
//
//   videorc-lab -- pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/palette-reason.mjs --out <dir>
//
// The check reads the window's accessibility tree.

const ROW = 'Hide Stream Manager from stream'
const REASON = 'This system cannot hide a window from screen capture.'

/** A node of the raw tree (collectNodes drops `enabled` and the actions). */
function rawNode(tree, test) {
  let found = null
  const walk = (node) => {
    if (!node || found) return
    if (test(node)) found = node
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return found
}

async function openPalette(ui, sleep, search) {
  await ui.press('k', { modifiers: ['control'] })
  await sleep(1000)
  for (const char of search) {
    await ui.press(char === ' ' ? 'Space' : char)
    await sleep(40)
  }
  await sleep(500)
}

export const scenarios = [
  {
    id: 'p100-palette-reason',
    rows: [
      {
        row: 'P100',
        title: 'Hide Stream Manager from stream, off on Linux with its reason',
        verb: 'force-state'
      }
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(600)
      await openPalette(ui, sleep, 'Hide Stream')
      const row = rawNode(await ui.tree(), (n) => n.label === ROW)
      return {
        checks: [
          {
            row: 'P100',
            pass: Boolean(row && row.enabled === false && row.description === REASON),
            detail: row
              ? `${row.role} "${row.label}" ${row.enabled === false ? 'disabled' : 'enabled'}, description "${row.description ?? ''}"`
              : 'no row'
          }
        ]
      }
    },
    restore: async (_h, { ui, sleep }) => {
      if (!rawNode(await ui.tree(), (n) => n.label === ROW))
        await openPalette(ui, sleep, 'Hide Stream')
    }
  }
]
