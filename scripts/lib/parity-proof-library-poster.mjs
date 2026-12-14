// Windows parity proof of a Library row's poster (P1332): a real recording's row shows its poster, read from the
// loopback server or backfilled once by `sessions.poster`.
//
//   node scripts/parity-proof.mjs --mitm --keywalk --build target/debug --area library-poster \
//     --scenarios scripts/lib/parity-proof-library-poster.mjs \
//     --rows scripts/lib/parity-proof-library-poster.mjs --out <records dir>
//
// The other Library proofs answer `sessions.list` with fake recordings whose files don't exist, so their rows show the
// glyph. This one lists the proof profile's own two takes, which its seeding records (`rust-ui-baseline-profile.mjs`,
// "library sessions": 12 s of the test pattern into the profile's temp recordings folder, no audio). The poster is
// decorative (`alt=""` in Electron too), so the rows' names are the tree's check and the shots are the poster's
// evidence. Nothing records, imports or plays.

const LIBRARY = { tab: 'library' }

export const SCENARIOS = [
  {
    // P1332: the seeded takes' rows and their posters. The posters are read after the list, so the state waits.
    id: 'library-poster',
    open: LIBRARY,
    steps: [],
    settleMs: 3000
  }
]

export const ROWS = [
  {
    row: 'P1332',
    title: 'A real take has a row (its poster is in the shots)',
    kind: 'control',
    states: ['library-poster'],
    label: '^Select Session \\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}$',
    role: 'check-box'
  }
]
