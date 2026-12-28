import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { devAppSpawnOptions, stopProcess } from './lib/app-launcher.mjs'
import {
  READER_READ_MS,
  assessEffectRead,
  assessRawRead,
  readerFailuresOfAnswer
} from './lib/camera-reader-smoke.mjs'
import { SMOKE_MODEL, smokeModelBytes, startFakeModelStorage } from './lib/fake-model-storage.mjs'
import { numberedFixtureCameraId } from './lib/multi-camera-smoke.mjs'
import { removeProfileDir } from './lib/profile-dir-removal.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

// Plan 278's gate. The real debug backend with an isolated profile; each mode
// is one step:
//
//   --reader   the camera frame reader (F1). Two numbered fixture cameras,
//              read through the debug-only `test.cameraFrames.probe`:
//                the asked rate within 10 %, at 5, 10 and 30 Hz
//                the small grey copies at most 10 a second
//                with Strong blur on, processed frames (macOS; elsewhere the
//                effect has no engine yet, so the cover) and never a raw one,
//                while the grey copies keep coming
//                the cover alone while segmentation is stalled (macOS)
//                a camera that isn't on air reads at the same time
//                answers are counts and sizes, never a picture
//
//   --models   the model store (F3b), with a storage on this computer, never
//              the real one:
//                a download cut half way goes on where it stopped, to ready
//                a relaunch finds the model with no request
//                Remove deletes it
//                a tampered file ends in failed: checksum with nothing left
//                with the storage gone it ends in failed: offline
//                no status or event carries a path or an address
//
//   --model-files <dir>   with --models: also downloads every model of the
//              manifest this computer can use, from <dir>/<id>/<version>/.
//              Run it over the exact files before they are uploaded.

const args = process.argv.slice(2).filter((arg) => arg !== '--')
const filesFlag = args.indexOf('--model-files')
const modelFilesDir = filesFlag < 0 ? null : args[filesFlag + 1]
const steps = { '--reader': readerStep, '--models': modelsStep }
const wanted = Object.keys(steps).filter((flag) => args.includes(flag))
if (wanted.length === 0 || (filesFlag >= 0 && !(modelFilesDir && args.includes('--models')))) {
  console.error('Usage: pnpm smoke:camera-vision -- [--reader] [--models [--model-files <dir>]]')
  process.exit(2)
}

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 60_000)
const READER_VIDEO = { preset: 'custom', width: 1280, height: 720, fps: 30, bitrateKbps: 6000 }
const stateRoot = mkdtempSync(join(tmpdir(), 'videorc-camera-vision-'))
const appDataDir = join(stateRoot, 'app-data')
const modelsDir = join(appDataDir, 'models')
const backendBinary = join(
  process.env.CARGO_TARGET_DIR ?? join(process.cwd(), 'target'),
  'debug',
  process.platform === 'win32' ? 'videorc-backend.exe' : 'videorc-backend'
)
const smokePath = `${SMOKE_MODEL.id}/${SMOKE_MODEL.version}/${SMOKE_MODEL.file}`

mkdirSync(appDataDir, { recursive: true })
const manifestModels = modelFilesDir ? manifestModelsHere() : []
const storageFiles = { [smokePath]: smokeModelBytes() }
for (const model of manifestModels) {
  for (const { name } of model.files) {
    const key = `${model.id}/${model.version}/${name}`
    storageFiles[key] = readFileSync(join(modelFilesDir, key))
  }
}

/** Every status and event text, for the leak check. */
const seen = []
let storage = await startFakeModelStorage({ files: storageFiles })
let running

try {
  if (!existsSync(backendBinary)) {
    throw new Error(`${backendBinary} is missing; build the debug backend first.`)
  }
  for (const flag of wanted) {
    await steps[flag]()
    await stop()
  }
} finally {
  try {
    await stop()
  } finally {
    await storage.close()
    await removeProfileDir(stateRoot, { label: 'camera-vision smoke' })
  }
}

async function readerStep() {
  running = await launch({ VIDEORC_FIXTURE_CAMERAS: '2' })
  const [onAir, beside] = [1, 2].map(numberedFixtureCameraId)
  const failures = []
  const read = async (hz, cameraId = onAir) => {
    const answer = await request(running.socket, timeoutMs, 'test.cameraFrames.probe', {
      hz,
      cameraId,
      durationMs: READER_READ_MS
    })
    failures.push(...readerFailuresOfAnswer(answer))
    return answer
  }
  const check = (name, found) => failures.push(...found.map((failure) => `${name}: ${failure}`))
  const readyCameras = [onAir, beside].map((cameraId) => ({ cameraId }))
  await showCamera(onAir)
  await request(running.socket, timeoutMs, 'cameras.ready.set', {
    cameras: readyCameras,
    video: READER_VIDEO,
    ffmpegPath: 'ffmpeg'
  })
  await camerasRun(readyCameras.length)

  const rates = []
  for (const hz of [5, 10, 30]) {
    const answer = await read(hz)
    rates.push(answer.fps)
    check(`${hz} Hz`, assessRawRead(answer, { hz, video: READER_VIDEO }))
  }
  const [one, other] = await Promise.all([read(10), read(10, beside)])
  check('on air beside a second reader', assessRawRead(one, { hz: 10, video: READER_VIDEO }))
  check('ready, not on air', assessRawRead(other, { hz: 10, video: READER_VIDEO }))

  // Off macOS the effect stage has no engine: it shows the cover (plan 258).
  const effect = process.platform === 'darwin' ? 'processed' : 'cover'
  await showCamera(onAir, { mode: 'blur', blurPct: 70, edges: 'balanced' })
  if (effect === 'processed') {
    await readUntil(read, (answer) => answer.processed > 0)
  }
  check('Strong blur', assessEffectRead(await read(10), { stage: effect, hz: 10 }))
  if (effect === 'processed') {
    await stallSegmentation(true)
    await readUntil(read, (answer) => answer.processed === 0)
    check('stalled', assessEffectRead(await read(10), { stage: 'cover', hz: 10 }))
    await stallSegmentation(false)
    await readUntil(read, (answer) => answer.processed > 0)
  }
  await showCamera(onAir)
  await readUntil(read, (answer) => answer.raw === answer.frames)

  if (failures.length > 0) {
    throw new Error(`The camera reader:\n${failures.join('\n')}`)
  }
  console.log(
    `Camera vision smoke PASS (--reader): ${rates.map((fps) => fps.toFixed(1)).join(', ')} fps ` +
      `at 5, 10 and 30 Hz, two cameras at once, ${effect} with Strong blur` +
      `${effect === 'processed' ? ', the cover while stalled' : ' (no engine here)'}.`
  )
}

async function modelsStep() {
  running = await launch()

  expectStatus(await status(), 'missing')

  storage.cutNextAnswerAfter(1_000_000)
  const first = await ensure(SMOKE_MODEL.id)
  expectState(first, { state: 'ready' })
  const pcts = first.map(({ pct }) => pct).filter((pct) => pct !== undefined)
  if (pcts.some((pct, i) => i > 0 && pct < pcts[i - 1])) {
    throw new Error(`The progress went back: ${pcts.join(', ')}`)
  }
  const [start, resumed] = storage.requests
  const resumedFrom = Number(/^bytes=(\d+)-$/.exec(resumed?.range ?? '')?.[1])
  if (
    storage.requests.length !== 2 ||
    start.range !== null ||
    resumed.status !== 206 ||
    !(resumedFrom > 0 && resumedFrom <= 1_000_000)
  ) {
    throw new Error(`The cut download did not go on: ${JSON.stringify(storage.requests)}`)
  }
  expectFiles([smokePath])
  const hash = createHash('sha256')
    .update(readFileSync(join(modelsDir, smokePath)))
    .digest('hex')
  if (hash !== SMOKE_MODEL.sha256) {
    throw new Error(`The file on disk is not the model: ${hash}`)
  }

  await stop()
  running = await launch()
  expectStatus(await status(), 'ready')
  expectState(await ensure(SMOKE_MODEL.id), { state: 'ready' })
  if (storage.requests.length !== 2) {
    throw new Error('A relaunch asked the storage for a model it already had.')
  }

  await call('models.remove', { id: SMOKE_MODEL.id })
  expectStatus(await status(), 'missing')
  expectFiles([])

  storage.setTamper(true)
  expectState(await ensure(SMOKE_MODEL.id), { state: 'failed', reason: 'checksum' })
  expectFiles([])
  storage.setTamper(false)

  for (const { id, version, files } of manifestModels) {
    expectState(await ensure(id), { state: 'ready' })
    expectFiles(files.map(({ name }) => `${id}/${version}/${name}`))
    await call('models.remove', { id })
  }

  const { port } = storage
  await storage.close()
  expectState(await ensure(SMOKE_MODEL.id), { state: 'failed', reason: 'offline' })
  expectFiles([])
  storage = await startFakeModelStorage({ files: storageFiles, port })
  expectState(await ensure(SMOKE_MODEL.id), { state: 'ready' })

  const leak = seen.find(
    (text) => /https?:|127\.0\.0\.1|\.bin|\.onnx|\.part/.test(text) || text.includes(stateRoot)
  )
  if (leak) {
    throw new Error(`A model status carries a path or an address: ${leak}`)
  }

  const real = manifestModels.map(({ id, version }) => `${id} ${version}`)
  console.log(
    `Camera vision smoke PASS (--models): resumed at ${resumedFrom} bytes, relaunch, remove, ` +
      `tampered, offline and back, ${seen.length} statuses with no path or address` +
      `${real.length > 0 ? `; from ${modelFilesDir}: ${real.join(', ')}` : ''}.`
  )
}

/** Puts a fixture camera on air alone, with or without a background effect. */
function showCamera(cameraId, cameraBackground) {
  return request(running.socket, timeoutMs, 'preview.camera.start', {
    sources: { screenId: null, windowId: null, cameraId, microphoneId: null, testPattern: false },
    layout: {
      layoutPreset: 'camera-only',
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
      sideBySideCameraSide: 'right',
      ...(cameraBackground && { cameraBackground })
    },
    video: READER_VIDEO,
    ffmpegPath: 'ffmpeg'
  })
}

function stallSegmentation(stalled) {
  return request(running.socket, timeoutMs, 'test.cameraBackground.segmentationStall', { stalled })
}

async function camerasRun(count) {
  const deadline = Date.now() + timeoutMs
  for (;;) {
    const { cameras } = await request(running.socket, timeoutMs, 'cameras.status', {})
    if (cameras.filter(({ state }) => state === 'running').length === count) return
    if (Date.now() > deadline) {
      throw new Error(`The cameras are not all running: ${JSON.stringify(cameras)}`)
    }
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
}

async function readUntil(read, done) {
  const deadline = Date.now() + timeoutMs
  for (;;) {
    const answer = await read(30)
    if (answer.frames > 0 && done(answer)) return
    if (Date.now() > deadline) {
      throw new Error(`The camera never got there: ${JSON.stringify(answer)}`)
    }
  }
}

function manifestModelsHere() {
  const os = { darwin: 'macos', win32: 'windows' }[process.platform] ?? process.platform
  const path = join(process.cwd(), 'crates', 'videorc-backend', 'models', 'manifest.json')
  const models = JSON.parse(readFileSync(path, 'utf8')).models.filter(({ platforms }) =>
    platforms.includes(os)
  )
  if (models.length === 0) {
    throw new Error(`The manifest has no model for ${os}.`)
  }
  return models
}

async function launch(env = {}) {
  const child = spawn(
    backendBinary,
    [],
    devAppSpawnOptions({
      env: {
        ...process.env,
        VIDEORC_API_BASE_URL: 'http://127.0.0.1:9',
        VIDEORC_APP_DATA_DIR: appDataDir,
        VIDEORC_DATABASE_PATH: join(appDataDir, 'videorc.sqlite3'),
        VIDEORC_DISABLE_AUTO_PREVIEW: '1',
        VIDEORC_DISABLE_BACKEND_REAP: '1',
        VIDEORC_ENABLE_SMOKE_RPC: '1',
        VIDEORC_MODELS_BASE_URL: storage.origin,
        VIDEORC_SECRETS_PATH: join(appDataDir, 'videorc-secrets.json'),
        VIDEORC_SMOKE_RUN: '1',
        VIDEORC_SMOKE_STATE_DIR: stateRoot,
        ...env
      }
    })
  )
  // Set before the wait, so a backend that never gets ready is stopped too.
  running = { child, socket: null, events: [] }
  const ready = await waitForBackendReady(child)
  const socket = await connectBackend({ ...ready, token: ready.adminToken }, timeoutMs)
  const events = running.events
  socket.addEventListener('message', ({ data }) => {
    const message = JSON.parse(data)
    if (message.event === 'models.changed') {
      seen.push(JSON.stringify(message.payload))
      events.push(message.payload)
    }
  })
  return { child, socket, events }
}

async function stop() {
  const stopping = running
  running = undefined
  stopping?.socket?.close()
  if (stopping) {
    await stopProcess(stopping.child)
  }
}

function waitForBackendReady(child) {
  return new Promise((resolve, reject) => {
    let stdout = ''
    let stderr = ''
    const fail = (why) => {
      clearTimeout(timer)
      reject(new Error(`${why}${stderr ? `\n${stderr}` : ''}`))
    }
    const timer = setTimeout(() => fail('The backend was not ready in time.'), timeoutMs)
    child.stdout.setEncoding('utf8')
    child.stderr.setEncoding('utf8')
    child.stdout.on('data', (chunk) => {
      stdout += chunk
      const line = /^READY (.*)\r?\n/m.exec(stdout)
      if (line) {
        clearTimeout(timer)
        resolve(JSON.parse(line[1]))
      }
    })
    child.stderr.on('data', (chunk) => {
      stderr = `${stderr}${chunk}`.slice(-8_000)
    })
    child.once('error', (error) => fail(error.message))
    child.once('exit', (code, signal) =>
      fail(`The backend exited before it was ready (code ${code}, signal ${signal}).`)
    )
  })
}

async function call(method, params) {
  const state = await request(running.socket, timeoutMs, method, params)
  seen.push(JSON.stringify(state))
  return state
}

function status() {
  return call('models.status', {})
}

function rowOf(state, id) {
  const row = state.models.find((model) => model.id === id)
  if (!row) {
    throw new Error(`${id} is not in the list: ${JSON.stringify(state)}`)
  }
  return row.status
}

function expectStatus(state, wanted) {
  const got = rowOf(state, SMOKE_MODEL.id)
  if (got.state !== wanted) {
    throw new Error(`Expected ${wanted}, got ${JSON.stringify(got)}`)
  }
}

/** Asks for `id` and answers each status until the download has ended. */
async function ensure(id) {
  const { events } = running
  events.length = 0
  await call('models.ensure', { id })
  const deadline = Date.now() + timeoutMs
  for (;;) {
    const statuses = events.map((state) => rowOf(state, id))
    if (statuses.length > 0 && statuses.at(-1).state !== 'downloading') {
      return statuses
    }
    if (Date.now() > deadline) {
      throw new Error(`${id} did not end in time: ${JSON.stringify(statuses.at(-1) ?? null)}`)
    }
    await new Promise((resolve) => setTimeout(resolve, 20))
  }
}

function expectState(statuses, wanted) {
  const last = statuses.at(-1)
  if (last.state !== wanted.state || last.reason !== wanted.reason) {
    throw new Error(`Expected ${JSON.stringify(wanted)}, got ${JSON.stringify(last)}`)
  }
}

function expectFiles(wanted) {
  const got = existsSync(modelsDir)
    ? readdirSync(modelsDir, { recursive: true, withFileTypes: true })
        .filter((entry) => entry.isFile())
        .map((entry) => join(entry.parentPath, entry.name).slice(modelsDir.length + 1))
        .map((path) => path.replaceAll('\\', '/'))
    : []
  if (JSON.stringify(got.sort()) !== JSON.stringify([...wanted].sort())) {
    throw new Error(`Expected the files ${JSON.stringify(wanted)}, found ${JSON.stringify(got)}`)
  }
}
