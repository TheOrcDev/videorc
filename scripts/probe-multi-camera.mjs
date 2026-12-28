// `pnpm probe:multi-camera` (plan 279 M2a): what one to four cameras cost.
//
// Opens 1, 2, 3 and 4 cameras at once and writes down, per camera: the time to
// its first frame, the frames it delivers, the CPU it costs, how it failed,
// and which USB controller and speed it is on. With real cameras on Linux and
// Windows it also measures each MJPEG mode's rate on the bus, for M4's table.
//
// Each camera gets its own debug backend with its own data folder, so the
// numbers are the camera's, not the pool's, and the probe runs before the pool
// can hold a second camera.
//
// It opens the dev fixture camera only. Real cameras need the run's opt-in:
//   VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1 pnpm probe:multi-camera
//
//   --max <1..4>        how many cameras at most (default 4)
//   --cameras <id,id>   which real cameras, in order (default: the first ones)
//   --seconds <n>       how long each count is measured (default 6)
//   --size 1920x1080@30 the canvas the cameras open for
//   --out <file.json>   where the numbers go (default: the terminal only)
//
// macOS: name Desk View and its phone's main camera in --cameras to see
// whether they run beside each other.
import { execFile, spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { arch, cpus, release, tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { parseArgs, promisify } from 'node:util'

import { devAppSpawnOptions, stopProcess } from './lib/app-launcher.mjs'
import { cpuPercent } from './lib/linux-av-device-gates.mjs'
import {
  decodeCameraId,
  deliveredFps,
  linuxCameraTopology,
  linuxProcessRows,
  markdownReport,
  mjpegRate,
  parsePsCpuTimeMs,
  processTreePids,
  round,
  usbSpeedClass
} from './lib/multi-camera-probe.mjs'
import { createProcessTreeCpuSampler } from './lib/process-endurance.mjs'
import { removeProfileDir } from './lib/profile-dir-removal.mjs'
import {
  isFixtureDeviceId,
  noSmokeDeviceReason,
  realDevicesAllowed,
  realDevicesLaunchEnv
} from './lib/smoke-fixture-devices.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const run = promisify(execFile)
const repoRoot = resolve(import.meta.dirname, '..')
const { values: args } = parseArgs({
  options: {
    max: { type: 'string', default: '4' },
    cameras: { type: 'string' },
    seconds: { type: 'string', default: '6' },
    size: { type: 'string', default: '1920x1080@30' },
    out: { type: 'string' }
  }
})
const maxCameras = Number(args.max)
const measureMs = Number(args.seconds) * 1000
const size = /^(\d+)x(\d+)@(\d+)$/.exec(args.size)
if (!Number.isInteger(maxCameras) || maxCameras < 1 || maxCameras > 4)
  throw new Error('--max is 1 to 4.')
if (!(measureMs >= 1000)) throw new Error('--seconds is at least 1.')
if (!size) throw new Error('--size looks like 1920x1080@30.')
const [width, height, fps] = size.slice(1).map(Number)
const video = { preset: 'custom', width, height, fps, bitrateKbps: 8000 }
const layout = {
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
  sideBySideCameraSide: 'right'
}
const firstFrameTimeoutMs = 25_000
const rpcTimeoutMs = 20_000
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const backendBinary =
  process.env.VIDEORC_BACKEND_BINARY ??
  join(repoRoot, 'target', 'debug', `videorc-backend${process.platform === 'win32' ? '.exe' : ''}`)
if (!existsSync(backendBinary)) {
  throw new Error(`${backendBinary} is missing: build the debug backend first.`)
}

const stateRoot = mkdtempSync(join(tmpdir(), 'videorc-multi-camera-'))
const backends = []
try {
  for (let index = 0; index < maxCameras; index += 1) backends.push(await startBackend(index))
  const { devices } = await request(backends[0].ws, rpcTimeoutMs, 'devices.list', { ffmpegPath })
  const cameras = pickCameras(devices)
  const evidence = {
    generatedAt: new Date().toISOString(),
    host: { platform: process.platform, release: release(), arch: arch(), cpu: cpus()[0]?.model },
    cameras: cameras.map((camera) => camera.name),
    realCameras: cameras.some((camera) => !isFixtureDeviceId(camera.id)),
    canvas: args.size,
    measuredSeconds: measureMs / 1000,
    runs: [],
    mjpegRates: []
  }
  for (let count = 1; count <= cameras.length; count += 1) {
    evidence.runs.push(await measure(cameras.slice(0, count)))
  }
  for (const { ws } of backends) await request(ws, rpcTimeoutMs, 'preview.camera.stop', {})
  for (const camera of cameras) evidence.mjpegRates.push(...(await measureMjpegRates(camera)))

  console.log(markdownReport(evidence))
  if (args.out) {
    mkdirSync(dirname(resolve(args.out)), { recursive: true })
    writeFileSync(resolve(args.out), `${JSON.stringify(evidence, null, 2)}\n`)
    console.log(`Written to ${resolve(args.out)}`)
  }
  const failed = evidence.runs.flatMap((entry) => entry.cameras).filter((camera) => camera.failure)
  if (failed.length > 0 && !evidence.realCameras) {
    // A real camera that fails is a finding; a fixture camera never may.
    throw new Error(`${failed.length} fixture camera runs failed.`)
  }
} finally {
  for (const { child, ws } of backends) {
    ws?.close()
    await stopProcess(child).catch(() => {})
  }
  await removeProfileDir(stateRoot, { label: 'multi-camera probe' })
}

/** The fixture four times over, or (opted in) that many real cameras. */
function pickCameras(devices) {
  const available = devices.filter(
    (device) => device.kind === 'camera' && device.status === 'available'
  )
  if (realDevicesAllowed()) {
    const real = available.filter((device) => !isFixtureDeviceId(device.id))
    const wanted = args.cameras?.split(',').map((id) => id.trim())
    const picked = wanted
      ? wanted.map((id) => {
          const camera = real.find((device) => device.id === id)
          if (!camera) throw new Error(`--cameras: ${id} is not in the device list.`)
          return camera
        })
      : real
    if (picked.length === 0) throw new Error(noSmokeDeviceReason('camera'))
    return picked.slice(0, maxCameras)
  }
  if (args.cameras) {
    throw new Error('--cameras names real cameras: set VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1.')
  }
  const fixture = available.find((device) => isFixtureDeviceId(device.id))
  if (!fixture) throw new Error(noSmokeDeviceReason('camera'))
  return Array.from({ length: maxCameras }, (_, index) => ({
    id: fixture.id,
    name: `Fixture ${index + 1}`
  }))
}

async function measure(cameras) {
  const slots = cameras.map((camera, index) => ({ camera, backend: backends[index] }))
  // The count before left its cameras open: close them all, so every count
  // measures a start beside the others.
  for (const { ws } of backends) await request(ws, rpcTimeoutMs, 'preview.camera.stop', {})
  const idle = await sampleCpu(slots, 1500)
  const opened = await Promise.all(slots.map((slot) => openCamera(slot)))
  const before = await Promise.all(slots.map(({ backend }) => framesCaptured(backend)))
  const startedAt = performance.now()
  const busy = await sampleCpu(slots, measureMs)
  const after = await Promise.all(slots.map(({ backend }) => framesCaptured(backend)))
  const elapsedMs = performance.now() - startedAt
  const usb = await Promise.all(cameras.map(({ id }) => cameraTopology(id)))
  return {
    count: cameras.length,
    cameras: cameras.map((camera, index) => ({
      name: camera.name,
      firstFrameMs: opened[index].firstFrameMs,
      fps: opened[index].failure
        ? null
        : deliveredFps(before[index].frames, after[index].frames, elapsedMs),
      size: after[index].size,
      cpuPercent:
        busy[index] === null || idle[index] === null
          ? null
          : round(Math.max(0, busy[index] - idle[index])),
      usb: usb[index],
      failure: opened[index].failure ?? after[index].failure
    }))
  }
}

async function openCamera({ camera, backend }) {
  const startedAt = performance.now()
  const sources = { screenId: null, windowId: null, cameraId: camera.id, testPattern: false }
  await request(backend.ws, rpcTimeoutMs, 'preview.camera.start', {
    sources,
    layout,
    video,
    ffmpegPath
  })
  while (performance.now() - startedAt < firstFrameTimeoutMs) {
    const status = await request(backend.ws, rpcTimeoutMs, 'preview.camera.status', {})
    if (status.state === 'live' && status.framesCaptured > 0) {
      return { firstFrameMs: Math.round(performance.now() - startedAt) }
    }
    if (['failed', 'device-missing', 'permission-needed'].includes(status.state)) {
      return { failure: status.message ?? status.state }
    }
    await sleep(20)
  }
  return { failure: `no frame in ${firstFrameTimeoutMs / 1000} s` }
}

async function framesCaptured(backend) {
  const status = await request(backend.ws, rpcTimeoutMs, 'preview.camera.status', {})
  return {
    frames: status.framesCaptured,
    size: status.actualWidth ? `${status.actualWidth}x${status.actualHeight}` : null,
    failure: status.state === 'live' ? undefined : (status.message ?? status.state)
  }
}

/** Per backend with its children: % of one core over `durationMs`. */
async function sampleCpu(slots, durationMs) {
  if (process.platform === 'win32') {
    const samplers = slots.map(({ backend }) =>
      createProcessTreeCpuSampler({ rootPid: backend.child.pid })
    )
    await Promise.all(samplers.map((sample) => sample()))
    await sleep(durationMs)
    const results = await Promise.all(samplers.map((sample) => sample()))
    return results.map((roles) => round(Object.values(roles).reduce((sum, part) => sum + part, 0)))
  }
  const before = await cpuMilliseconds(slots)
  const startedAt = performance.now()
  await sleep(durationMs)
  const after = await cpuMilliseconds(slots)
  const elapsedMs = performance.now() - startedAt
  return slots.map((_, index) =>
    round(cpuPercent(before[index], after[index], elapsedMs, 1000) ?? Number.NaN)
  )
}

async function cpuMilliseconds(slots) {
  let rows
  if (process.platform === 'linux') {
    const { stdout } = await run('getconf', ['CLK_TCK'])
    const tick = 1000 / Number(stdout)
    rows = linuxProcessRows().map((row) => ({ ...row, cpuMs: row.ticks * tick }))
  } else {
    const { stdout } = await run('ps', ['-axo', 'pid=,ppid=,time='])
    rows = stdout
      .split('\n')
      .map((line) => line.trim().split(/\s+/))
      .filter((parts) => parts.length === 3)
      .map(([pid, ppid, time]) => ({
        pid: Number(pid),
        ppid: Number(ppid),
        cpuMs: parsePsCpuTimeMs(time) ?? 0
      }))
  }
  return slots.map(({ backend }) => {
    const pids = processTreePids(rows, backend.child.pid)
    return rows.reduce((sum, row) => (pids.has(row.pid) ? sum + row.cpuMs : sum), 0)
  })
}

async function cameraTopology(cameraId) {
  if (isFixtureDeviceId(cameraId)) return null
  try {
    if (process.platform === 'linux') return linuxCameraTopology(cameraId)
    const target = decodeCameraId(cameraId)?.target
    if (!target) return null
    if (process.platform === 'darwin') return await macosTopology(target)
    return await windowsTopology(target)
  } catch {
    return null
  }
}

/**
 * macOS builds a USB camera's unique id from its location: the location's
 * eight hex digits, then the vendor and product. The top byte is the
 * controller. A camera that is not on USB (built in, Continuity) has none.
 */
async function macosTopology(uniqueId) {
  const location = /^0x([0-9a-f]+)[0-9a-f]{8}$/i.exec(uniqueId)?.[1]
  if (!location) return null
  const locationId = Number.parseInt(location, 16)
  const { stdout } = await run('ioreg', ['-p', 'IOUSB', '-l', '-w', '0'], {
    maxBuffer: 64 * 1024 * 1024
  })
  const block = stdout
    .split(/\n(?=[\s|]*\+-o )/)
    .find((entry) => new RegExp(`"locationID" = ${locationId}\\b`).test(entry))
  const bitsPerSecond = Number(/"UsbLinkSpeed" = (\d+)/.exec(block ?? '')?.[1])
  const speedMbps = Number.isFinite(bitsPerSecond) ? bitsPerSecond / 1e6 : null
  return {
    controller: `0x${(locationId >>> 24).toString(16).padStart(2, '0')}`,
    speedMbps,
    speedClass: usbSpeedClass(speedMbps)
  }
}

/** Windows names the port chain; its speed needs M4's own reader. */
async function windowsTopology(name) {
  const script =
    '$d = Get-PnpDevice -PresentOnly -FriendlyName $env:VIDEORC_PROBE_CAMERA | Select-Object -First 1; ' +
    "(Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_LocationPaths').Data | Select-Object -First 1"
  const { stdout } = await run('powershell.exe', ['-NoProfile', '-Command', script], {
    env: { ...process.env, VIDEORC_PROBE_CAMERA: name }
  })
  const path = stdout.trim()
  if (!path.includes('#USB')) return null
  return { controller: path.split('#USB')[0], path, speedMbps: null, speedClass: 'unknown' }
}

/** Real cameras on Linux and Windows: what each MJPEG mode puts on the bus. */
async function measureMjpegRates(camera) {
  if (isFixtureDeviceId(camera.id) || process.platform === 'darwin') return []
  const target = decodeCameraId(camera.id)?.target
  if (!target) return []
  const seconds = 3
  const rates = []
  for (const [modeWidth, modeHeight, modeFps] of [
    [1920, 1080, 30],
    [1280, 720, 30],
    [640, 480, 30]
  ]) {
    const mode = { name: camera.name, width: modeWidth, height: modeHeight, fps: modeFps }
    const input =
      process.platform === 'linux'
        ? ['-f', 'v4l2', '-input_format', 'mjpeg']
        : ['-f', 'dshow', '-vcodec', 'mjpeg']
    const device = process.platform === 'linux' ? target : `video=${target}`
    try {
      const { stdout } = await run(
        ffmpegPath,
        ['-hide_banner', '-loglevel', 'error', '-progress', 'pipe:1', ...input].concat(
          ['-video_size', `${modeWidth}x${modeHeight}`, '-framerate', String(modeFps)],
          ['-i', device, '-t', String(seconds), '-c', 'copy', '-f', 'mjpeg', '-y'],
          [process.platform === 'win32' ? 'NUL' : '/dev/null']
        ),
        { timeout: 20_000 }
      )
      const last = (key) =>
        Number([...stdout.matchAll(new RegExp(`^${key}=(\\d+)`, 'gm'))].at(-1)?.[1])
      rates.push({
        ...mode,
        ...mjpegRate({
          bytes: last('total_size'),
          seconds: last('out_time_us') / 1e6,
          frames: last('frame')
        })
      })
    } catch (error) {
      rates.push({
        ...mode,
        failure: String(error.stderr || error.message)
          .trim()
          .split('\n')
          .at(-1)
      })
    }
  }
  return rates
}

async function startBackend(index) {
  const stateDir = join(stateRoot, `backend-${index}`)
  const appDataDir = join(stateDir, 'app-data')
  mkdirSync(appDataDir, { recursive: true })
  const child = spawn(
    backendBinary,
    [],
    devAppSpawnOptions({
      env: {
        ...process.env,
        ...realDevicesLaunchEnv(),
        VIDEORC_APP_DATA_DIR: appDataDir,
        VIDEORC_DATABASE_PATH: join(appDataDir, 'videorc.sqlite3'),
        VIDEORC_DISABLE_AUTO_PREVIEW: '1',
        VIDEORC_DISABLE_BACKEND_REAP: '1',
        VIDEORC_ENABLE_SMOKE_RPC: '1',
        VIDEORC_FIXTURE_CAMERA: join(repoRoot, 'scripts', 'fixtures', 'camera-background'),
        VIDEORC_SECRETS_PATH: join(appDataDir, 'videorc-secrets.json'),
        VIDEORC_SMOKE_RUN: '1',
        VIDEORC_SMOKE_STATE_DIR: stateDir
      }
    })
  )
  const backend = { child, ws: null }
  try {
    const ready = await waitForReady(child)
    backend.ws = await connectBackend(
      { ...ready, token: ready.adminToken ?? ready.token, adminToken: undefined },
      rpcTimeoutMs
    )
    return backend
  } catch (error) {
    await stopProcess(child).catch(() => {})
    throw error
  }
}

function waitForReady(child) {
  return new Promise((resolveReady, reject) => {
    let stdout = ''
    let stderr = ''
    const timer = setTimeout(
      () => reject(new Error(`The backend was not ready in time.\n${stderr}`)),
      30_000
    )
    child.stdout.setEncoding('utf8')
    child.stderr.setEncoding('utf8')
    child.stdout.on('data', (chunk) => {
      if (stdout === null) return
      stdout += chunk
      const line = stdout.split(/\r?\n/).find((entry) => entry.startsWith('READY '))
      if (!line || !stdout.includes('\n', stdout.indexOf(line))) return
      stdout = null
      clearTimeout(timer)
      resolveReady(JSON.parse(line.slice('READY '.length)))
    })
    child.stderr.on('data', (chunk) => {
      stderr = `${stderr}${chunk}`.slice(-4000)
    })
    child.once('exit', (code) => {
      clearTimeout(timer)
      reject(new Error(`The backend stopped before it was ready (code ${code}).\n${stderr}`))
    })
  })
}

function sleep(ms) {
  return new Promise((resolveSleep) => setTimeout(resolveSleep, ms))
}
