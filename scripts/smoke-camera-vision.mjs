import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { devAppSpawnOptions, stopProcess } from './lib/app-launcher.mjs'
import { SMOKE_MODEL, smokeModelBytes, startFakeModelStorage } from './lib/fake-model-storage.mjs'
import { removeProfileDir } from './lib/profile-dir-removal.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

// Plan 278's gate. One mode so far:
//
//   --models   the model store (F3b). The real debug backend, an isolated
//              profile and a storage on this computer, never the real one:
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
if (!args.includes('--models') || (filesFlag >= 0 && !modelFilesDir)) {
  console.error('Usage: pnpm smoke:camera-vision -- --models [--model-files <dir>]')
  process.exit(2)
}

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 60_000)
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
} finally {
  try {
    await stop()
  } finally {
    await storage.close()
    await removeProfileDir(stateRoot, { label: 'camera-vision smoke' })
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

async function launch() {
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
        VIDEORC_SMOKE_STATE_DIR: stateRoot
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
