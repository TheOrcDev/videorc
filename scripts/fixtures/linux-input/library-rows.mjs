// Linux proof of P1334: a Library row's click selects it, Ctrl-click adds or
// removes one, Shift-click selects the run, and a double-click opens the
// recording with the system's player. Fake recordings (`sessions.list` and
// the session path answered through backend-mitm, the file an empty one in
// the run's own profile): run with --mitm. The double-click's open is
// captured, never run: the debug URL interception (os-integration-parity-
// seed `interceptUrls`) records it as a file:// URL. Fails closed: it acts
// only inside the lab (VIDEORC_LAB_INSIDE, its runtime dir under LAB_DIR) and
// only once the seed answered that interception is on.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/library-rows.mjs --out <dir>

import { writeFileSync } from 'node:fs'
import { join } from 'node:path'

const inLab =
  process.env.VIDEORC_LAB_INSIDE === '1' &&
  Boolean(process.env.LAB_DIR) &&
  (process.env.XDG_RUNTIME_DIR ?? '').startsWith(`${process.env.LAB_DIR}/`)

let recordingPath = null

function recording(n) {
  return {
    id: `lab-rec-${n}`,
    title: `Lab recording ${n}`,
    startedAt: `2026-12-0${n}T10:00:00Z`,
    endedAt: `2026-12-0${n}T10:05:00Z`,
    status: 'completed',
    mode: 'record',
    outputPath: `/nonexistent/lab-rec-${n}.mp4`,
    container: 'mp4',
    durationMs: 300000,
    healthEventCount: 0,
    sessionLogCount: 0,
    aiArtifactCount: 0,
    commentCount: 0
  }
}

export const launch = {
  initOverrides: {
    'sessions.list': {
      ok: true,
      payload: { items: [recording(3), recording(2), recording(1)] }
    }
  }
}

// An empty file in the run's own profile stands for the recording.
export function setup({ profileDir }) {
  recordingPath = join(profileDir, 'lab-rec-2.mp4')
  writeFileSync(recordingPath, '')
}

/** Every node of the raw tree (collectNodes keeps no `selected`). */
function rawNodes(tree) {
  const out = []
  const walk = (node) => {
    if (!node) return
    out.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return out
}

export const scenarios = [
  {
    id: 'p1334-library-row-clicks',
    rows: [
      {
        row: 'P1334',
        title: 'Row click / Ctrl- or Shift-click / double-click plays',
        verb: 'click'
      }
    ],
    act: async (_h, { ui, sleep, command, mitm }) => {
      if (!inLab) throw new Error('library-rows acts only inside the lab.')
      await mitm.set({
        'resource.admin.resolve_session_path': { ok: true, payload: { path: recordingPath } }
      })
      const armed = await command('os-integration-parity-seed', { interceptUrls: true })
      if (armed?.ok !== true)
        throw new Error('URL interception is not on; refusing to double-click.')
      await ui.openTab('studio')
      await sleep(400)
      await ui.openTab('library')
      await sleep(1500)
      const selected = async () =>
        rawNodes(await ui.tree())
          .filter(
            (n) => /^Lab recording \d$/.test(n.label ?? '') && n.role === 'list-item' && n.selected
          )
          .map((n) => n.label)
          .sort()
      const click = (label, extra = {}) =>
        command('ui-click', { label, role: 'list-item', ...extra })
      await click('Lab recording 3')
      await sleep(300)
      const one = await selected()
      await click('Lab recording 1', { modifiers: ['control'] })
      await sleep(300)
      const ctrl = await selected()
      await click('Lab recording 3')
      await sleep(300)
      await click('Lab recording 1', { modifiers: ['shift'] })
      await sleep(300)
      const shift = await selected()
      await click('Lab recording 2', { clickCount: 2 })
      await sleep(1500)
      // An empty seed only answers what was captured.
      const opened = (await command('os-integration-parity-seed', {}))?.openedUrls ?? []
      await command('os-integration-parity-seed', { interceptUrls: false })
      return {
        checks: [
          {
            row: 'P1334',
            pass:
              one.join() === 'Lab recording 3' &&
              ctrl.join() === 'Lab recording 1,Lab recording 3' &&
              shift.length === 3 &&
              opened.length === 1 &&
              opened[0] === `file://${recordingPath}`,
            detail: `click: ${one.join(', ')}; Ctrl-click: ${ctrl.join(', ')}; click then Shift-click: ${shift.length} selected; double-click opened (captured): ${opened.join(', ') || 'nothing'}`
          }
        ]
      }
    },
    cleanup: [{ command: 'os-integration-parity-seed', params: { interceptUrls: false } }]
  }
]
