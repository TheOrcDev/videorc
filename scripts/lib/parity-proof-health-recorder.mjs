// Windows parity proof for Health's missing-recorder alert (docs/gpui/parity.md P068). Health reads
// `health.ping` once, at launch, so its answer is a launch override (`LAUNCH.initOverrides`, a
// mitm patch saying FFmpeg isn't available): the run's own file, apart from
// `parity-proof-health.mjs`. The same launch shows the Studio's blocked Record (P120). Nothing records.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area health-recorder \
//     --scenarios scripts/lib/parity-proof-health-recorder.mjs \
//     --rows scripts/lib/parity-proof-health-recorder.mjs

export const LAUNCH = {
  initOverrides: { 'health.ping': { patch: { ffmpeg: { available: false } } } }
}

const RECORDER_MISSING = "Videorc's recorder isn't available. Export a support bundle from Health."
const esc = (words) => words.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

export const SCENARIOS = [
  {
    id: 'h-ffmpeg-missing',
    open: { tab: 'diagnostics' },
    steps: [],
    expect: ["Videorc's recorder isn't available"],
    close: []
  },
  // P120: on the Studio, the missing recorder blocks Record, and the row under the buttons is one step from the
  // fix: Open Health, with the reason as its description (pressed in close).
  {
    id: 'h-studio-blocked',
    open: { tab: 'studio' },
    steps: [
      {
        check: {
          cmd: ['ui-find', { id: 'session-blocked-jump' }],
          fields: { element: { label: 'Open Health', description: RECORDER_MISSING } }
        }
      },
      {
        check: {
          cmd: ['ui-find', { label: 'Record', role: 'button' }],
          fields: { element: { enabled: false } }
        }
      }
    ],
    close: [
      { click: { id: 'session-blocked-jump' }, wait: 1200 },
      { check: { cmd: ['main-window-state'], fields: { page: 'Diagnostics' } } }
    ]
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
  },
  {
    row: 'P120',
    title: 'Blocked Record: "Open Health" (opens the page in close)',
    kind: 'control',
    states: ['h-studio-blocked'],
    label: '^Open Health$',
    role: 'button',
    description: `^${esc(RECORDER_MISSING)}$`
  },
  {
    row: 'P120',
    title: 'Record off while the recorder is missing',
    kind: 'text',
    states: ['h-studio-blocked'],
    label: '^Record$',
    role: 'button',
    disabled: true
  }
]
