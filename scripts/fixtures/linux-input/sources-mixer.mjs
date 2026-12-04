// Linux proof of the Sources audio mixer's microphone level lines (plan 260,
// Linux switch), read during a take the Studio's own Record starts (the
// smoke's isolated profile keeps it; nothing lands in the owner's folders).
// P434's microphone is the backend's debug-only synthetic one
// (`microphone:coreaudio:4294967295`), whose tone the harness injects
// (`audio.test.inject-pcm`); it is a fixture, never a device.
//
//   VIDEORC_CAPTION_CONTRACT_TEST=1 scripts/linux-headless-lab.sh \
//     pnpm proof:linux-input -- --scenarios scripts/fixtures/linux-input/sources-mixer.mjs \
//     --out <dir>
//
// P436 (the level unavailable lines) has no state here: GPUI's Sources page
// never reads the standing-by microphone's open failure (the idle line), and
// the session line needs a listed microphone, which the lab has none of.
//
// Every check reads the window's accessibility tree.

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const SYNTHETIC_MICROPHONE = 'microphone:coreaudio:4294967295'

const pick = (microphoneId) => ({
  command: 'studio-capture-configure',
  params: { config: { sources: { microphoneId } } },
  settleMs: 2500
})
const micOff = [
  { command: 'studio-capture-configure', params: { config: { sources: { microphoneId: null } } } }
]
/** The raw tree's "Microphone level" meters, with their values. */
async function microphoneMeters(ui) {
  const found = []
  const walk = (node) => {
    if (!node || typeof node !== 'object') return
    if (node.role === 'meter' && node.label === 'Microphone level') found.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  const tree = await ui.tree()
  walk(tree?.root ?? tree)
  return found
}

/** The fixture's tone into the take's synthetic microphone. */
async function injectTone(command, durationMs = 1200) {
  const state = await command('studio-state', {})
  const sessionId = state?.status?.sessionId
  return command('backend-debug-rpc', {
    method: 'audio.test.inject-pcm',
    params: { sessionId, durationMs, rawPeak: 0.3 },
    timeoutMs: 10000
  })
}

const record = [
  { command: 'enable-synthetic-source', params: { settleMs: 1000 } },
  { command: 'studio-record', params: { timeoutMs: 30000 }, settleMs: 1500 }
]
const stop = [{ command: 'studio-stop', params: { timeoutMs: 60000 } }, ...micOff]

export const scenarios = [
  {
    id: 'p434-microphone-level',
    rows: [{ row: 'P434', title: '"Microphone level" meter (live level)', verb: 'force-state' }],
    setup: [pick(SYNTHETIC_MICROPHONE), ...record],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('sources')
      await sleep(500)
      const readings = []
      for (let burst = 0; burst < 4; burst += 1) {
        // The fixture's tone, 1.2 s at a time, read while it plays.
        const injected = injectTone(command)
        for (let i = 0; i < 4; i += 1) {
          await sleep(250)
          readings.push((await microphoneMeters(ui)).map((m) => m.value ?? '').join(' | '))
        }
        await injected
      }
      const peak = Math.max(0, ...readings.map((r) => Number(/^(\d+) of/.exec(r)?.[1] ?? 0)))
      const meters = await microphoneMeters(ui)
      return {
        checks: [
          check(
            'P434',
            meters.length > 0 && peak > 0,
            `recording with the fixture microphone: ${meters.length} meter(s) "Microphone level"; readings while its tone plays: ${[...new Set(readings)].join('; ')} (peak ${peak} lit)`
          )
        ],
        readings
      }
    },
    // A look change redraws: play the tone again for each shot.
    restore: async (_h, { command, sleep }) => {
      const injected = injectTone(command)
      await sleep(500)
      return injected
    },
    cleanup: stop
  }
]
