// Windows parity proof of the Scenes list with a library from a newer Videorc (P279, P454, P456, #2786).
//
// The Studio reads `videorc.scenes.v2` once, at launch, so the library is a launch override
// (`LAUNCH.initOverrides`, a mitm patch storing a version-3 library): the run's own file, apart from
// `parity-proof-scenes-list.mjs`. The library is read-only, so nothing is written over the stored data.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area scenes-read-only \
//     --scenarios scripts/lib/parity-proof-scenes-read-only.mjs \
//     --rows scripts/lib/parity-proof-scenes-read-only.mjs

export const LAUNCH = {
  initOverrides: {
    'ui.settings.get': {
      patch: { entries: { 'videorc.scenes.v2': JSON.stringify({ version: 3, scenes: [] }) } }
    }
  }
}

export const SCENARIOS = [
  {
    id: 'scenes-read-only',
    open: { tab: 'studio' },
    steps: [],
    close: []
  }
]

const RO = ['scenes-read-only']

export const ROWS = [
  {
    row: 'P454',
    title: '"Add scene…" off, with "Update Videorc to change your scenes."',
    kind: 'text',
    states: RO,
    label: '^Add scene…$',
    role: 'button',
    disabled: true,
    description: '^Update Videorc to change your scenes\\.$'
  },
  {
    row: 'P456',
    title: 'Scene library error line',
    kind: 'text',
    states: RO,
    label: '^Update Videorc to open these scenes\\. Your saved data is preserved\\.$',
    role: 'label'
  },
  {
    row: 'P279',
    title: 'Library error line (the Studio Scenes section)',
    kind: 'text',
    states: RO,
    label: '^Update Videorc to open these scenes\\. Your saved data is preserved\\.$',
    role: 'label'
  }
]
