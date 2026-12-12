// Windows parity proof for the parts of every Sources strip (docs/gpui/parity.md P423-P425): More opens as it was left,
// launch to launch (Electron's `readMoreOpen`, `videorc.sources.more.<id>`), and from a click anywhere on the header;
// the header's status chip and tag; and a value off its default is a button that puts it back.
//
//   VIDEORC_CAPTION_CONTRACT_TEST=1 node scripts/parity-proof.mjs --build target/debug --area sources-more \
//     --scenarios scripts/lib/parity-proof-sources-more.mjs --rows scripts/lib/parity-proof-sources-more.mjs \
//     --out <records dir>
//
// Before the proof launch the run's own profile is given "More microphone settings: open", as an earlier launch that
// left it open writes it, so the app opens with it open. Pressing More then writes the profile's file shut and open
// again (read back from the file). The only microphone is the debug build's silent synthetic one. Gain is set to +6 dB in the settings and its readout
// pressed to put it back to 0 dB. Silent: nothing plays and nothing records.

import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const KEY = 'videorc.sources.more.microphone'
const store = (profileDir) => join(profileDir, 'ui-local.json')
const readStore = (profileDir) => {
  const file = store(profileDir)
  return existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : {}
}

export const LAUNCH = {
  before: async ({ profileDir }) => {
    writeFileSync(store(profileDir), JSON.stringify({ ...readStore(profileDir), [KEY]: '1' }))
    return () => {}
  }
}

const SOURCES = { tab: 'sources' }
const audio = (patch) => ({
  cmd: ['studio-capture-configure', { config: { audio: patch } }],
  wait: 800
})
// The debug build's silent synthetic microphone (listed under VIDEORC_CAPTION_CONTRACT_TEST=1): the Muted chip shows
// only over a picked microphone.
const TEST_MIC = 'microphone:coreaudio:4294967295'
const pickMic = {
  cmd: ['select-microphone-device', { microphoneId: TEST_MIC, settleMs: 1500 }],
  wait: 500
}
const micOff = { cmd: ['select-microphone-device', { off: true }], wait: 800 }
const mute = (muted) => ({ cmd: ['studio-microphone-mute', { muted }], wait: 800 })
// Only an open More shows the sync slider.
const MORE_OPEN = 'Microphone sync'
const RESET = '+6.0 dB. Reset to 0.0 dB'

export const SCENARIOS = [
  {
    // P423: More microphone settings opens as the last launch left it: open.
    id: 'more-remembered',
    open: SOURCES,
    steps: [{ check: { has: [MORE_OPEN] } }],
    close: [],
    finally: []
  },
  {
    // P423: pressing More writes it shut, and open again.
    id: 'more-written',
    open: SOURCES,
    steps: [
      {
        run: async ({ command, sleep, profileDir }) => {
          const press = () =>
            command('ui-click', {
              label: 'More microphone settings',
              role: 'button',
              timeoutMs: 4000
            })
          const saved = () => readStore(profileDir)[KEY]
          if (saved() !== '1') throw new Error(`More wasn't saved open: ${saved()}`)
          await press()
          await sleep(800)
          if (saved() !== undefined) throw new Error(`More shut wasn't saved: ${saved()}`)
          await press()
          await sleep(800)
          if (saved() !== '1') throw new Error(`More open wasn't saved: ${saved()}`)
        },
        wait: 300
      },
      { check: { has: [MORE_OPEN] } }
    ],
    close: [],
    finally: []
  },
  {
    // P423: a click on the header (its title here) shuts More and opens it again, as Electron's stretched trigger; a
    // click on the header's Mute only mutes (and is undone).
    id: 'more-header-click',
    open: SOURCES,
    steps: [
      {
        run: async ({ command, sleep, profileDir }) => {
          const open = async () =>
            await command('ui-tree', { depth: 64 }).then(
              (tree) => JSON.stringify(tree).includes('"Microphone sync"'),
              () => null
            )
          const saved = () => readStore(profileDir)[KEY]
          const header = () =>
            command('ui-click', { label: 'Microphone', role: 'label', timeoutMs: 4000 })
          const mute = (label) => command('ui-click', { label, role: 'button', timeoutMs: 4000 })
          if (!(await open())) throw new Error('More was not open to start.')
          await header()
          await sleep(800)
          if ((await open()) || saved() !== undefined)
            throw new Error(`The header click didn't shut More (saved ${saved()}).`)
          await header()
          await sleep(800)
          if (!(await open()) || saved() !== '1')
            throw new Error(`The header click didn't open More (saved ${saved()}).`)
          await mute('Mute microphone')
          await sleep(800)
          const stillOpen = await open()
          await mute('Unmute microphone')
          await sleep(800)
          if (!stillOpen) throw new Error('Mute shut More: the header click heard it.')
          if (!(await open())) throw new Error('Unmute shut More: the header click heard it.')
        },
        wait: 300
      },
      { check: { has: [MORE_OPEN, 'Mute microphone'] } }
    ],
    close: [],
    finally: []
  },
  {
    // P424: the header's status chip ("Muted") and its tag ("Sync +40 ms", a sync the user set).
    id: 'chip-and-tag',
    open: SOURCES,
    steps: [
      pickMic,
      audio({ microphoneSyncOffsetMs: 40, microphoneSyncOffsetUserSet: true }),
      mute(true),
      { check: { has: ['Muted', 'Sync +40 ms'] } }
    ],
    close: [mute(false), audio({ microphoneSyncOffsetMs: 0, microphoneSyncOffsetUserSet: false })],
    finally: [
      mute(false),
      audio({ microphoneSyncOffsetMs: 0, microphoneSyncOffsetUserSet: false }),
      micOff
    ]
  },
  {
    // P425: Gain off its default shows a readout that puts it back.
    id: 'gain-off-default',
    open: SOURCES,
    steps: [audio({ microphoneGainDb: 6 }), { check: { has: [RESET] } }],
    close: [audio({ microphoneGainDb: 0 })],
    finally: [audio({ microphoneGainDb: 0 })]
  },
  {
    // P425: pressing it puts Gain back to 0 dB, and the readout is plain again.
    id: 'gain-reset',
    open: SOURCES,
    steps: [
      audio({ microphoneGainDb: 6 }),
      { click: { name: RESET, role: 'button' }, wait: 1000 },
      { check: { lacks: [RESET] } }
    ],
    close: [audio({ microphoneGainDb: 0 })],
    finally: [audio({ microphoneGainDb: 0 })]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P423',
    title: 'More opens as last left (remembered per source)',
    kind: 'control',
    states: ['more-remembered', 'more-written', 'more-header-click'],
    label: '^More microphone settings$',
    role: 'button'
  },
  {
    row: 'P424',
    title: 'Status chip "Muted"',
    kind: 'text',
    states: ['chip-and-tag'],
    label: '^Muted$'
  },
  {
    row: 'P424',
    title: 'Tag "Sync +40 ms"',
    kind: 'text',
    states: ['chip-and-tag'],
    label: '^Sync \\+40 ms$'
  },
  {
    row: 'P425',
    title: 'Value readout reset ("+6.0 dB. Reset to 0.0 dB"; pressed, gone)',
    kind: 'control',
    states: ['gain-off-default'],
    label: '^\\+6\\.0 dB\\. Reset to 0\\.0 dB$',
    role: 'button'
  }
]
