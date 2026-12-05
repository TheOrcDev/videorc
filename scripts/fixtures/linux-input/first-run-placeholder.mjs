// Linux proof of P1462: until the saved settings arrive, the window is one
// solid fill (no sidebar, no setup, no title band), as Electron's while the
// setup chunk loads. The launch's `ui.settings.get` is answered 25 s late
// through backend-mitm (run with --mitm); the shots show the fill and the
// tree holds no page controls.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/first-run-placeholder.mjs --out <dir>

import { join } from 'node:path'
import { labOnlyProblem } from '../../lib/linux-headless-lab-guard.mjs'
import { collectNodes } from '../../lib/parity-proof.mjs'

/** The run's --out (the runner's shots come after `act`, too late here). */
const outDir = (() => {
  const at = process.argv.indexOf('--out')
  return at > 0 ? process.argv[at + 1] : null
})()

export const launch = { initOverrides: { 'ui.settings.get': { delayMs: 25000 } } }

// The launcher skips first run by default; this proof is first run's.
export function setup({ env }) {
  env.VIDEORC_SMOKE_SKIP_FIRST_RUN = '0'
}

const PAGE_BUTTONS = ['Studio', 'Sources', 'Settings', 'Skip setup']

export const scenarios = [
  {
    id: 'p1462-placeholder',
    rows: [{ row: 'P1462', title: 'First-run placeholder', verb: 'force-state' }],
    act: async (_h, { ui, sleep, mitm, shoot }) => {
      // While the placeholder shows, the window has no node but itself (the
      // driver says so); a shot of the lab's display shows the fill.
      let said = null
      let found = []
      try {
        const nodes = collectNodes(await ui.tree())
        found = nodes.filter((n) => PAGE_BUTTONS.includes(n.label)).map((n) => n.label)
        said = `${nodes.length} nodes`
      } catch (error) {
        said = String(error?.message ?? error)
      }
      // The app window only (the runner's swaymsg rect + grim -g), and only
      // in the lab: never a whole display, never a host session (fail closed).
      let shot = null
      const notLab = labOnlyProblem(process.env)
      if (outDir && !notLab) {
        const path = join(outDir, 'p1462-placeholder-during.png')
        if (await shoot(path)) shot = path
      }
      // The app asks again every 15 s ("still waiting"); without the delay
      // the next answer lands, and the runner's own tree and shots follow.
      await mitm.clear()
      for (let i = 0; i < 40; i += 1) {
        const ready = await ui
          .tree()
          .then((tree) =>
            collectNodes(tree).some((n) => n.label === 'Studio' || n.label === 'Skip setup')
          )
          .catch(() => false)
        if (ready) break
        await sleep(1000)
      }
      return {
        checks: [
          {
            row: 'P1462',
            pass: found.length === 0 && /only the window/.test(said) && Boolean(shot),
            detail: `settings not yet read: ${said}; page controls ${found.join(', ') || 'none'}; shot ${shot ? 'p1462-placeholder-during.png' : `none${notLab ? ` (refused: ${notLab})` : ''}`}`
          }
        ]
      }
    }
  }
]
