// Linux proof of the talk-show host's work without UI (plan 260, Linux
// switch), read from the app's own log (proof-linux-input keeps it as
// app.log): P395 the room controller (an open room replaces the Preview with
// the Show stage and the host takes the room's identity), P397 the cloud
// recording watch (a cloud recording that stops is reported to the Library)
// and P399 Videorc Camera's retire when the host's identity changes. The
// gallery's fake room and pushed `cloud.state` only: run with --mitm.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/show-stage-host.mjs --out <dir>

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { collectNodes } from '../../lib/parity-proof.mjs'
import { openRoomStatus } from './destinations-guests.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const outDir = (() => {
  const at = process.argv.indexOf('--out')
  return at > 0 ? process.argv[at + 1] : null
})()
/** The app's log lines after `from` lines that match `pattern`. */
function logLines(pattern, from = 0) {
  if (!outDir) return []
  return readFileSync(join(outDir, 'app.log'), 'utf8')
    .split('\n')
    .slice(from)
    .filter((line) => pattern.test(line))
}
const logLength = () =>
  outDir ? readFileSync(join(outDir, 'app.log'), 'utf8').split('\n').length : 0
const HOST = /Talk-show host: Videorc Camera retire for (.*)$/

export const scenarios = [
  {
    id: 'p395-p399-room-controller',
    rows: [
      { row: 'P395', title: 'Room controller (no UI)', verb: 'force-state' },
      { row: 'P399', title: 'Videorc Camera retire', verb: 'force-state' }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('studio')
      await sleep(800)
      // Only this scenario opens a room: the whole log is read, in order.
      const start = 0
      await command('gallery-seed-show-stage', { kind: 'open' })
      await sleep(2000)
      const stage = collectNodes(await ui.tree()).find((n) =>
        /show-stage|Show stage/i.test(`${n.id} ${n.label}`)
      )
      const opened = logLines(HOST, start)
      await command('gallery-seed-show-stage', { kind: 'closed' })
      await sleep(1500)
      const closed = logLines(HOST, start)
      return {
        checks: [
          check(
            'P395',
            stage && opened.some((line) => /Some\("host:sh_gallery_show_stage"\)/.test(line)),
            `an open room: Show stage ${stage ? `${stage.role} "${stage.label}"` : 'absent'}; host identity: ${opened.map((l) => l.replace(/^.*retire for /, '')).join(', ') || 'none'}`
          ),
          check(
            'P399',
            closed.findIndex((line) => /retire for None$/.test(line)) >
              closed.findIndex((line) => /Some\("host:sh_gallery_show_stage"\)/.test(line)) &&
              closed.some((line) => /Some\(/.test(line)),
            `retire on each identity change: ${closed.map((l) => l.replace(/^.*retire for /, '')).join(' → ') || 'none'}`
          )
        ]
      }
    },
    cleanup: [{ command: 'gallery-seed-show-stage', params: { kind: 'none' }, settleMs: 500 }]
  },
  {
    id: 'p397-cloud-recording-watch',
    rows: [{ row: 'P397', title: 'Cloud recording watch', verb: 'force-state' }],
    act: async (_h, { sleep, mitm }) => {
      const start = logLength()
      const status = openRoomStatus()
      await mitm.push('cloud.state', {
        ...status,
        recording: { active: true, since: '2026-12-05T10:00:00Z' }
      })
      await sleep(1200)
      await mitm.push('cloud.state', { ...status, recording: { active: false } })
      await sleep(1500)
      const stopped = logLines(/Talk-show host: cloud recording stopped \(Library watch\)/, start)
      return {
        checks: [
          check(
            'P397',
            stopped.length > 0,
            `a cloud recording on, then off: ${stopped.length ? stopped[0].replace(/^.*Talk-show host: /, '') : 'no report'}`
          )
        ]
      }
    },
    cleanup: [{ command: 'gallery-seed-show-stage', params: { kind: 'none' }, settleMs: 500 }]
  }
]
