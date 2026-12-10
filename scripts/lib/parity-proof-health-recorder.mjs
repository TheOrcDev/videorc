// Windows parity proof for Health's missing-recorder alert (docs/gpui/parity.md P068). Health reads
// `health.ping` once, at launch, so its answer is a launch override (`LAUNCH.initOverrides`, a
// mitm patch saying FFmpeg isn't available): the run's own file, apart from
// `parity-proof-health.mjs`. Nothing records.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area health-recorder \
//     --scenarios scripts/lib/parity-proof-health-recorder.mjs \
//     --rows scripts/lib/parity-proof-health-recorder.mjs

export const LAUNCH = {
  initOverrides: { 'health.ping': { patch: { ffmpeg: { available: false } } } }
}

export const SCENARIOS = [
  {
    id: 'h-ffmpeg-missing',
    open: { tab: 'diagnostics' },
    steps: [],
    expect: ["Videorc's recorder isn't available"],
    close: []
  }
]

export const ROWS = [
  {
    row: 'P068',
    title: '"Videorc\'s recorder isn\'t available"',
    kind: 'text',
    states: ['h-ffmpeg-missing'],
    label: "^Videorc's recorder isn't available$",
    role: null
  }
]
