// Windows parity proof for the Captions page's livestream blocker (docs/gpui/parity.md P634): with captions on and a
// 60 fps recording, the page says captions can't go out on the next livestream before Go Live is ever pressed.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area captions-blocker \
//     --scenarios scripts/lib/parity-proof-captions-blocker.mjs \
//     --rows scripts/lib/parity-proof-captions-blocker.mjs --out <records dir>
//
// The same fake Premium account and caption answers as `parity-proof-captions.mjs` (the caption runtime never starts,
// no microphone is transcribed, nothing reaches a caption service); a pushed `captions.status` says Ready, as the
// runtime does before a recording or livestream. The 60 fps recording is the debug `studio-capture-configure`, merged
// into the proof profile's capture config and put back to 30 fps after. Nothing records or goes live and nothing plays.

import { LAUNCH as CAPTIONS_LAUNCH } from './parity-proof-captions.mjs'

// `captions.start` answers Ready, as the runtime does before a recording or livestream (an empty answer reads as a start
// that never happened, with its error alert).
export const LAUNCH = {
  initOverrides: {
    ...CAPTIONS_LAUNCH.initOverrides,
    'captions.start': { ok: true, payload: { state: 'ready', desiredEnabled: true } }
  }
}

const CAPTIONS = { tab: 'captions' }
const SWITCH = { click: { name: 'Live captions', role: 'switch' }, wait: 1000 }
const video = (fps) => ({
  cmd: ['studio-capture-configure', { config: { video: { preset: `1080p${fps}`, fps } } }],
  wait: 600
})
const IDLE = [
  { event: 'captions.status', payload: { state: 'idle' }, wait: 600 },
  { event: 'captions.cleared', payload: {}, wait: 300 }
]

export const SCENARIOS = [
  {
    // P634: captions on, a 60 fps recording: the blocker alert with its reason.
    id: 'cap-blocker',
    open: CAPTIONS,
    steps: [
      video(60),
      SWITCH,
      {
        event: 'captions.status',
        payload: { state: 'ready', desiredEnabled: true, remainingSeconds: 3600 },
        wait: 800
      },
      { check: { has: ["Captions can't go out on your next livestream"], timeoutMs: 4000 } }
    ],
    close: [SWITCH, ...IDLE, video(30)]
  }
]

const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

export const ROWS = [
  text('P634', 'The blocker', ['cap-blocker'], "^Captions can't go out on your next livestream$"),
  text(
    'P634',
    'Its reason',
    ['cap-blocker'],
    '^Captions on a livestream work up to 30 fps\\. Choose a 30 fps quality in Output'
  )
]
