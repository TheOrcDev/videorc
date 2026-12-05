// Linux proof of P396: the host's computer rings the join chime when a guest
// asks to join, once per burst (2 s). The backend rings it from its own poll
// of the room's guests, which the lab can't reach, so the debug-only
// `test.joinChime.ring` rings it the same way (`join_chime::ring`); each
// ring's outcome is read from the app's own log (app.log). The chime plays
// to the default output: run the lab with its private PipeWire (one null
// sink, no sound device, nothing reaches the host), or it reads "not rung".
// It refuses, ringing nothing, outside the lab or with a sound server env
// variable pointing outside it (`labAudioProblem`).
//
//   videorc-lab -- pipewire-lab.sh <out> pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/join-chime.mjs --out <dir>

import { readFileSync } from 'node:fs'
import { join } from 'node:path'

import { labAudioProblem } from '../../lib/linux-headless-lab-guard.mjs'

const outDir = (() => {
  const at = process.argv.indexOf('--out')
  return at > 0 ? process.argv[at + 1] : null
})()
const chimeLines = () =>
  outDir
    ? readFileSync(join(outDir, 'app.log'), 'utf8')
        .split('\n')
        .filter((line) => line.includes('[join-chime]'))
        .map((line) => line.replace(/^.*\[join-chime\] /, ''))
    : []

export const scenarios = [
  {
    id: 'p396-join-chime',
    rows: [{ row: 'P396', title: 'Join request chime', verb: 'force-state' }],
    act: async (_h, { sleep, command }) => {
      // Fail closed: the chime plays to the default output, so it rings only
      // in the lab (its PipeWire under the lab's runtime dir), never on a
      // host's speakers.
      const notLab = labAudioProblem(process.env)
      if (notLab) {
        return {
          checks: [{ row: 'P396', pass: false, detail: `refused, nothing rung: ${notLab}` }]
        }
      }
      const ring = async () =>
        (
          await command('backend-debug-rpc', {
            method: 'test.joinChime.ring',
            params: {},
            timeoutMs: 10000
          })
        )?.played
      const first = await ring()
      // A second request in the same burst rings no second chime.
      const second = await ring()
      await sleep(2300)
      const third = await ring()
      await sleep(800)
      const lines = chimeLines()
      return {
        checks: [
          {
            row: 'P396',
            pass:
              first === true &&
              second === false &&
              third === true &&
              lines.join('|') ===
                'rang for a join request|not rung: one rang under 2 s ago|rang for a join request',
            detail: `played ${first}, then ${second} in the same burst, then ${third} after 2.3 s; log: ${lines.join(' / ') || 'none'}`
          }
        ]
      }
    }
  }
]
