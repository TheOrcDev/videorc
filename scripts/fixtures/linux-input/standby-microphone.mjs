// Linux proof of P436's idle line: with no session, the standing-by
// microphone (`audio.mic.arm`) feeds the Sources meter; a microphone that
// can't open says "Live level unavailable. Recording still works."
// (`idleLevelUnavailableReason`). The microphone is a PulseAudio id the lab
// can't open (it has no sound server), as a missing device would be.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --scenarios scripts/fixtures/linux-input/standby-microphone.mjs --out <dir>

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
// A PulseAudio source id (its name, hex), for a source that isn't there.
const MISSING_MICROPHONE = `microphone:linux-pulse:${Buffer.from('alsa_input.videorc-harness-missing').toString('hex')}`
const LINE = 'Live level unavailable. Recording still works.'

export const scenarios = [
  {
    id: 'p436-idle-level-unavailable',
    rows: [
      {
        row: 'P436',
        title: '"Live level unavailable. Recording still works."',
        verb: 'force-state'
      }
    ],
    setup: [
      {
        command: 'studio-capture-configure',
        params: { config: { sources: { microphoneId: MISSING_MICROPHONE } } },
        settleMs: 1000
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('sources')
      // The arm is asked once the page shows; its failed open answers.
      let line = null
      for (let i = 0; i < 20 && !line; i += 1) {
        await sleep(250)
        line = collectNodes(await ui.tree()).find((n) => n.label === LINE)
      }
      const state = await command('studio-state', {})
      return {
        checks: [
          check(
            'P436',
            line && state?.phase === 'idle',
            `idle (${state?.phase}) with a microphone that can't open: ${line ? `${line.role} "${line.label}"` : 'no line'}`
          )
        ]
      }
    },
    cleanup: [
      {
        command: 'studio-capture-configure',
        params: { config: { sources: { microphoneId: null } } }
      }
    ]
  }
]
