// Windows parity proof for what two Library row menu items do (docs/gpui/parity.md P1341, P1344): "Make a clean cut…"
// opens Sidekick → Clean cut on that recording, and noise cleanup either sends a Basic account to Premium or, with
// Premium, starts the cleanup job.
//
//   node scripts/parity-proof.mjs --mitm --build target/debug --area library-menu-work \
//     --scenarios scripts/lib/parity-proof-library-menu-work.mjs \
//     --rows scripts/lib/parity-proof-library-menu-work.mjs --out <records dir>
//
// Fake recordings only: `sessions.list` is answered by the backend proxy (`--mitm`), its paths don't exist, so nothing
// on disk is read or changed. Clean cut opens on the recording and nothing in its card is pressed, so no cut starts and
// nothing uploads. The Premium page is caught by the debug URL capture (`interceptUrls`), so no browser opens. Premium
// is a pushed `entitlements.updated` the proxy sends (the backend's own plan never changes), and `noiseCleanup.start`
// is answered by the proxy with a fake job, so no audio is processed; the account goes back to Basic after. Silent:
// nothing here plays a sound.

const LIBRARY = { tab: 'library' }
const NOW = Date.UTC(2026, 11, 9, 12, 0, 0)
const started = new Date(NOW - 86_400_000)

const RECORDING = {
  id: 'proof-rec-1',
  title: 'Proof talk',
  startedAt: started.toISOString(),
  endedAt: new Date(started.getTime() + 300_000).toISOString(),
  status: 'completed',
  mode: 'record',
  outputPath: 'C:\\nonexistent\\videorc-proof\\proof-rec-1.mp4',
  mp4Path: 'C:\\nonexistent\\videorc-proof\\proof-rec-1.mp4',
  container: 'mp4',
  durationMs: 300_000,
  fileSizeBytes: 52_428_800,
  healthEventCount: 0,
  sessionLogCount: 0,
  aiArtifactCount: 0,
  commentCount: 0,
  sceneLabel: 'Screen + Camera'
}

const LIST = { ok: true, payload: { items: [RECORDING] } }
const STORAGE = { ok: true, payload: { count: 1, totalBytes: 52_428_800 } }

// A capture that starts and ends: the Library reads its list again (nothing records).
const FAKE_LIST = [
  { mitm: { 'sessions.list': LIST, 'sessions.storage': STORAGE }, wait: 100 },
  {
    event: 'recording.status',
    payload: {
      state: 'recording',
      sessionId: 'proof-reread',
      startedAt: new Date(NOW).toISOString(),
      durationMs: 0
    },
    wait: 400
  },
  { event: 'recording.status', payload: { state: 'idle' }, wait: 1500 }
]

// `entitlements.updated` as the backend sends it.
const entitlements = (premium) => ({
  schemaVersion: 1,
  tier: premium ? 'premium' : 'basic',
  source: premium ? 'creem' : 'local-default',
  capabilities: [
    premium
      ? { featureId: 'noise-cleanup', state: 'enabled' }
      : {
          featureId: 'noise-cleanup',
          state: 'disabled',
          reason: 'Noise cleanup is part of Videorc Premium.'
        }
  ],
  limits: {
    recording: { maxWidth: 3840, maxHeight: 2160, maxFps: 60 },
    streaming: {
      maxWidth: 3840,
      maxHeight: 2160,
      maxFps: 60,
      maxBitrateKbps: 30_000,
      maxDestinations: 5
    }
  }
})

// The fake job, stamped now. Each look first ends the last look's job as completed with no copy (so the row offers
// "Reduce noise" again, not "Retry cleanup" and no completion notice), then the press answers a newer one.
const job = (status) => {
  const at = new Date().toISOString()
  return {
    id: 'proof-noise-job',
    sourceSessionId: 'proof-rec-1',
    status,
    progressPercent: 40,
    preset: 'voice',
    createdAt: at,
    updatedAt: at
  }
}
const FRESH_JOB = {
  run: async ({ mitm, sleep }) => {
    await mitm.push('noiseCleanup.status', job('completed'))
    await sleep(300)
    await mitm.set({ 'noiseCleanup.start': { ok: true, payload: job('processing') } })
  },
  wait: 300
}

const MENU = { click: { id: 'actions-proof-rec-1/trigger' }, wait: 500 }
const CLOSE_MENU = [{ key: 'Escape', wait: 300 }]
const BACK_TO_LIBRARY = [{ click: { id: 'Shell::library' }, wait: 800 }]
const URLS = (answer) => answer?.openedUrls ?? answer?.result?.openedUrls ?? []
const STOP_CAPTURE = { cmd: ['os-integration-parity-seed', { clear: true }], wait: 200 }
const BASIC = [
  { mitmClear: true, wait: 100 },
  { event: 'entitlements.updated', payload: entitlements(false), wait: 600 },
  { mitm: { 'sessions.list': LIST, 'sessions.storage': STORAGE }, wait: 100 }
]

export const SCENARIOS = [
  {
    // The fake recording in the list.
    id: 'work-rows',
    open: LIBRARY,
    steps: FAKE_LIST,
    close: []
  },
  {
    // P1341: "Make a clean cut…" opens Sidekick → Clean cut on that recording.
    id: 'work-clean-cut',
    open: LIBRARY,
    steps: [
      MENU,
      { click: { name: 'Make a clean cut…', role: 'menu-item' }, wait: 1500 },
      { check: { has: ['Clean cut'] } }
    ],
    close: BACK_TO_LIBRARY,
    finally: BACK_TO_LIBRARY
  },
  {
    // P1344, Basic: "Reduce noise · Premium" opens the Premium page (captured, no browser).
    id: 'work-noise-locked',
    open: LIBRARY,
    steps: [
      { cmd: ['os-integration-parity-seed', { interceptUrls: true }], wait: 200 },
      MENU,
      { click: { name: 'Reduce noise · Premium', role: 'menu-item' }, wait: 800 },
      {
        run: async ({ command }) => {
          const urls = URLS(await command('os-integration-parity-seed', {}))
          if (!urls.some((url) => /\/premium$/.test(url)))
            throw new Error(`The Premium page didn't open: ${JSON.stringify(urls)}`)
        },
        wait: 100
      },
      STOP_CAPTURE
    ],
    close: [],
    finally: [STOP_CAPTURE]
  },
  {
    // P1344, Premium: "Reduce noise" starts the cleanup job and the row shows it.
    id: 'work-noise-premium',
    open: LIBRARY,
    steps: [
      { event: 'entitlements.updated', payload: entitlements(true), wait: 800 },
      FRESH_JOB,
      MENU,
      { check: { has: ['Reduce noise'], lacks: ['Reduce noise · Premium'] } },
      { click: { name: 'Reduce noise', role: 'menu-item' }, wait: 1200 },
      // The job runs: the row's menu now offers to cancel it, at its progress.
      MENU,
      { check: { has: ['Cancel cleanup · 40%'], lacks: ['Reduce noise'] } },
      ...CLOSE_MENU
    ],
    close: BASIC,
    finally: [...CLOSE_MENU, ...BASIC]
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  {
    row: 'P1341',
    title: 'Menu "Make a clean cut…" opens Clean cut',
    kind: 'text',
    states: ['work-clean-cut'],
    label: '^Clean cut$'
  },
  {
    row: 'P1344',
    title: 'Menu noise cleanup starts the job ("Cancel cleanup · 40%" after the press)',
    kind: 'text',
    states: ['work-noise-premium'],
    label: '^Clean up noise in Proof talk$'
  }
]
