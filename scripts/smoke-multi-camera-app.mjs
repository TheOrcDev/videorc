// `pnpm smoke:multi-camera` (plan 279): several cameras open at once, through
// the debug app with an isolated profile and the numbered fixture cameras.
//
//   --pool  (M2b) four cameras ready, camera 1 on air, one recording with a
//           scene without a camera in the middle. The recording shows only
//           camera 1's colour, camera 1's own frame counter ran on while it
//           was off air (it never restarted), and every camera kept running
//           at its rate.
//
//   --cut   (M3) two cameras, one session that records and streams to a local
//           receiver, three cuts. Both files show the cameras in order with
//           nothing in between, as far apart as the cuts were, and each cut
//           starts on the same camera frame in both. A cut to a camera that
//           is not ready is refused with its code.
//           Then (M11) the same with one camera and its close-up, which opens
//           nothing: the camera's own frame counter runs on through the cuts.
//
//   --layouts  (M5) one recording that starts in Dual split and goes to
//           Picture in picture and to a Freeform scene with three cameras.
//           Every frame shows each camera's colour in its own box, and
//           nothing else in between.
//           (M10) On Windows with a display it starts in Screen + Camera
//           instead, the start the D3D11 media path takes, and says which
//           path drew the layouts; no switch may change it. Add
//           VIDEORC_WINDOWS_REQUIRE_D3D11_MEDIA=1 to refuse any other path.
//
//   --iso   (M7, M12) two cameras, no screen, separate files on,
//           one cut. Combined shows the cut; each camera's own file shows that
//           camera from start to end, on air or not, and the Library names it.
//   --sync  (M8) two cameras that show the same clapping hands 40 and 160 ms
//           late, and the synthetic microphone clicking at the claps. The
//           Sync check finds both delays. A recording without them shows each
//           camera late; one with them shows every clap within one frame of
//           its click, on both sides of a cut.
//
// Without a flag it runs every step. Fixture cameras only: it never opens a
// real one, and nothing goes live.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { parseArgs } from 'node:util'

import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import {
  assessCameraFile,
  CLOSE,
  CLOSE_UP,
  assessCutOutput,
  assessFlashLags,
  assessLayoutRuns,
  assessOneCapture,
  assessPoolRecording,
  assessReadyCameras,
  assessSameFrameCuts,
  flashLags,
  flashReaderFilter,
  frameReaderFilter,
  framingReaderFilter,
  layoutRuns,
  numberedFixtureCameraId,
  pictureOffset,
  readClicks,
  readFlashes,
  readFrames,
  readFramings,
  scenePointFilter
} from './lib/multi-camera-smoke.mjs'
import { windowsMediaPathFrom } from './lib/record-latency-media-path.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const STEPS = { pool: poolStep, cut: cutStep, layouts: layoutsStep, iso: isoStep, sync: syncStep }
const { values: flags } = parseArgs({
  // pnpm hands its own `--` on.
  args: process.argv.slice(2).filter((arg) => arg !== '--'),
  options: Object.fromEntries(Object.keys(STEPS).map((name) => [name, { type: 'boolean' }]))
})
const steps = Object.keys(flags).length > 0 ? Object.keys(flags) : Object.keys(STEPS)

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 90_000)
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const outputDirectory = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-multi-camera-smoke-${Date.now()}`)
)
/** How late the sync step's cameras are, and its microphone. */
const LATE_MS = [40, 160]
const SYNTHETIC_MICROPHONE_ID = 'microphone:coreaudio:4294967295'
const video = { preset: 'custom', width: 1280, height: 720, fps: 30, bitrateKbps: 6000 }
const cameraIds = [1, 2, 3, 4].map(numberedFixtureCameraId)
const evidence = { platform: process.platform, video, steps: {} }
mkdirSync(outputDirectory, { recursive: true })

try {
  await runSteps(
    steps.filter((name) => name !== 'sync'),
    {}
  )
  // The hands would be in the other steps' pictures.
  await runSteps(
    steps.filter((name) => name === 'sync'),
    { VIDEORC_FIXTURE_CAMERA_DELAYS: LATE_MS.join(','), VIDEORC_CAPTION_CONTRACT_TEST: '1' }
  )
} finally {
  writeFileSync(join(outputDirectory, 'evidence.json'), `${JSON.stringify(evidence, null, 2)}\n`)
}
console.log(`Multi-camera smoke PASS (${steps.join(', ')}). Evidence: ${outputDirectory}`)

/** Runs `names` in one app with an isolated profile. */
async function runSteps(names, env) {
  if (names.length === 0) return
  const userDataDir = mkdtempSync(join(tmpdir(), 'videorc-multi-camera-smoke-user-data-'))
  const launch = await launchDevApp({
    env: {
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_PREVIEW_MOTION: '1',
      // The smoke owns the cameras: the Studio's own preview would move them.
      VIDEORC_DISABLE_AUTO_SOURCE_PREVIEW: '1',
      VIDEORC_FIXTURE_CAMERAS: '4',
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
      VIDEORC_USER_DATA_DIR: userDataDir,
      VIDEORC_DATABASE_PATH: join(userDataDir, 'videorc.sqlite3'),
      VIDEORC_SECRETS_PATH: join(userDataDir, 'videorc-secrets.json'),
      ...env
    },
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: (line) => console.log(line)
  })
  try {
    const ws = await connectBackend(launch.connections['backend-ready'], timeoutMs)
    const app = {
      ws,
      smoke: launch.connections['preview-motion-ready'],
      call: (method, params) => request(ws, timeoutMs, method, params)
    }
    const { devices } = await app.call('devices.list')
    for (const cameraId of cameraIds) {
      assert(
        devices.some((device) => device.id === cameraId && device.status === 'available'),
        `${cameraId} is not listed: this needs a debug build with VIDEORC_FIXTURE_CAMERAS`
      )
    }
    for (const name of names) {
      console.log(`[multi-camera] ${name}`)
      evidence.steps[name] = await STEPS[name](app)
      console.log(`[multi-camera] ${name} PASS ${JSON.stringify(evidence.steps[name])}`)
    }
  } finally {
    await launch.stop()
  }
}

async function poolStep(app) {
  const statuses = watchCameras(app.ws)
  await readyCameras(app, cameraIds)
  const session = await startSession(app, cameraIds[0])
  await sleep(4000)
  const awayAt = performance.now()
  await showScene(app, cameraIds[0], 'screen-only', true)
  await sleep(3000)
  await showScene(app, cameraIds[0], 'camera-only', false)
  const awaySeconds = (performance.now() - awayAt) / 1000
  await sleep(4000)
  statuses.push(await app.call('cameras.status'))
  const recording = await stopSession(app, session)
  const result = assessPoolRecording(readVideo(recording), {
    onAir: 1,
    fps: video.fps,
    awaySeconds
  })
  const failures = [
    ...result.failures,
    ...assessReadyCameras(statuses, { cameraIds, fps: video.fps })
  ]
  assert.deepEqual(failures, [], failures.join('\n'))
  return { recording, awaySeconds, gapFrames: result.gapFrames }
}

async function cutStep(app) {
  const [first, second, notReady] = cameraIds
  const cameras = await recordedCuts(app, 'cut', {
    ready: [first, second],
    cuts: [{ cameraId: second }, { cameraId: first }, { cameraId: second }],
    order: [1, 2, 1, 2],
    read: readVideo,
    async whileOn(status) {
      assert.deepEqual(
        status.cameras.map((camera) => [camera.main, camera.onStream]),
        [
          [false, false],
          [true, true]
        ]
      )
      await assert.rejects(
        app.call('compositor.cameraCut', { cameraId: notReady }),
        /camera-not-ready/
      )
    }
  })
  const close = { cameraId: first, closeUp: CLOSE_UP }
  const closeUp = await recordedCuts(app, 'close-up', {
    ready: [first],
    cuts: [close, { cameraId: first }, close],
    order: [1, CLOSE, 1, CLOSE],
    read: (path) => readFramings(decodeVideo(path, framingReaderFilter())),
    async whileOn(status) {
      assert.deepEqual(
        status.cameras.map((camera) => [camera.cameraId, camera.state, camera.onStream]),
        [[first, 'running', true]]
      )
    }
  })
  const failures = assessOneCapture(closeUp.cuts)
  assert.deepEqual(failures, [], failures.join('\n'))
  return { ...cameras, closeUp }
}

/** One session that records and streams, with `cuts` two seconds apart. */
async function recordedCuts(app, name, { ready, cuts, order, read, whileOn }) {
  await readyCameras(app, ready)
  const streamed = join(outputDirectory, `${name}-stream.flv`)
  const port = await freeTcpPort()
  const url = `rtmp://127.0.0.1:${port}/live`
  const receiver = startReceiver(`${url}/smoke`, streamed)
  try {
    const session = await startSession(app, ready[0], {
      streamEnabled: true,
      rtmp: { preset: 'custom', serverUrl: url, streamKey: 'smoke' }
    })
    await sleep(3000)
    const cutSeconds = []
    for (const params of cuts) {
      const cut = await app.call('compositor.cameraCut', params)
      cutSeconds.push(performance.now() / 1000)
      assert.deepEqual([cut.cameraId, cut.changed], [params.cameraId, true])
      await sleep(2000)
    }
    await whileOn(await app.call('cameras.status'))
    const recording = await stopSession(app, session)
    await receiver.finished(20_000)
    const options = { order, cutSeconds, fps: video.fps }
    const recorded = assessCutOutput(read(recording), options)
    const sent = assessCutOutput(read(streamed), options)
    const failures = [
      ...recorded.failures.map((failure) => `recording: ${failure}`),
      ...sent.failures.map((failure) => `stream: ${failure}`),
      ...assessSameFrameCuts(recorded.cuts, sent.cuts)
    ]
    assert.deepEqual(failures, [], `${name}: ${failures.join('\n')}`)
    return { recording, streamed, cuts: recorded.cuts }
  } finally {
    receiver.stop()
  }
}

async function layoutsStep(app) {
  const [main, second, third] = cameraIds
  await readyCameras(app, [main, second, third])
  const { devices } = await app.call('devices.list')
  const display = devices.find(
    (device) => device.id.startsWith('screen:dxgi:') && device.status === 'available'
  )
  const session = await startSession(
    app,
    main,
    {},
    display
      ? { screenId: display.id, layoutPreset: 'screen-camera' }
      : { cameras: [second], layoutPreset: 'dual-split' }
  )
  const mediaPaths = []
  const notePath = async () => {
    if (!display) return
    const { path } = windowsMediaPathFrom(await app.call('diagnostics.stats'))
    mediaPaths.push(path)
  }
  if (display) {
    await sleep(2000)
    await notePath()
    await showCameras(app, main, [second], { layoutPreset: 'dual-split' })
  }
  await sleep(3000)
  await notePath()
  const inset = await showCameras(app, main, [second], { layoutPreset: 'camera-pip' })
  await sleep(3000)
  const box = (x) => ({ x, y: 0.55, width: 0.4, height: 0.4 })
  await notePath()
  await showCameras(app, main, [second, third], {
    layoutPreset: 'dual-split',
    arrangementMode: 'freeform',
    sourceTransformOverrides: {
      'source:camera': { x: 0, y: 0, width: 1, height: 1 },
      [`source:camera:${second}`]: box(0.05),
      [`source:camera:${third}`]: box(0.55)
    }
  })
  await sleep(3000)
  await notePath()
  const recording = await stopSession(app, session)
  // The plain colour of an inset is above its middle; the fixtures' code
  // strip is just under it.
  const { transform } = inset.scene.sources[1]
  const insetPoint = [transform.x + transform.width / 2, transform.y + transform.height * 0.25, 2]
  const layouts = [
    {
      name: 'dual-split',
      points: [
        [0.25, 0.2, 1],
        [0.75, 0.2, 2],
        [0.25, 0.72, 1],
        [0.75, 0.72, 2]
      ]
    },
    { name: 'camera-pip', points: [[0.25, 0.2, 1], [0.75, 0.2, 1], [0.25, 0.72, 1], insetPoint] },
    {
      name: 'freeform',
      points: [
        [0.25, 0.2, 1],
        [0.75, 0.2, 1],
        [0.25, 0.72, 2],
        [0.75, 0.72, 3]
      ]
    }
  ]
  const runs = layoutRuns(decodeVideo(recording, scenePointFilter()), layouts)
  const failures = assessLayoutRuns(
    runs,
    layouts.map((layout) => layout.name)
  )
  if (new Set(mediaPaths).size > 1) {
    failures.push(`the media path changed with the layout: ${mediaPaths.join(', ')}`)
  }
  assert.deepEqual(failures, [], failures.join('\n'))
  return { recording, runs, ...(display ? { windowsMediaPath: mediaPaths[0] } : {}) }
}

async function isoStep(app) {
  if (!['darwin', 'win32', 'linux'].includes(process.platform)) {
    console.log(`[multi-camera] iso SKIP: no separate files on ${process.platform} yet`)
    return { skipped: true }
  }
  const pair = cameraIds.slice(0, 2)
  await readyCameras(app, pair)
  const session = await startSession(app, pair[0], {
    separateSourceRecordings: { enabled: true, keepCombined: true }
  })
  await sleep(3000)
  const cutAt = performance.now() / 1000
  await app.call('compositor.cameraCut', { cameraId: pair[1] })
  await sleep(3000)
  const recording = await stopSession(app, session)
  const files = await cameraFiles(app, session.sessionId, pair.length)
  const combined = assessCutOutput(readVideo(recording), {
    order: [1, 2],
    cutSeconds: [cutAt],
    fps: video.fps
  })
  const failures = combined.failures.map((failure) => `Combined: ${failure}`)
  const offsets = []
  for (const [index, file] of files.entries()) {
    const path = file.mp4Path ?? file.outputPath
    const wrong = assessCameraFile(readVideo(path), { camera: index + 1, fps: video.fps })
    failures.push(...wrong.map((failure) => `${file.sourceLabel}: ${failure}`))
    // Laid under Combined in an editor, the file shows the same moment.
    const offset = pictureOffset(readTicks(recording), readTicks(path), { camera: index + 1 })
    offsets.push(offset)
    if (offset === null || Math.abs(offset) > 2) {
      failures.push(`${file.sourceLabel}: it is ${offset} camera frames from Combined`)
    }
    const quality = await analyzeRecording(path, {
      ffmpegPath,
      ffprobePath,
      intendedFps: video.fps,
      microphoneAvailable: false
    })
    failures.push(...quality.verdict.failures.map((failure) => `${file.sourceLabel}: ${failure}`))
  }
  const names = files.map((file) => file.sourceLabel)
  if (new Set(names.filter(Boolean)).size !== pair.length) {
    failures.push(`the Library names the files ${JSON.stringify(names)}`)
  }
  assert.deepEqual(failures, [], failures.join('\n'))
  return { recording, offsets, files: files.map((file) => [file.sourceLabel, file.id]) }
}

/** The Library's Camera rows of a take, in the cameras' order, once saved. */
async function cameraFiles(app, takeId, count) {
  const deadline = Date.now() + 60_000
  for (;;) {
    const { items = [] } = await app.call('sessions.list', { limit: 50 })
    const files = items
      .filter((item) => item.takeId === takeId && item.recordingRole === 'camera')
      .toSorted((one, other) => one.id.localeCompare(other.id))
    const saved = files.filter((file) => existsSync(file.mp4Path ?? file.outputPath ?? ''))
    if (saved.length === count) return files
    if (Date.now() > deadline) {
      throw new Error(`the take has no ${count} camera files: ${JSON.stringify(files)}`)
    }
    await sleep(250)
  }
}

async function syncStep(app) {
  const pair = cameraIds.slice(0, 2)
  const sources = { microphoneId: SYNTHETIC_MICROPHONE_ID }
  await readyCameras(app, pair)

  // Nothing corrected: this also proves that the reading can tell.
  const before = await recordClaps(app, pair, sources)
  LATE_MS.forEach((late, index) => {
    const lags = before.lags[index + 1]
    const middle = [...lags].sort((a, b) => a - b)[Math.floor(lags.length / 2)]
    assert(
      Math.abs(middle - late) <= 1000 / video.fps + 20,
      `without delays camera ${index + 1} is ${middle} ms late, expected about ${late}`
    )
  })

  const checked = watchSyncCheck(app.ws)
  const started = await app.call('cameras.syncCheck.start', {
    microphoneId: SYNTHETIC_MICROPHONE_ID
  })
  assert.equal(started.phase, 'listening')
  const check = await checked.finished(30_000)
  assert.equal(check.phase, 'done', `the Sync check: ${JSON.stringify(check)}`)
  assert.deepEqual(
    check.cameras.map((camera) => camera.cameraId),
    pair
  )
  // A camera shows a clap in the frame after it, so up to a frame later.
  check.cameras.forEach(({ delayMs }, index) => {
    const off = delayMs - LATE_MS[index]
    assert(off >= -5 && off <= 1000 / video.fps + 5, `camera ${index + 1}: ${delayMs} ms`)
  })

  await readyCameras(
    app,
    pair,
    check.cameras.map(({ delayMs }) => ({ delayMs }))
  )
  const after = await recordClaps(app, pair, sources, async () => {
    await assert.rejects(
      app.call('cameras.syncCheck.start', { microphoneId: SYNTHETIC_MICROPHONE_ID }),
      /can't run while you're recording/
    )
  })
  const failures = assessFlashLags(after.lags, { fps: video.fps })
  assert.deepEqual(failures, [], failures.join('\n'))
  return { found: check.cameras.map((camera) => camera.delayMs), before, after }
}

/** Records the claps on one camera, cuts, and records them on the other. */
async function recordClaps(app, pair, sources, during = async () => {}) {
  const session = await startSession(app, pair[0], {}, { sources })
  await sleep(4000)
  await during()
  await app.call('compositor.cameraCut', { cameraId: pair[1] })
  await sleep(4000)
  const recording = await stopSession(app, session)
  const flashes = readFlashes(decodeVideo(recording, flashReaderFilter(video.fps)), video.fps)
  const clicks = readClicks(decodeSound(recording), 48_000)
  return { recording, lags: flashLags(flashes, clicks, [1, 2]) }
}

/** The status of the check that ends next. */
function watchSyncCheck(ws) {
  let settle
  const ended = new Promise((resolveEnd) => {
    settle = resolveEnd
  })
  ws.addEventListener('message', (message) => {
    const event = JSON.parse(message.data)
    if (event.event !== 'cameras.syncCheck.changed') return
    if (['done', 'failed'].includes(event.payload.phase)) settle(event.payload)
  })
  return {
    async finished(limitMs) {
      let timer
      const late = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('The Sync check never ended.')), limitMs)
      })
      return Promise.race([ended, late]).finally(() => clearTimeout(timer))
    }
  }
}

/** FFmpeg as the ingest: it takes one publisher on this machine only. */
function startReceiver(url, path) {
  const child = spawn(
    ffmpegPath,
    ['-y', '-hide_banner', '-loglevel', 'error', '-listen', '1', '-i', url].concat([
      '-c',
      'copy',
      '-f',
      'flv',
      path
    ]),
    { stdio: ['ignore', 'ignore', 'pipe'] }
  )
  let log = ''
  child.stderr.on('data', (chunk) => {
    log = `${log}${chunk}`.slice(-4000)
  })
  const exited = new Promise((resolveExit) => {
    child.once('exit', resolveExit)
    child.once('error', resolveExit)
  })
  return {
    async finished(limitMs) {
      let timer
      const late = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`The receiver did not finish: ${log}`)), limitMs)
      })
      await Promise.race([exited, late]).finally(() => clearTimeout(timer))
    },
    stop() {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
    }
  }
}

function freeTcpPort() {
  return new Promise((resolvePort, reject) => {
    const server = createServer()
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => resolvePort(port))
    })
  })
}

/** Every `cameras.status.changed` from now on. */
function watchCameras(ws) {
  const statuses = []
  ws.addEventListener('message', (message) => {
    const event = JSON.parse(message.data)
    if (event.event === 'cameras.status.changed') statuses.push(event.payload)
  })
  return statuses
}

async function readyCameras(app, ids, timings = []) {
  await app.call('cameras.ready.set', {
    cameras: ids.map((cameraId, index) => ({ cameraId, ...timings[index] })),
    video,
    ffmpegPath
  })
  const deadline = Date.now() + 20_000
  for (;;) {
    const status = await app.call('cameras.status')
    // The camera an earlier step left in the scene may be open as well.
    const running = status.cameras.filter((camera) => camera.state === 'running')
    if (ids.every((id) => running.some((camera) => camera.cameraId === id))) return status
    if (Date.now() > deadline) {
      throw new Error(`The cameras are not all running: ${JSON.stringify(status)}`)
    }
    await sleep(100)
  }
}

async function startSession(
  app,
  cameraId,
  output = {},
  { cameras = [], screenId = null, layoutPreset = 'camera-only', sources = {} } = {}
) {
  await app.call('preview.camera.start', {
    sources: sourcesFor(cameraId),
    layout: layoutFor('camera-only'),
    video,
    ffmpegPath
  })
  const recordings = await requestSmokeCommand(
    app.smoke,
    'authorize-smoke-resource',
    { path: outputDirectory, kind: 'output-directory' },
    { timeoutMs }
  )
  const started = await app.call('session.start', {
    sources: { ...sourcesFor(cameraId), cameras, screenId, ...sources },
    layout: layoutFor(layoutPreset),
    output: {
      recordEnabled: true,
      streamEnabled: false,
      outputDirectoryCapability: recordings.capabilityId,
      video,
      rtmp: { preset: 'custom', serverUrl: '', streamKey: '' },
      ...output
    }
  })
  assert.ok(
    ['recording', 'streaming'].includes(started.state),
    `session.start: ${started.state} ${started.message ?? ''}`
  )
  return started
}

async function stopSession(app, started) {
  const stopped = await app.call('session.stop')
  const recording = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 60_000 })
  const quality = await analyzeRecording(recording, {
    ffmpegPath,
    ffprobePath,
    intendedFps: video.fps,
    // The session records no microphone: its track is silent by design.
    microphoneAvailable: false
  })
  assert.ok(quality.verdict.pass, `the analyzer: ${quality.verdict.failures.join('; ')}`)
  return recording
}

function showScene(app, cameraId, layoutPreset, testPattern) {
  return app.call('scene.layout.apply_live', {
    sources: { ...sourcesFor(cameraId), testPattern },
    layout: layoutFor(layoutPreset),
    video
  })
}

function showCameras(app, cameraId, cameras, layout) {
  return app.call('scene.layout.apply_live', {
    sources: { ...sourcesFor(cameraId), cameras },
    layout: { ...layoutFor(layout.layoutPreset), ...layout },
    video
  })
}

function readVideo(path) {
  return readFrames(decodeVideo(path, frameReaderFilter()))
}

/** One frame per tick from the file's start, whatever its frames' times. */
function readTicks(path) {
  const ticks = `[0:v]fps=${video.fps}:start_time=0[ticks];`
  return readFrames(decodeVideo(path, ticks + frameReaderFilter().replace('[0:v]', '[ticks]')))
}

function decodeVideo(path, filter) {
  const decoded = spawnSync(
    ffmpegPath,
    ['-hide_banner', '-loglevel', 'error', '-i', path].concat(
      ['-filter_complex', filter, '-map', '[out]', '-fps_mode', 'passthrough'],
      ['-f', 'rawvideo', 'pipe:1']
    ),
    { maxBuffer: 256 * 1024 * 1024 }
  )
  assert.equal(decoded.status, 0, `ffmpeg could not read ${path}: ${decoded.stderr}`)
  return decoded.stdout
}

/** The recording's sound from time 0, one channel of float samples. */
function decodeSound(path) {
  const decoded = spawnSync(
    ffmpegPath,
    ['-hide_banner', '-loglevel', 'error', '-i', path, '-map', '0:a:0'].concat(
      ['-af', 'aresample=48000:async=1:first_pts=0', '-ac', '1'],
      ['-f', 'f32le', 'pipe:1']
    ),
    { maxBuffer: 256 * 1024 * 1024 }
  )
  assert.equal(decoded.status, 0, `ffmpeg could not read ${path}: ${decoded.stderr}`)
  const bytes = decoded.stdout
  return new Float32Array(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.length))
}

function sourcesFor(cameraId) {
  return { screenId: null, windowId: null, cameraId, microphoneId: null, testPattern: false }
}

function layoutFor(layoutPreset) {
  return {
    layoutPreset,
    cameraTransformMode: 'preset',
    cameraTransform: null,
    cameraCorner: 'bottom-right',
    cameraSize: 'medium',
    cameraShape: 'rectangle',
    cameraMargin: 32,
    cameraFit: 'fill',
    cameraMirror: false,
    cameraZoom: 100,
    cameraOffsetX: 0,
    cameraOffsetY: 0,
    sideBySideSplit: '70-30',
    sideBySideCameraSide: 'right'
  }
}

function sleep(ms) {
  return new Promise((resolveSleep) => setTimeout(resolveSleep, ms))
}
