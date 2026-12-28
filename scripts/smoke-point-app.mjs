// Plan 274 S9: Point, the whole feature, end to end through the GPUI app.
//
// An isolated profile, a debug build, the local transcription fake and local
// FFmpeg sinks. It opens no real screen, camera, microphone or account and
// goes live nowhere. The voice is a short spoken file played into the debug
// microphone: it crosses the real audio bus and the fast stream (with only
// Point on: no captions, no Sidekick), the
// fake service finds the speech in the sound it receives, and answers with
// the words 0.8 s after they ended, once the pointer has already moved away.
// So a mark in the right place proves the whole path and the pointer history.
//
// Pass "pattern" (every platform) records the test pattern, streams it to a
// local RTMP sink (plus a vertical one off Linux) and saves a Clip:
//   1 "look at this"      a ring where the pointer was when it was said
//   2 the Point here key  a ring at the pointer
//   3 "highlight this"    the rest of the picture dims
//   -  consent taken back no sound leaves the computer, and nothing is marked
//   4 "never mind"        the ring goes at once
//   5 Hide screen         the ring goes at once, no word or key brings one
//                         while hidden, and Show doesn't put it back
// Pass "pieces" (every platform) refuses the fast stream, as the service does
// with its switch off or the month's minutes used up: "look at this" must
// still mark, later, where the pointer was, and Point must say it is later.
// Pass "window" (macOS) shares a fixture window with a Save and a Deploy
// button and an error line:
//   "the deploy button"     a ring around Deploy, not Save
//   "the frobnicate button" no ring, and the private "Didn't find" event
//   "highlight the error"   the error line stays bright
//   "zoom in on this"       twice the size, and back
//   Hide screen mid-mark    as above, with the screen really hidden
// and, with the fixture camera, a Screen file with no mark in it (D6).
// Pass "clips" (every platform) records nothing: with Point on and only the
// Clips buffer running, spoken words must leave the computer in no way.
//
// Every finished file is decoded frame by frame, and its marks are compared
// in order with the ones asked for (`lib/point-smoke-gate.mjs`): a mark too
// many, too few, in the wrong place or on for too long fails.
//
// On a Mac it runs on a GitHub-hosted machine only (`pointSmokeRefusal`), which
// is slow: `machineAllowance` says what that excuses.
//
// Evidence: VIDEORC_SMOKE_OUTPUT_DIR (the files, a PNG per mark and
// point-report.json).
import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { buildFixtureApps } from './fixtures/build-fixture-apps.mjs'
import { launchDevApp, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { probeVideoSize, saveFramePng } from './lib/camera-background-leak.mjs'
import { startFakeCaptionService } from './lib/fake-caption-service.mjs'
import { launchFixtureApp, stopFixtureApp } from './lib/fixture-app-process.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { waitForOwnedTcpListener } from './lib/live-control-recycle-smoke.mjs'
import {
  POINT_PANEL,
  createSpeechOnset,
  dimAround,
  judgeMarks,
  machineAllowance,
  marksFromFrames,
  pointSmokeRefusal,
  readMark,
  recordingGates
} from './lib/point-smoke-gate.mjs'
import { QUIET_CAMERA } from './lib/blind-spots-capture.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { takeSiblingPaths } from './lib/separate-source-take-gates.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'
import { waitUntilStill } from './lib/ui-stands-still.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const refusal = pointSmokeRefusal()
if (refusal) {
  console.error(refusal)
  process.exit(1)
}
const MACHINE = machineAllowance()

// Point is in the GPUI app only.
process.env.VIDEORC_APP ||= 'gpui'
if (!smokeAppIsGpui()) {
  console.error('smoke:point drives the GPUI app: Point is not in the Electron one.')
  process.exit(1)
}
if (process.env.VIDEORC_DEV_BACKEND_PROFILE === 'release') {
  console.error('smoke:point needs the debug backend: release builds have no test pointer.')
  process.exit(1)
}

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 90_000)
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const outputRoot = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-point-smoke-${Date.now()}`)
)
const userDataDir = join(outputRoot, 'user-data')
const RTMP_PORT_BASE = Number(process.env.VIDEORC_SMOKE_RTMP_PORT ?? 14045)
const MICROPHONE_ID = 'microphone:coreaudio:4294967295'
const FPS = 30
const VIDEO = { preset: 'custom', width: 1920, height: 1080, fps: FPS, bitrateKbps: 6000 }
const VERTICAL_VIDEO = { preset: 'custom', width: 720, height: 1280, fps: FPS, bitrateKbps: 4000 }

/** A mark that runs its course, and one only a clear or Hide screen ends. */
const HOLD_MS = 2000
const LONG_HOLD_MS = 10_000
const WHOLE_MARK = {
  minSeconds: HOLD_MS / 1000 - MACHINE.shortMarkSeconds,
  maxSeconds: HOLD_MS / 1000 + 0.7
}
/** The spoken file: "Okay, so look at this", 1.2 s of speech in 2 s. */
const SPEECH_FILE = resolve(import.meta.dirname, 'fixtures', 'point', 'look-at-this.wav')
const SPEECH_FILE_MS = 2000
const SPEECH_SECONDS = 1.2
/** How long after the speech began the pointer leaves, then the words come. */
const POINTER_LEAVES_AFTER_SECONDS = 1.9
const AWAY = { x: 0.5, y: 0.5 }
/** The test window: 16:9, and small enough for a hosted Mac's display of 1024 x 768 points. */
const PANEL_SIZE = { width: 960, height: 540 }
const POINT_SWITCH = { gpui: { label: 'Point', role: 'button' } }

for (const directory of [outputRoot, userDataDir]) mkdirSync(directory, { recursive: true })
const log = (line) => console.log(`[point] ${line}`)
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))

for (const tool of [ffmpegPath, ffprobePath]) {
  try {
    execFileSync(tool, ['-version'], { stdio: 'ignore' })
  } catch {
    console.error(`${tool} is not runnable; the smoke decodes every file with it.`)
    process.exit(1)
  }
}

const sessionToken = `point-smoke-${randomUUID()}`
const secrets = join(userDataDir, 'videorc-secrets.json')
writeFileSync(secrets, JSON.stringify({ 'account:videorc:session': sessionToken }))
chmodSync(secrets, 0o600)
const speechPcm = join(outputRoot, 'look-at-this.f32le')
execFileSync(ffmpegPath, [
  ...['-v', 'error', '-nostdin', '-y', '-i', SPEECH_FILE],
  ...['-ac', '1', '-ar', '48000', '-c:a', 'pcm_f32le', '-f', 'f32le', speechPcm]
])

/** The newest listen-only stream, and the speech found in its sound. */
let hearing = null
const fake = await startFakeCaptionService({
  smokeSessionToken: sessionToken,
  smokeRealtimeToken: `point-realtime-${randomUUID()}`,
  autoTranscript: false,
  chunkText: '',
  onRealtimeAudio: (client, bytes, rate) => {
    if (hearing?.client !== client) {
      hearing = { client, onset: createSpeechOnset({ rate }) }
      hearing.onset.arm()
    }
    hearing.onset.push(bytes)
  }
})

const receivers = []
const events = []
const report = { platform: process.platform, passes: {} }
let launch
let ws
let smoke
let failed = false

/** The test camera for the Screen file step, in colours far from the ring's. */
const cameraDir = join(outputRoot, 'fixture-camera')
mkdirSync(cameraDir, { recursive: true })
writeFileSync(join(cameraDir, 'fixture.json'), JSON.stringify(QUIET_CAMERA))

try {
  launch = await launchDevApp({
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: (line) => {
      // Point's own lines say what came of a phrase, never its words.
      if (/panicked|ERROR|Point (heard a phrase|looked for a name)/.test(line)) console.log(line)
    },
    env: {
      VIDEORC_APP_DATA_DIR: userDataDir,
      VIDEORC_USER_DATA_DIR: userDataDir,
      VIDEORC_SMOKE_STATE_DIR: outputRoot,
      VIDEORC_SMOKE_OUTPUT_DIR: outputRoot,
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_ENABLE_SMOKE_RPC: '1',
      VIDEORC_PREMIUM_FEATURES: '1',
      VIDEORC_API_BASE_URL: fake.httpOrigin,
      VIDEORC_CAPTION_CONTRACT_TEST: '1',
      VIDEORC_FIXTURE_CAMERA: cameraDir,
      // The debug microphone's speech (audio_fixture_pcm.rs).
      VIDEORC_RNNOISE_TEST_PCM_PATH: speechPcm,
      VIDEORC_SMOKE_DISABLE_NATIVE_MICROPHONE: '0'
    }
  })
  smoke = launch.connections['preview-motion-ready']
  const ready = launch.connections['backend-ready']
  ws = await connectBackend({ ...ready, token: ready.adminToken ?? ready.token }, timeoutMs)
  ws.addEventListener('message', (event) => {
    const message = JSON.parse(event.data)
    if (message.event) events.push(message)
    if (message.event === 'point.notFound') log(`  not found: ${JSON.stringify(message.payload)}`)
  })

  await turnPointOn()
  report.passes.pattern = await patternPass()
  // Names are off until a person turns them on. Long before the first one is
  // said, as a person does: the reader warms up now, which takes a while the
  // first time on a Mac, and says nothing about a name it missed meanwhile.
  assert.equal((await ask('point.get')).listen, 'pointing', 'names must be off at first')
  // Only the window pass says names, and on Linux they would fetch a model.
  if (process.platform === 'darwin') await ask('point.set', { listen: 'pointing-and-names' })
  report.passes.pieces = await piecesPass()
  report.passes.window = await windowPass()
  report.passes.clips = await clipsPass()
  failed = Object.values(report.passes).some((pass) => !pass.ok)
} catch (error) {
  failed = true
  report.error = String(error?.stack ?? error)
  report.transcription = fake.state
  console.error(error)
} finally {
  if (ws) {
    await request(ws, 5000, 'session.stop').catch(() => {})
    ws.close()
  }
  for (const receiver of receivers) if (!receiver.done) receiver.child.kill('SIGKILL')
  await launch?.stop()
  await fake.close()
  writeFileSync(join(outputRoot, 'point-report.json'), JSON.stringify(report, null, 2))
  log(`report: ${join(outputRoot, 'point-report.json')}`)
}
if (failed) {
  console.error('smoke:point FAILED')
  process.exit(1)
}
const skipped = Object.entries(report.passes).filter(([, pass]) => pass.skipped)
for (const [name, pass] of skipped) console.log(`SKIP smoke:point ${name}: ${pass.skipped}`)
console.log('smoke:point PASS')

// ---------------------------------------------------------------- the app

function command(name, params = {}) {
  return requestSmokeCommand(smoke, name, params, { timeoutMs: 30_000 })
}

/** A debug RPC only the app itself may send its backend. */
function debugRpc(method, params) {
  return command('backend-debug-rpc', { method, params, timeoutMs: 20_000 })
}

function ask(method, params) {
  return request(ws, 30_000, method, params)
}

/** As a streamer does it: cloud AI allowed, then Point's switch in the Studio. */
async function turnPointOn() {
  await command('studio-ai-consent', { consent: true })
  const before = await ask('point.get')
  assert.equal(before.enabled, false, 'Point must be off until it is turned on')
  const ui = createUiDriver(smoke)
  // The row under the Preview still moves right after the start.
  await waitUntilStill(() => ui.waitFor(POINT_SWITCH))
  const { element: clicked } = await ui.click(POINT_SWITCH)
  const on = await waitFor(
    () => ask('point.get'),
    (status) => status.enabled,
    'the Studio switch to turn Point on'
  ).catch(async (error) => {
    const now = await ui.waitFor(POINT_SWITCH).catch(String)
    const { entries } = await ask('ui.settings.get', {})
    const kept = JSON.parse(entries['videorc.settings'] ?? '{}').point
    // Off and not kept: the click never reached the switch. On: the app took
    // it, and the backend was not told.
    const where = JSON.stringify({ clicked, now, kept: kept ?? null })
    throw new Error(`${error.message}; the switch: ${where}`)
  })
  assert.equal(on.look, 'circle', 'Circle is the default look')
}

function pointer({ x, y }) {
  return debugRpc('test.focusZoom.pointer', { x, y })
}

/**
 * Says the spoken file with the pointer on `at`, moves the pointer to `then`
 * after the words ended, and only then lets the service answer `text`.
 */
async function say(sessionId, text, { at, then = AWAY }) {
  await pointer(at)
  await sleep(250)
  hearing?.onset.arm()
  const spoken = inject(sessionId)
  // The stream may only open its sound now: it need not send silence.
  const startedAt = await waitFor(
    () => hearing?.onset.startedAt ?? null,
    (at) => at !== null,
    () =>
      hearing
        ? `speech in the sent sound (its loudest 20 ms: ${hearing.onset.peak.toFixed(4)})`
        : `any sound to be sent (${fake.state.realtimeConnections} streams, ${fake.state.audioAppends} frames, ${fake.state.chunkRequests} chunks)`,
    8000
  )
  const { client, onset } = hearing
  await waitFor(
    () => onset.secondsReceived,
    (seconds) => seconds >= startedAt + POINTER_LEAVES_AFTER_SECONDS,
    'the sound after the speech',
    8000
  )
  await pointer(then)
  // Two ticks and more, so the pointer history holds the new place.
  await sleep(80)
  await fake.answerSpeech(client, text, {
    startSecond: startedAt,
    endSecond: startedAt + SPEECH_SECONDS
  })
  await spoken
}

/**
 * Says a phrase about something on the screen. Answers null once it marks, or
 * the private "Didn't find" it got. A screen that took too long to read marks
 * nothing and says so; a person says it again, and so does a slow machine.
 */
async function sayName(sessionId, text, at) {
  for (let attempt = 1; ; attempt += 1) {
    const before = events.length
    await say(sessionId, text, { at })
    const answer = await waitFor(
      async () => ({
        missed: events.slice(before).find(({ event }) => event === 'point.notFound')?.payload,
        marking: (await ask('point.get')).marking
      }),
      ({ missed, marking }) => marking || missed,
      `an answer to "${text}"`
    )
    if (!answer.missed) return null
    if (!answer.missed.outOfTime) return answer.missed
    report.slowReads = (report.slowReads ?? 0) + 1
    assert.ok(attempt < MACHINE.nameTries, `the screen took too long to read ${attempt} times`)
    await sleep(500)
  }
}

function inject(sessionId) {
  return debugRpc('audio.test.inject-pcm', { sessionId, durationMs: SPEECH_FILE_MS, rawPeak: 0.4 })
}

function marking(want, what) {
  return waitFor(
    () => ask('point.get'),
    (status) => status.marking === want,
    what
  )
}

function heard(on, what) {
  return waitFor(
    () => ask('point.get'),
    (status) => status.hearing.on === on,
    what,
    20_000
  )
}

/** Plain "on": Point says why when its marks come late. */
function heardOnTheStream() {
  return waitFor(
    () => ask('point.get'),
    ({ hearing: { on, reasonCode } }) => on && !reasonCode,
    'Point to listen on the fast stream',
    20_000
  )
}

// ------------------------------------------------------- pass: test pattern

async function patternPass() {
  const directory = join(outputRoot, 'pattern')
  mkdirSync(directory, { recursive: true })
  const session = await startSession({
    directory,
    sources: { testPattern: true, microphoneId: MICROPHONE_ID }
  })
  const { sessionId } = session
  const expected = []
  const checks = {}

  await heardOnTheStream()
  await sleep(1000) // A second of picture with no mark, in every file.

  await ask('point.set', { holdMs: HOLD_MS })
  const spot = { x: 0.25, y: 0.75 }
  log('1 "look at this", then the pointer leaves')
  await say(sessionId, 'Okay, so look at this', { at: spot })
  await marking(true, '"look at this" to mark')
  expected.push({ name: 'look at this', look: 'circle', kind: 'circle', ...spot, ...WHOLE_MARK })
  await marking(false, 'the ring to fade')
  await sleep(400)

  log('2 the Point here key')
  const keySpot = { x: 0.75, y: 0.25 }
  await pointer(keySpot)
  await sleep(150)
  await ask('point.mark')
  await marking(true, 'the key to mark')
  await pointer(AWAY)
  expected.push({ name: 'Point here', look: 'circle', kind: 'circle', ...keySpot, ...WHOLE_MARK })
  await marking(false, 'the ring to fade')
  await sleep(400)

  log('3 "highlight this"')
  const highlightSpot = { x: 0.7, y: 0.7 }
  await say(sessionId, 'Okay, so highlight this', { at: highlightSpot })
  await marking(true, '"highlight this" to mark')
  expected.push({ name: 'highlight this', look: 'highlight', ...highlightSpot, ...WHOLE_MARK })
  await marking(false, 'the highlight to fade')

  log('- consent taken back: nothing is sent or marked')
  await command('studio-ai-consent', { consent: false })
  await heard(false, 'Point to stop listening without consent')
  await sleep(500)
  const sentBefore = fake.state.audioBytes
  await pointer(spot)
  await inject(sessionId)
  checks.bytesSentWithoutConsent = fake.state.audioBytes - sentBefore
  assert.equal(checks.bytesSentWithoutConsent, 0, 'sound left the computer without consent')
  await command('studio-ai-consent', { consent: true })
  await heardOnTheStream()

  log('4 "never mind"')
  await ask('point.set', { holdMs: LONG_HOLD_MS })
  const clearSpot = { x: 0.3, y: 0.3 }
  await pointer(clearSpot)
  await sleep(150)
  const clearFrom = Date.now()
  await ask('point.mark')
  await marking(true, 'the key to mark')
  await say(sessionId, 'Okay, never mind', { at: clearSpot })
  await marking(false, '"never mind" to clear')
  expected.push({
    name: 'never mind',
    look: 'circle',
    kind: 'circle',
    ...clearSpot,
    minSeconds: 1.5,
    maxSeconds: (Date.now() - clearFrom) / 1000 + 0.3
  })
  await sleep(500)

  expected.push(await hideMidMark(sessionId, { x: 0.75, y: 0.75 }))
  await sleep(700)

  const files = await stopSession(session)
  checks.piecesSent = fake.state.chunkRequests
  assert.equal(checks.piecesSent, 0, 'sound went up in pieces beside the stream')
  const outputs = {}
  for (const [name, file] of Object.entries(files)) {
    // The pattern fills the vertical picture too, so every place stays as said.
    outputs[name] = await judgeFile(name, file, expected, {
      directory,
      boxes: false, // The test pattern has no words to name.
      tail: name === 'clip',
      minMarks: name === 'clip' ? 2 : expected.length
    })
  }
  const quality = await analyzeRecording(files.recording, {
    ffmpegPath,
    ffprobePath,
    intendedFps: FPS,
    expectAudio: true,
    gates: recordingGates(MACHINE)
  })
  outputs.recording.failures.push(...quality.verdict.failures)
  outputs.recording.ok &&= quality.verdict.pass
  return { ok: Object.values(outputs).every((output) => output.ok), checks, outputs }
}

// ------------------------------------------ pass: no stream, only 3 s pieces

async function piecesPass() {
  const directory = join(outputRoot, 'pieces')
  mkdirSync(directory, { recursive: true })
  const { realtimeConnections } = fake.state
  fake.state.realtimeAvailable = false
  fake.state.realtimeFailureCode = 'captions-realtime-disabled'
  const session = await startSession({
    directory,
    sources: { testPattern: true, microphoneId: MICROPHONE_ID }
  })
  const { hearing: said } = await waitFor(
    () => ask('point.get'),
    ({ hearing: { reasonCode } }) => reasonCode === 'marks-later',
    'Point to say its marks come later',
    20_000
  )
  assert.equal(said.on, true, 'Point must keep listening in pieces')
  await sleep(1000)
  await ask('point.set', { holdMs: HOLD_MS })
  log('6 "look at this" with the fast stream refused')
  const spot = { x: 0.25, y: 0.75 }
  // The service gives no times, so the place comes from the voice's own.
  // A piece may end at any moment of the speech, so its answer is held until
  // the pointer is gone: the mark must still be where it was.
  let answer
  const heldUntil = new Promise((release) => (answer = release))
  fake.state.chunkFinals.push({ text: 'Okay, so look at this', segments: [], heldUntil })
  await pointer(spot)
  await sleep(250)
  const spoken = inject(session.sessionId)
  const saidAt = Date.now()
  try {
    await sleep(POINTER_LEAVES_AFTER_SECONDS * 1000)
    await pointer(AWAY)
    // Two ticks and more, as in `say`.
    await sleep(80)
  } finally {
    answer()
  }
  await marking(true, '"look at this" to mark from a piece')
  const checks = { markAfterMs: Date.now() - saidAt }
  await spoken
  await marking(false, 'the ring to fade')
  await sleep(500)
  const files = await stopSession(session)
  assert.equal(
    fake.state.realtimeConnections,
    realtimeConnections,
    'a stream opened though the service refused it'
  )
  const expected = [
    {
      name: 'look at this, from a piece',
      look: 'circle',
      kind: 'circle',
      ...spot,
      ...WHOLE_MARK
    }
  ]
  const outputs = {
    recording: await judgeFile('recording', files.recording, expected, {
      directory,
      boxes: false,
      minMarks: 1
    })
  }
  return { ok: outputs.recording.ok, checks, outputs }
}

// ---------------------------------------- pass: a shared window with names

/** The panel sits whole in the vertical picture, over its middle band. */
function inVertical(place) {
  const band = (VERTICAL_VIDEO.width * 9) / 16 / VERTICAL_VIDEO.height
  const y = (value) => 0.5 + (value - 0.5) * band
  return {
    ...place,
    ...(typeof place.y === 'number' ? { y: y(place.y) } : {}),
    ...(place.size ? { size: { w: place.size.w, h: place.size.h * band } } : {})
  }
}

async function windowPass() {
  if (process.platform !== 'darwin') return { ok: true, skipped: 'the test window is a macOS app' }
  const directory = join(outputRoot, 'window')
  mkdirSync(directory, { recursive: true })
  const { apps } = buildFixtureApps({ outputDir: join(outputRoot, 'fixture-apps') })
  const panel = await launchFixtureApp(apps.alpha, {
    ...{ x: 40, y: 40, ...PANEL_SIZE },
    args: ['--panel', 'point']
  })
  try {
    // Every place below counts on a window that fills the picture. macOS shrinks
    // one that is wider than the display.
    assert.deepEqual(panel.frame, PANEL_SIZE, 'the test window does not fit this display')
    // A window that just opened may miss the first lists.
    let devices = []
    let shared
    for (let look = 0; look < 40 && shared?.status !== 'available'; look += 1) {
      if (look > 0) await sleep(250)
      devices = (await ask('devices.list', { ffmpegPath })).devices
      shared = devices.find(({ id }) => id === panel.windowId)
    }
    if (shared?.status !== 'available') {
      const ungranted = devices.some(
        ({ kind, status }) => /^(screen|window)$/.test(kind) && status === 'permission-required'
      )
      if (ungranted) return { ok: true, skipped: 'the dev app has no Screen Recording grant' }
      throw new Error(`the test window is not offered: ${JSON.stringify(shared ?? null)}`)
    }
    // Picked before the start, as a person does: a start is refused with a
    // source that shows no picture yet.
    await command('select-screen-device', { sourceId: panel.windowId, settleMs: 500 })
    await waitFor(
      () => ask('preview.screen.status'),
      (status) => status?.state === 'live' && status.sourceId === panel.windowId,
      'the test window to run in the Preview',
      15_000
    )
    const named = await namesInWindow(directory, panel.windowId)
    const screenFile = await screenFileHasNoMark(directory, panel.windowId)
    const outputs = { ...named, ...screenFile }
    return { ok: Object.values(outputs).every((output) => output.ok), outputs }
  } finally {
    await stopFixtureApp(panel)
  }
}

async function namesInWindow(directory, windowId) {
  const { save, deploy, error } = POINT_PANEL
  fake.state.realtimeAvailable = true
  const session = await startSession({
    directory,
    sources: { windowId, microphoneId: MICROPHONE_ID }
  })
  const { sessionId } = session
  await heardOnTheStream()
  await sleep(1500)
  await ask('point.set', { holdMs: HOLD_MS })
  const expected = []
  const spoken = async (name, text, at, mark) => {
    log(`7 ${name}`)
    assert.equal(await sayName(sessionId, text, at), null, `${name} was not found`)
    expected.push({ name, ...mark })
    await marking(false, 'the mark to fade')
    await sleep(500)
  }

  // The pointer is on Save, so only the name can put the ring on Deploy.
  await spoken('"the deploy button"', 'Okay, so the deploy button', save, {
    look: 'circle',
    kind: 'box',
    x: deploy.x,
    y: deploy.y,
    ...WHOLE_MARK
  })

  log('8 a button that is not there')
  const missing = await sayName(sessionId, 'Okay, so the frobnicate button', save)
  assert.ok(missing, 'a name that is not there marked')
  assert.match(missing.words, /frobnicate/i)
  assert.equal((await ask('point.get')).marking, false, 'a name that is not there marked')
  await sleep(500)

  await spoken('"highlight the error"', 'Okay, so highlight the error', save, {
    look: 'highlight',
    ...error,
    ...WHOLE_MARK
  })
  await spoken('"zoom in on this"', 'Okay, so zoom in on this', deploy, {
    look: 'zoom',
    zoom: 2,
    x: null,
    y: null,
    minSeconds: HOLD_MS / 1000 - 0.6,
    maxSeconds: HOLD_MS / 1000 + 1.2
  })

  await ask('point.set', { holdMs: LONG_HOLD_MS })
  expected.push(await hideMidMark(sessionId, { x: 0.5, y: 0.5 }))
  await sleep(700)

  const outputs = {}
  for (const [name, file] of Object.entries(await stopSession(session))) {
    const places = name === 'stream-vertical' ? expected.map(inVertical) : expected
    outputs[name] = await judgeFile(name, file, places, {
      directory,
      deployWidth: deploy.width,
      tail: name === 'clip',
      minMarks: name === 'clip' ? 2 : places.length
    })
  }
  return outputs
}

/** Decision D6: the separate Screen file stays clean of what Point draws. */
async function screenFileHasNoMark(directory, windowId) {
  log('9 the Screen file')
  await command('select-camera-device', { cameraId: FIXTURE_CAMERA_ID, settleMs: 500 })
  await waitFor(
    () => ask('preview.camera.status'),
    (status) => status?.state === 'live',
    'the fixture camera to run in the Preview',
    15_000
  )
  const session = await startSession({
    directory,
    sources: { windowId, cameraId: FIXTURE_CAMERA_ID, microphoneId: MICROPHONE_ID },
    layoutPreset: 'screen-camera',
    separateFiles: true
  })
  await waitFor(
    () => ask('point.get'),
    (status) => status.available,
    'the Point here key to work',
    20_000
  )
  await sleep(1500)
  await ask('point.set', { holdMs: HOLD_MS })
  const spot = { x: 0.3, y: 0.5 }
  await pointer(spot)
  await sleep(150)
  await ask('point.mark')
  await marking(true, 'the key to mark')
  await marking(false, 'the ring to fade')
  await sleep(500)
  const { recording } = await stopSession(session)
  const { screen } = takeSiblingPaths(recording)
  // The app exports the finished video first and the separate files after it.
  await waitFor(() => existsSync(screen), Boolean, 'the Screen file', 60_000)
  await sleep(1000)
  const ring = {
    name: 'Point here',
    look: 'circle',
    kind: 'circle',
    ...spot,
    ...WHOLE_MARK
  }
  return {
    combined: await judgeFile('combined', recording, [ring], { directory }),
    'screen-file': await judgeFile('screen-file', screen, [], { directory })
  }
}

/**
 * A long mark, then Hide screen: it goes at once, neither the key nor a
 * phrase brings one while hidden, and Show doesn't put it back.
 */
async function hideMidMark(sessionId, spot) {
  log('5 Hide screen mid-mark')
  await pointer(spot)
  await sleep(150)
  const from = Date.now()
  await ask('point.mark')
  await marking(true, 'the key to mark')
  await sleep(1500)
  await ask('screen.hide', { reason: 'you' })
  const seconds = (Date.now() - from) / 1000
  try {
    const hidden = await marking(false, 'Hide screen to end the mark')
    assert.equal(hidden.available, false, 'the key must be off while the screen is hidden')
    await assert.rejects(ask('point.mark'), /hidden/, 'the key marked a hidden screen')
    await say(sessionId, 'Okay, so look at this', { at: spot, then: spot })
    await sleep(300)
    assert.equal((await ask('point.get')).marking, false, 'a phrase marked a hidden screen')
  } finally {
    await ask('screen.show')
  }
  await sleep(1000)
  assert.equal((await ask('point.get')).marking, false, 'Show screen put the old mark back')
  return {
    name: 'Hide screen',
    look: 'circle',
    kind: 'circle',
    ...spot,
    minSeconds: 1.2,
    maxSeconds: seconds + 0.3
  }
}

// ------------------------------------------- pass: only Clips, no recording

/** A recording or a livestream sends the voice; the Clips buffer never does. */
async function clipsPass() {
  fake.state.realtimeAvailable = true
  await command('studio-capture-configure', {
    config: {
      sources: {
        // The window of the pass before is closed, its camera no longer needed.
        ...{ screenId: null, windowId: null, cameraId: null },
        testPattern: true,
        microphoneId: MICROPHONE_ID
      },
      layout: { layoutPreset: 'screen-only' }
    }
  })
  const { sessionId } = await waitFor(
    () => ask('replay.status'),
    (status) => status?.state === 'on' && status.replayOnly && status.sessionId,
    'Clips to run with nothing recording',
    60_000
  ).catch(async (error) => {
    // Only the app knows why it does not start them.
    const { clips, lastError } = await command('studio-state')
    throw new Error(`${error.message}; the app says ${JSON.stringify({ clips, lastError })}`)
  })
  assert.equal((await ask('point.get')).enabled, true, 'Point must be on')
  log('10 speech while only Clips runs')
  const sent = () => ({
    streams: fake.state.realtimeConnections,
    leases: fake.state.realtimeTokenRequests,
    frames: fake.state.audioAppends,
    pieces: fake.state.chunkRequests
  })
  // The recording before this pass may still be handing in its last sound.
  await sleep(4000)
  const before = sent()
  for (let times = 0; times < 4; times += 1) await inject(sessionId)
  await sleep(4000) // A piece is 3 s long.
  const status = await ask('replay.status')
  assert.ok(
    status.replayOnly && status.sessionId === sessionId,
    `Clips did not run through: ${JSON.stringify(status)}`
  )
  assert.deepEqual(sent(), before, 'the microphone went out while only Clips ran')
  const { hearing: said } = await ask('point.get')
  assert.equal(said.on, false, 'Point says it listens while only Clips runs')
  assert.notEqual(said.reasonCode, 'consent-required', 'cloud AI must be allowed for this pass')
  return { ok: true, checks: { spokenSeconds: (4 * SPEECH_FILE_MS) / 1000, hearing: said } }
}

// ---------------------------------------------------------------- sessions

async function startSession({
  directory,
  sources,
  layoutPreset = 'screen-only',
  separateFiles = false
}) {
  const layout = {
    layoutPreset,
    cameraTransformMode: 'preset',
    cameraTransform: null,
    cameraCorner: 'bottom-right',
    cameraSize: 'medium',
    cameraShape: 'rectangle',
    cameraCornerRadiusPct: 12,
    cameraAspect: 'source',
    cameraMargin: 32,
    cameraFit: 'fill',
    cameraMirror: false,
    cameraZoom: 100,
    cameraOffsetX: 0,
    cameraOffsetY: 0,
    sideBySideSplit: '70-30',
    sideBySideCameraSide: 'right'
  }
  // Linux has no vertical simulcast leg.
  const orientations = process.platform === 'linux' ? ['horizontal'] : ['horizontal', 'vertical']
  const targets = []
  const sinks = {}
  for (const orientation of orientations) {
    const port = await freeTcpPort(RTMP_PORT_BASE + targets.length * 20)
    const target = {
      id: `point-${orientation}`,
      platform: 'custom',
      label: `Point ${orientation}`,
      enabled: true,
      serverUrl: `rtmp://127.0.0.1:${port}/live`,
      streamKey: `point-${orientation}`,
      urlMode: 'server-and-key',
      streamKeyPresent: true,
      authMode: 'manual-rtmp',
      outputOrientation: orientation,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z'
    }
    const receiver = startReceiver(target, join(directory, `stream-${orientation}.flv`))
    receivers.push(receiver)
    sinks[`stream-${orientation}`] = receiver
    await waitForOwnedTcpListener({
      child: receiver.child,
      port,
      timeoutMs: 8000,
      diagnostics: () => receiver.log
    })
    targets.push(target)
  }
  const { capabilityId } = await command('authorize-smoke-resource', {
    path: directory,
    kind: 'output-directory'
  })
  const started = await request(ws, timeoutMs, 'session.start', {
    sources,
    layout,
    background: null,
    output: {
      recordEnabled: true,
      streamEnabled: true,
      outputDirectoryCapability: capabilityId,
      ...(separateFiles ? { separateSourceRecordings: { enabled: true, keepCombined: true } } : {}),
      video: VIDEO,
      rtmp: { preset: 'custom', serverUrl: targets[0].serverUrl, streamKey: targets[0].streamKey }
    },
    streaming: {
      enabled: true,
      mode: 'multi',
      targets,
      enabledTargetIds: targets.map((target) => target.id),
      defaultOutputPreset: 'custom',
      defaultBitrateKbps: VIDEO.bitrateKbps
    },
    ...(targets.length > 1
      ? {
          // The vertical stream takes a vertical scene, or the start is refused.
          simulcast: {
            layout: {
              ...layout,
              layoutPreset:
                layoutPreset === 'screen-camera'
                  ? 'vertical-camera-bottom'
                  : 'vertical-screen-only',
              verticalScreenFraming: 'fit'
            },
            video: VERTICAL_VIDEO
          }
        }
      : {}),
    replay: { seconds: 60 }
  })
  assert.ok(
    started.sessionId && ['recording', 'streaming'].includes(started.state),
    `the session did not start: ${JSON.stringify(started).slice(0, 400)}`
  )
  await waitFor(
    () => ask('replay.status'),
    (status) => status?.state === 'on' && status.sessionId === started.sessionId,
    'the Clips ring',
    20_000
  )
  return { started, sessionId: started.sessionId, sinks }
}

/** Saves the last 30 s as a Clip, stops, and names every finished file. */
async function stopSession({ started, sinks }) {
  const { saveId } = await ask('replay.save', { seconds: 30 })
  const saved = await waitFor(
    () =>
      events.find(
        ({ event, payload }) => /^replay\.save(d|Failed)$/.test(event) && payload?.saveId === saveId
      ),
    Boolean,
    'the Clip',
    60_000
  )
  assert.equal(saved.event, 'replay.saved', `the Clip failed: ${JSON.stringify(saved.payload)}`)
  const stopped = await request(ws, timeoutMs, 'session.stop')
  const recording = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 120_000 })
  for (const receiver of Object.values(sinks)) await receiver.finished(20_000)
  return {
    recording,
    ...Object.fromEntries(Object.entries(sinks).map(([name, { path }]) => [name, path])),
    clip: saved.payload.path
  }
}

// ----------------------------------------------------------- finished files

async function judgeFile(
  name,
  file,
  expected,
  { directory, deployWidth, boxes = true, ...options }
) {
  const highlights = expected.filter(({ look }) => look === 'highlight')
  // How near the file came to each Highlight, should one be missing.
  const nearest = highlights.map(() => ({ steps: 0, frame: 0 }))
  let index = -1
  const readings = await readFrames(file, (frame) => {
    index += 1
    for (const [spot, best] of nearest.entries()) {
      const steps = dimAround(frame, highlights[spot])?.steps ?? 0
      if (steps > best.steps) Object.assign(best, { steps, frame: index })
    }
    return readMark(frame, { highlights, deployWidth, boxes })
  })
  const judged = judgeMarks(marksFromFrames(readings, { fps: FPS }), expected, options)
  const evidence = []
  for (const [index, mark] of judged.marks.entries()) {
    const png = join(directory, `${name}-mark-${index + 1}.png`)
    await saveFramePng(file, mark.startsAt + mark.seconds / 2, png, { ffmpegPath })
    evidence.push(png)
  }
  log(
    `${name}: ${judged.marks.length} marks in ${readings.length} frames, ${judged.ok ? 'PASS' : 'FAIL'}`
  )
  for (const failure of judged.failures) log(`  ${failure}`)
  const found = judged.marks.filter(({ look }) => look === 'highlight').length
  if (!judged.ok && found < highlights.length) {
    for (const [spot, { steps, frame }] of nearest.entries()) {
      log(
        `  nearest to ${highlights[spot].name}: ${steps.toFixed(2)} of its edge, picture ${frame}`
      )
      const png = join(directory, `${name}-nearest-${spot + 1}.png`)
      await saveFramePng(file, frame / FPS, png, { ffmpegPath })
      evidence.push(png)
    }
  }
  return { ...judged, file, frames: readings.length, evidence }
}

/** Decodes every frame of a file, one at a time, and keeps `read`'s answers. */
async function readFrames(file, read) {
  const { width, height } = await probeVideoSize(file, { ffprobePath })
  const rgb = new Uint8Array(width * height * 3)
  const readings = []
  let filled = 0
  await new Promise((done, reject) => {
    const child = spawn(
      ffmpegPath,
      [
        ...['-v', 'error', '-nostdin', '-i', file, '-map', '0:v:0', '-vf', `fps=${FPS}`],
        ...['-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']
      ],
      { stdio: ['ignore', 'pipe', 'pipe'] }
    )
    let stderr = ''
    child.stderr.on('data', (text) => (stderr = (stderr + text).slice(-4000)))
    child.stdout.on('data', (chunk) => {
      for (let at = 0; at < chunk.length; ) {
        const take = Math.min(chunk.length - at, rgb.length - filled)
        rgb.set(chunk.subarray(at, at + take), filled)
        at += take
        filled += take
        if (filled === rgb.length) {
          readings.push(read({ width, height, rgb }))
          filled = 0
        }
      }
    })
    child.once('error', reject)
    child.once('close', (code) =>
      code === 0 ? done() : reject(new Error(`ffmpeg could not decode ${file}: ${stderr}`))
    )
  })
  return readings
}

// ----------------------------------------------------------------- helpers

async function waitFor(read, predicate, what, ms = 10_000) {
  const deadline = Date.now() + ms
  let value
  do {
    value = await read()
    if (predicate(value)) return value
    await sleep(20)
  } while (Date.now() < deadline)
  throw new Error(
    `timed out waiting for ${typeof what === 'function' ? what() : what}: ${JSON.stringify(value)}`
  )
}

async function freeTcpPort(base, span = 20) {
  for (let port = base; port < base + span; port += 1) {
    const free = await new Promise((done) => {
      const server = createServer()
      server.once('error', () => done(false))
      server.listen(port, '127.0.0.1', () => server.close(() => done(true)))
    })
    if (free) return port
  }
  throw new Error(`no free TCP port in ${base}..${base + span - 1} for the RTMP sink`)
}

function startReceiver(target, path) {
  const child = spawn(
    ffmpegPath,
    [
      ...['-y', '-hide_banner', '-loglevel', 'error', '-listen', '1'],
      ...['-i', `${target.serverUrl}/${target.streamKey}`, '-c', 'copy', '-f', 'flv', path]
    ],
    { stdio: ['ignore', 'ignore', 'pipe'] }
  )
  const receiver = { child, path, log: '', done: false }
  const ended = new Promise((done) => {
    child.once('exit', done)
    child.once('error', done)
  }).then(() => {
    receiver.done = true
  })
  receiver.finished = async (ms) => {
    await Promise.race([ended, sleep(ms)])
    if (!receiver.done) throw new Error(`the RTMP sink did not finish: ${receiver.log}`)
  }
  child.stderr.on('data', (text) => {
    receiver.log = (receiver.log + text).slice(-8000)
  })
  return receiver
}
