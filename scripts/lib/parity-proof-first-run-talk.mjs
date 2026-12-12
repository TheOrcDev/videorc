// Windows parity proof for first run's "Set level for me" (P1479), with the owner talking into a real microphone.
//
//   VIDEORC_PROOF_TALK_MIC="Microphone (USB PnP Sound Device)" \
//     pnpm proof:parity --real-devices --build target/debug --area first-run-talk \
//     --scenarios scripts/lib/parity-proof-first-run-talk.mjs --rows scripts/lib/parity-proof-first-run-talk.mjs
//
// RUN IT ONLY WITH THE OWNER AT THE MICROPHONE, after saying what to do: it opens the named real microphone (its
// DirectShow name, as Windows lists it) and waits for speech. Nothing records, nothing plays, and the gain it sets is
// the proof's own throwaway profile's. The microphone is closed again at the end.
//
// The Gain starts at +6 dB, so a quiet microphone's speech still clears the −45 dBFS the check counts as speech and the
// press has to move it. The owner talks from the moment "Sound check" shows: "Set level for me" comes on once it has
// heard 3 s of speech, its press clears what it heard (the line under the meter is back to "Say something…") and sets
// the Gain that puts speech at −12 dBFS, and talking on brings "Sounds good." The fader carries no value in the tree,
// so that verdict is the proof the new Gain fits the voice. The meter's feed is the standing-by microphone, which setup
// asks for while it is open (`MeterPage::Setup`); before that, and before the Studio heard it showed at launch, the bar
// never moved.

const STUDIO = { tab: 'studio' }
const NAME = process.env.VIDEORC_PROOF_TALK_MIC ?? ''
// Videorc's id for a DirectShow microphone: its name in hex (`parse_windows_dshow_microphone_id`).
const MIC_ID = `microphone:windows-dshow:${Buffer.from(NAME, 'utf8').toString('hex')}`
const SAY_SOMETHING = 'Say something. The bar moves when Videorc hears you.'
const once = (step) => ({ ...step, firstLook: true })
const gain = (db) => ({
  cmd: ['studio-capture-configure', { config: { audio: { microphoneGainDb: db } } }],
  wait: 600
})

// Refused before the proof launch, not at import: the area files' row test imports every one without it.
export const LAUNCH = {
  before: async () => {
    if (!NAME) throw new Error('Set VIDEORC_PROOF_TALK_MIC to the microphone the owner talks into.')
    return () => {}
  }
}

export const SCENARIOS = [
  {
    id: 'fr-sound-talk',
    open: STUDIO,
    steps: [
      { cmd: ['select-microphone-device', { microphoneId: MIC_ID, settleMs: 1500 }], wait: 500 },
      gain(6),
      {
        cmd: ['open-tab', { ...STUDIO, dialog: 'first-run', step: 'sound', goal: 'stream' }],
        wait: 1500
      },
      once({ shot: 'opened' }),
      // The owner talks: the button comes on after 3 s of speech.
      once({ check: { enabled: ['Set level for me'], timeoutMs: 90_000 } }),
      once({ click: { name: 'Set level for me', role: 'button' }, wait: 0 }),
      once({ check: { has: [SAY_SOMETHING], disabled: ['Set level for me'], timeoutMs: 2000 } }),
      // Talking on at the new Gain.
      once({ check: { has: ['Sounds good.'], timeoutMs: 90_000 } })
    ],
    close: [{ click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 400 }],
    finally: [
      { click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 400 },
      { ...gain(0), optional: true },
      { cmd: ['select-microphone-device', { off: true }], optional: true }
    ]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P1479',
    title: '"Set level for me"',
    kind: 'control',
    states: ['fr-sound-talk'],
    label: '^Set level for me$',
    role: 'button'
  }
]
