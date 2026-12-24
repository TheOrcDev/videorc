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
//
//   --layouts  (M5) one recording that starts in Dual split and goes to
//           Picture in picture and to a Freeform scene with three cameras.
//           Every frame shows each camera's colour in its own box, and
//           nothing else in between.
//
//   --iso   (M7, M12) two cameras, no screen, separate files on,
//           one cut. Combined shows the cut; each camera's own file shows that
//           camera from start to end, on air or not, and the Library names it.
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
  assessCutOutput,
  assessLayoutRuns,
  assessPoolRecording,
  assessReadyCameras,
  assessSameFrameCuts,
  frameReaderFilter,
  layoutRuns,
  numberedFixtureCameraId,
  pictureOffset,
  readFrames,
  scenePointFilter
} from './lib/multi-camera-smoke.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const STEPS = { pool: poolStep, cut: cutStep, layouts: layoutsStep, iso: isoStep }
const { values: flags } = parseArgs({
  options: Object.fromEntries(Object.keys(STEPS).map((name) => [name, { type: 'boolean' }]))
})
const steps = Object.keys(flags).length > 0 ? Object.keys(flags) : Object.keys(STEPS)

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 90_000)
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const outputDirectory = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-multi-camera-smoke-${Date.now()}`)
)
const userDataDir = mkdtempSync(join(tmpdir(), 'videorc-multi-camera-smoke-user-data-'))
const video = { preset: 'custom', width: 1280, height: 720, fps: 30, bitrateKbps: 6000 }
const cameraIds = [1, 2, 3, 4].map(numberedFixtureCameraId)
const evidence = { platform: process.platform, video, steps: {} }
mkdirSync(outputDirectory, { recursive: true })

let stopApp = async () => {}
try {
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
      VIDEORC_SECRETS_PATH: join(userDataDir, 'videorc-secrets.json')
    },
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: (line) => console.log(line)
  })
  stopApp = launch.stop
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
  for (const name of steps) {
    console.log(`[multi-camera] ${name}`)
    evidence.steps[name] = await STEPS[name](app)
    console.log(`[multi-camera] ${name} PASS ${JSON.stringify(evidence.steps[name])}`)
  }
} finally {
  writeFileSync(join(outputDirectory, 'evidence.json'), `${JSON.stringify(evidence, null, 2)}\n`)
  await stopApp()
}
console.log(`Multi-camera smoke PASS (${steps.join(', ')}). Evidence: ${outputDirectory}`)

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
  const pair = cameraIds.slice(0, 2)
  await readyCameras(app, pair)
  const streamed = join(outputDirectory, 'cut-stream.flv')
  const port = await freeTcpPort()
  const url = `rtmp://127.0.0.1:${port}/live`
  const receiver = startReceiver(`${url}/smoke`, streamed)
  try {
    const session = await startSession(app, pair[0], {
      streamEnabled: true,
      rtmp: { preset: 'custom', serverUrl: url, streamKey: 'smoke' }
    })
    await sleep(3000)
    const cutSeconds = []
    for (const cameraId of [pair[1], pair[0], pair[1]]) {
      const cut = await app.call('compositor.cameraCut', { cameraId })
      cutSeconds.push(performance.now() / 1000)
      assert.deepEqual([cut.cameraId, cut.changed], [cameraId, true])
      await sleep(2000)
    }
    const status = await app.call('cameras.status')
    assert.deepEqual(
      status.cameras.map((camera) => [camera.main, camera.onStream]),
      [
        [false, false],
        [true, true]
      ]
    )
    await assert.rejects(
      app.call('compositor.cameraCut', { cameraId: cameraIds[2] }),
      /camera-not-ready/
    )
    const recording = await stopSession(app, session)
    await receiver.finished(20_000)
    const options = { order: [1, 2, 1, 2], cutSeconds, fps: video.fps }
    const recorded = assessCutOutput(readVideo(recording), options)
    const sent = assessCutOutput(readVideo(streamed), options)
    const failures = [
      ...recorded.failures.map((failure) => `recording: ${failure}`),
      ...sent.failures.map((failure) => `stream: ${failure}`),
      ...assessSameFrameCuts(recorded.cuts, sent.cuts)
    ]
    assert.deepEqual(failures, [], failures.join('\n'))
    return { recording, streamed, cuts: recorded.cuts }
  } finally {
    receiver.stop()
  }
}

async function layoutsStep(app) {
  const [main, second, third] = cameraIds
  await readyCameras(app, [main, second, third])
  const session = await startSession(
    app,
    main,
    {},
    { cameras: [second], layoutPreset: 'dual-split' }
  )
  await sleep(3000)
  const inset = await showCameras(app, main, [second], { layoutPreset: 'camera-pip' })
  await sleep(3000)
  const box = (x) => ({ x, y: 0.55, width: 0.4, height: 0.4 })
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
  assert.deepEqual(failures, [], failures.join('\n'))
  return { recording, runs }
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

async function readyCameras(app, ids) {
  await app.call('cameras.ready.set', {
    cameras: ids.map((cameraId) => ({ cameraId })),
    video,
    ffmpegPath
  })
  const deadline = Date.now() + 20_000
  for (;;) {
    const status = await app.call('cameras.status')
    const running = status.cameras.filter((camera) => camera.state === 'running')
    if (running.length === ids.length) return status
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
  { cameras = [], layoutPreset = 'camera-only' } = {}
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
    sources: { ...sourcesFor(cameraId), cameras },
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
