// Linux proof of P403: a portal screen share whose dialog ended without a
// share ("Not shared") is asked again by Sources → Refresh, as Electron's
// Refresh does (`screenShareNeedsAsking`, then `refreshPreview`). The lab has
// no desktop portal, so the device list is answered as a desktop with one
// lists it, and the screen start (which would open the share dialog) is
// answered through backend-mitm: run with --mitm. The start is read from the
// app's own log (app.log): each one logs its `(screen-pick)` line.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/sources-refresh-portal.mjs --out <dir>

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { collectNodes } from '../../lib/parity-proof.mjs'

const outDir = (() => {
  const at = process.argv.indexOf('--out')
  return at > 0 ? process.argv[at + 1] : null
})()
const screenPicks = () =>
  outDir
    ? readFileSync(join(outDir, 'app.log'), 'utf8')
        .split('\n')
        .filter((line) => /capture exclusion .*\(screen-pick\)/.test(line))
    : []
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const AT = '2026-12-05T10:00:00Z'
const PORTAL = 'screen:portal:monitor'
// The backend's words when the share dialog closed without an answer
// (`PortalCaptureState::PortalLost`).
const LOST = 'The screen share dialog closed unexpectedly. Choose your screen again.'

const device = (id, name, kind) => ({ id, name, kind, status: 'available' })
const screenStatus = (state, message) => ({
  state,
  sourceId: PORTAL,
  targetFps: 30,
  framesCaptured: 0,
  droppedFrames: 0,
  includeCursor: true,
  excludeCurrentProcessWindows: false,
  updatedAt: AT,
  ...(message ? { message } : {})
})

export const launch = {
  initOverrides: {
    // A desktop with a portal lists its monitor and window entries.
    'devices.list': {
      ok: true,
      payload: {
        devices: [
          device(PORTAL, 'Entire screen', 'screen'),
          device('window:portal:window', 'A window', 'window')
        ],
        warnings: []
      }
    }
  }
}

export const scenarios = [
  {
    id: 'p403-refresh-asks-again',
    rows: [{ row: 'P403', title: 'Refresh re-asks the portal share', verb: 'click' }],
    setup: [
      {
        rpc: {
          'devices.list': launch.initOverrides['devices.list'],
          // The share dialog would open here: answered as starting.
          'preview.screen.start': { ok: true, payload: screenStatus('starting') }
        }
      },
      {
        command: 'studio-capture-configure',
        params: { config: { sources: { screenId: PORTAL } } },
        settleMs: 1000
      }
    ],
    act: async (_h, { ui, sleep, mitm, command }) => {
      await ui.openTab('sources')
      await sleep(1000)
      // The dialog closed without a share.
      await mitm.push('preview.screen.status', screenStatus('permission-needed', LOST))
      await sleep(800)
      const chip = collectNodes(await ui.tree()).find((n) => n.label === 'Not shared')
      const before = screenPicks().length
      await command('ui-click', { label: 'Refresh', role: 'button' })
      let after = before
      for (let i = 0; i < 12 && after === before; i += 1) {
        await sleep(500)
        after = screenPicks().length
      }
      // Live: a second Refresh reads the devices only.
      await mitm.push('preview.screen.status', screenStatus('live'))
      await sleep(600)
      await command('ui-click', { label: 'Refresh', role: 'button' })
      await sleep(2500)
      const live = screenPicks().length
      return {
        checks: [
          {
            row: 'P403',
            pass: Boolean(chip) && after === before + 1 && live === after,
            detail: `dialog closed without a share: chip ${said(chip)}; Refresh asked again: ${after - before} screen start(s) (${
              screenPicks()
                .at(-1)
                ?.replace(/^.*Studio: /, '') ?? 'none'
            }); Refresh while live: ${live - after} more`
          }
        ]
      }
    }
  }
]
