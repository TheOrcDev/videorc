// Linux proof of the Sources page's Video rows (plan 260, Linux switch): the
// Screen row's status chip, the Camera row's chip and facts. The camera is
// the backend's debug-only fixture camera (`VIDEORC_FIXTURE_CAMERA`, never a
// device); the screen is the desktop portal's entry, whose share the lab
// can't grant, so its states are the backend's `preview.screen.status`
// events, pushed (no portal, no capture). The lab has no portal that can
// share a screen, so the backend lists its portal entries unavailable
// (#2937): the P412 scenarios push the device list of a desktop whose portal
// can (`devices.changed` with them available, the fixture camera kept).
//
//   VIDEORC_FIXTURE_CAMERA=$PWD/scripts/fixtures/camera-background \
//     scripts/linux-headless-lab.sh pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/sources-video.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const DIALOG_LOST = 'The screen share dialog closed unexpectedly. Choose your screen again.'

// The backend's fixture camera row (`camera_fixture::fixture_camera_device`).
const FIXTURE_CAMERA = {
  id: `camera:avfoundation-native:${Buffer.from('videorc-fixture-camera').toString('hex')}`,
  name: 'Fixture camera (dev)',
  kind: 'camera',
  status: 'available'
}
// A desktop whose portal can share: its monitor and window entries available.
const portalDesktop = {
  event: 'devices.changed',
  payload: {
    devices: [
      { id: 'screen:portal:monitor', name: 'Entire screen', kind: 'screen', status: 'available' },
      { id: 'window:portal:window', name: 'A window', kind: 'window', status: 'available' },
      FIXTURE_CAMERA
    ],
    warnings: []
  },
  settleMs: 800
}
const pickScreen = {
  command: 'select-screen-device',
  params: { timeoutMs: 8000, settleMs: 1500 },
  settleMs: 500
}
const screenStatus = (payload) => ({
  event: 'preview.screen.status',
  payload: { sourceId: 'screen:portal:monitor', ...payload },
  settleMs: 1200
})

async function videoRows(ui) {
  const nodes = collectNodes(await ui.tree())
  const at = nodes.findIndex((n) => n.role === 'heading' && n.label === 'Video')
  const end = nodes.findIndex((n, i) => i > at && n.role === 'heading' && n.label === 'Audio')
  return nodes.slice(at, end < 0 ? undefined : end)
}

export const scenarios = [
  {
    id: 'p412-screen-not-shared',
    rows: [
      { row: 'P412', title: '"Screen" row status chip: Not shared (Linux)', verb: 'force-state' }
    ],
    setup: [
      portalDesktop,
      pickScreen,
      screenStatus({ state: 'permission-needed', message: DIALOG_LOST })
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('sources')
      await sleep(800)
      const rows = await videoRows(ui)
      const chip = rows.find((n) => n.label === 'Not shared')
      return { checks: [check('P412', chip, `portal share dialog lost: ${said(chip)}`)] }
    }
  },
  {
    id: 'p412-screen-failed',
    rows: [{ row: 'P412', title: '"Screen" row status chip: Failed', verb: 'force-state' }],
    setup: [
      portalDesktop,
      pickScreen,
      screenStatus({ state: 'failed', message: 'harness failure' })
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('sources')
      await sleep(800)
      const rows = await videoRows(ui)
      const chip = rows.find((n) => n.label === 'Failed')
      return { checks: [check('P412', chip, `screen failed to start: ${said(chip)}`)] }
    }
  },
  {
    id: 'p417-p420-camera',
    rows: [
      { row: 'P417', title: '"Camera" row status chip', verb: 'force-state' },
      { row: 'P420', title: 'Camera facts line', verb: 'force-state' }
    ],
    setup: [{ command: 'select-camera-device', params: { settleMs: 2000 }, settleMs: 500 }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('sources')
      await sleep(1500)
      const rows = await videoRows(ui)
      const chip = rows.find((n) => n.label === 'Receiving')
      const facts = rows.find((n) => /^\d+ × \d+ · \d+ fps$/.test(n.label ?? ''))
      return {
        checks: [
          check('P417', chip, `the fixture camera, sending: ${said(chip)}`),
          check('P420', facts, `its format: ${said(facts)}`)
        ]
      }
    },
    cleanup: [{ command: 'select-camera-device', params: { off: true } }]
  }
]
