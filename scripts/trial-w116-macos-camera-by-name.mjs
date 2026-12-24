// Trial (W116), never merged: hosted macOS 15 proof for PR #3420.
// Proves on a hosted GitHub Actions macOS runner (no camera required, refuses
// to run on any other machine) using Videorc's published bundled FFmpeg 8.1.1:
//   Pass 1: Bundled FFmpeg 8.1.1 invoked directly with a nonexistent safe
//           camera name (`-i "Nonexistent Videorc Camera:none"` and
//           `-i "FaceTime HD Camera:none"`) fails with an error and never
//           opens `Capture screen 0` (even when `Capture screen 0` is index 0).
//   Pass 2: Real `videorc-backend` at 4K 60 fps (`record-4k60-experimental`)
//           with bundled FFmpeg 8.1.1 refuses `CameraOnly` when index 0 is
//           `Capture screen 0` without spawning FFmpeg, and omits it safely in
//           `ScreenCamera` (opening only the single screen input).
//   Pass 3: Real `videorc-backend` at 4K 60 fps refuses every odd/unsafe camera
//           name (`Captures`, `Capturescreen`, `Capture  screen 1`, `4K Camera`,
//           `USB 2:1 Camera`, ` Leading Space Cam`, `Default Cam`, `none`,
//           duplicate `USB Camera`, shared-prefix `FaceTime HD`) BEFORE FFmpeg
//           starts capture (zero FFmpeg capture spawn).
// Writes JSON numbers/results only (no video, no screenshots).

import { execFileSync, spawn, spawnSync } from 'node:child_process'
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { devAppSpawnOptions, stopProcess } from './lib/app-launcher.mjs'
import { siblingFfprobePath } from './lib/ffmpeg-sibling-paths.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

if (process.platform !== 'darwin' || process.env.GITHUB_ACTIONS !== 'true') {
  console.error(
    'Refusing to run trial-w116-macos-camera-by-name.mjs outside a hosted macOS GitHub Actions runner.'
  )
  process.exit(2)
}

const EXPECTED_CAMERA_NOT_FOUND_MSG =
  "Videorc can't find the camera you chose. Pick it again in Sources."
const EXPECTED_CAMERA_UNSAFE_MSG =
  "Videorc can't safely open the camera you chose with this recording setting because its name can't be matched uniquely by macOS capture. Choose 30 fps, or pick a different camera in Sources."

const SYNTHETIC_MICROPHONE_ID = 'microphone:coreaudio:4294967295'

const VIDEO_4K60 = Object.freeze({
  preset: 'record-4k60-experimental',
  width: 3840,
  height: 2160,
  fps: 60,
  bitrateKbps: 50000
})

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 90_000)
const reportPath =
  process.env.VIDEORC_TRIAL_REPORT_PATH ?? join(tmpdir(), 'w116-macos-camera-by-name-proof.json')
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? siblingFfprobePath(ffmpegPath)
const backendBinary = join(process.cwd(), 'target', 'debug', 'videorc-backend')

if (!ffmpegPath || !existsSync(ffmpegPath)) {
  throw new Error(`Missing bundled FFmpeg at VIDEORC_SMOKE_FFMPEG_PATH=${ffmpegPath ?? '<unset>'}`)
}
if (!existsSync(backendBinary)) {
  throw new Error(`Missing ${backendBinary}; run cargo build -p videorc-backend first.`)
}

const ffmpegVersionLine = execFileSync(ffmpegPath, ['-version'], { encoding: 'utf8' })
  .split(/\r?\n/)[0]
  .trim()

const report = {
  sha: process.env.GITHUB_SHA ?? null,
  platform: process.platform,
  ffmpegPath,
  ffmpegVersionLine,
  passes: {},
  ok: false
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

function waitForBackendReady(child, deadlineMs) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error('Backend did not print READY in time.')),
      deadlineMs
    )
    let stdout = ''
    let stderr = ''
    const finish = (callback, value) => {
      clearTimeout(timer)
      callback(value)
    }
    child.stdout.setEncoding('utf8')
    child.stderr.setEncoding('utf8')
    child.stdout.on('data', (chunk) => {
      stdout += chunk
      const line = stdout.split(/\r?\n/).find((candidate) => candidate.startsWith('READY '))
      if (!line) return
      try {
        finish(resolve, JSON.parse(line.slice('READY '.length)))
      } catch {
        finish(reject, new Error('Backend printed an invalid READY payload.'))
      }
    })
    child.stderr.on('data', (chunk) => {
      stderr = `${stderr}${chunk}`.slice(-8_000)
    })
    child.once('error', (error) => finish(reject, error))
    child.once('exit', (code, signal) =>
      finish(
        reject,
        new Error(
          `Backend exited before READY (code=${code}, signal=${signal}).${stderr ? `\n${stderr}` : ''}`
        )
      )
    )
  })
}

function startFfmpegProcessSampler(intervalMs = 50) {
  const observed = new Set()
  let samples = 0
  let stopped = false
  const tick = () => {
    if (stopped) return
    try {
      const out = execFileSync('ps', ['-axo', 'args='], { encoding: 'utf8' })
      samples += 1
      for (const rawLine of out.split(/\r?\n/)) {
        const line = rawLine.trim()
        if (!line) continue
        if (
          line.includes('ffmpeg') &&
          !line.includes('-list_devices') &&
          line.includes('-f avfoundation')
        ) {
          observed.add(line)
        }
      }
    } catch {
      // Ignore transient ps errors.
    }
  }
  tick()
  const timer = setInterval(tick, intervalMs)
  return {
    stop() {
      stopped = true
      clearInterval(timer)
      tick()
      return { samples, observed: [...observed] }
    }
  }
}

function runPass1BundledFfmpegMissingCamera() {
  const listRes = spawnSync(
    ffmpegPath,
    ['-hide_banner', '-f', 'avfoundation', '-list_devices', 'true', '-i', ''],
    { encoding: 'utf8', timeout: 15_000 }
  )
  const listText = `${listRes.stderr ?? ''}\n${listRes.stdout ?? ''}`
  const videoLines = []
  let inVideo = false
  for (const line of listText.split(/\r?\n/)) {
    if (line.includes('AVFoundation video devices')) {
      inVideo = true
      continue
    }
    if (line.includes('AVFoundation audio devices')) {
      inVideo = false
      continue
    }
    if (inVideo && line.includes('] [')) {
      videoLines.push(line.trim())
    }
  }

  const hasCaptureScreen0 = videoLines.some((line) => line.includes('Capture screen 0'))
  const captureScreen0AtIndex0 = videoLines.some((line) => line.includes('[0] Capture screen 0'))

  const missingNames = ['Nonexistent Videorc Camera', 'FaceTime HD Camera']
  const cases = []
  let allPassed = hasCaptureScreen0

  for (const cameraName of missingNames) {
    // Exact input flags emitted by `append_avfoundation_camera_input`, writing
    // video-only to null (no file, no screen input).
    const args = [
      '-hide_banner',
      '-nostdin',
      '-fflags',
      'nobuffer',
      '-flags',
      'low_delay',
      '-probesize',
      '32',
      '-analyzeduration',
      '0',
      '-thread_queue_size',
      '16',
      '-f',
      'avfoundation',
      '-pixel_format',
      'nv12',
      '-framerate',
      '30',
      '-i',
      `${cameraName}:none`,
      '-t',
      '1',
      '-an',
      '-f',
      'null',
      '-'
    ]
    const res = spawnSync(ffmpegPath, args, { encoding: 'utf8', timeout: 15_000 })
    const stderr = `${res.stderr ?? ''}`
    const openedAnyStream =
      /Stream #0:\d+:\s*Video/i.test(stderr) || /\bframe=\s*[1-9]/.test(stderr)
    const reportedNotFound =
      /Video device not found/i.test(stderr) || /Input\/output error|Invalid argument/i.test(stderr)
    const exitedNonZero = res.status !== 0 && res.status !== null && !res.error
    const passed = exitedNonZero && !openedAnyStream && reportedNotFound
    if (!passed) allPassed = false
    cases.push({
      cameraName,
      exitCode: res.status,
      signal: res.signal,
      error: res.error ? String(res.error) : null,
      openedAnyStream,
      reportedNotFound,
      stderrTail: stderr.trim().split(/\r?\n/).slice(-6),
      passed
    })
  }

  return {
    passed: allPassed,
    videoLines,
    hasCaptureScreen0,
    captureScreen0AtIndex0,
    cases
  }
}

async function withBackend(run) {
  const workDir = mkdtempSync(join(tmpdir(), 'videorc-w116-hosted-'))
  const appDataDir = join(workDir, 'app-data')
  const outputDir = join(workDir, 'out')
  mkdirSync(appDataDir, { recursive: true })
  mkdirSync(outputDir, { recursive: true })
  const secretsPath = join(appDataDir, 'videorc-secrets.json')
  writeFileSync(secretsPath, '{}\n', 'utf8')
  chmodSync(secretsPath, 0o600)

  const child = spawn(backendBinary, [], {
    ...devAppSpawnOptions({
      env: {
        ...process.env,
        VIDEORC_SMOKE_RUN: '1',
        VIDEORC_ENABLE_SMOKE_RPC: '1',
        VIDEORC_DISABLE_AUTO_PREVIEW: '1',
        VIDEORC_DISABLE_BACKEND_REAP: '1',
        VIDEORC_ENABLE_SYNTHETIC_MICROPHONE: '1',
        VIDEORC_APP_DATA_DIR: appDataDir,
        VIDEORC_DATABASE_PATH: join(appDataDir, 'videorc.sqlite3'),
        VIDEORC_SECRETS_PATH: secretsPath,
        VIDEORC_SMOKE_STATE_DIR: workDir,
        VIDEORC_BUNDLED_FFMPEG_PATH: ffmpegPath,
        ...(ffprobePath ? { VIDEORC_BUNDLED_FFPROBE_PATH: ffprobePath } : {})
      }
    }),
    stdio: ['ignore', 'pipe', 'pipe']
  })

  let ws = null
  try {
    const ready = await waitForBackendReady(child, timeoutMs)
    if (typeof ready.adminToken !== 'string' || ready.adminToken.length < 32) {
      throw new Error('Debug backend READY omitted its private smoke admin credential.')
    }
    ws = await connectBackend(
      { ...ready, token: ready.adminToken, adminToken: undefined },
      timeoutMs
    )
    return await run({ ws, workDir, outputDir })
  } finally {
    try {
      ws?.close()
    } catch {
      // Ignore close errors.
    }
    await stopProcess(child).catch(() => {})
    rmSync(workDir, { recursive: true, force: true })
  }
}

function make4k60Params({ layoutPreset, screenId, cameraId, outputDir, ffmpegBin }) {
  return {
    sources: {
      screenId: screenId ?? null,
      windowId: null,
      cameraId: cameraId ?? null,
      microphoneId: SYNTHETIC_MICROPHONE_ID,
      testPattern: false
    },
    layout: {
      layoutPreset,
      cameraTransformMode: 'preset',
      cameraTransform: null,
      cameraCorner: 'bottom-right',
      cameraSize: 'small',
      cameraShape: 'rounded',
      cameraMargin: 32,
      cameraFit: 'fill',
      cameraMirror: false,
      cameraZoom: 100,
      cameraOffsetX: 0,
      cameraOffsetY: 0,
      sideBySideSplit: '70-30',
      sideBySideCameraSide: 'right'
    },
    output: {
      recordEnabled: true,
      streamEnabled: false,
      outputDirectory: outputDir,
      ffmpegPath: ffmpegBin,
      video: VIDEO_4K60,
      rtmp: {
        preset: 'custom',
        serverUrl: '',
        streamKey: ''
      }
    }
  }
}

async function runPass2RealBackendBundledFfmpeg() {
  return await withBackend(async ({ ws, outputDir }) => {
    // Pass 2a: CameraOnly with camera:avfoundation:0 (where index 0 IS
    // `Capture screen 0` on the hosted Mac) MUST refuse before spawning FFmpeg.
    const samplerA = startFfmpegProcessSampler(25)
    let refusedMessage = null
    let unexpectedlyStarted = false
    try {
      await request(
        ws,
        timeoutMs,
        'session.start',
        make4k60Params({
          layoutPreset: 'camera-only',
          screenId: null,
          cameraId: 'camera:avfoundation:0',
          outputDir,
          ffmpegBin: ffmpegPath
        })
      )
      unexpectedlyStarted = true
      await request(ws, timeoutMs, 'session.stop', {}).catch(() => {})
    } catch (error) {
      refusedMessage = error instanceof Error ? error.message : String(error)
    }
    const sampledA = samplerA.stop()
    const pass2a = {
      unexpectedlyStarted,
      refusedMessage,
      expectedMessageMatch: refusedMessage?.includes(EXPECTED_CAMERA_NOT_FOUND_MSG) ?? false,
      observedAvfSpawns: sampledA.observed,
      passed:
        !unexpectedlyStarted &&
        (refusedMessage?.includes(EXPECTED_CAMERA_NOT_FOUND_MSG) ?? false) &&
        sampledA.observed.length === 0
    }

    // Pass 2b: ScreenCamera with real hosted display + camera:avfoundation:0
    // MUST omit the camera safely and open ONLY the single screen input.
    const devices = await request(ws, timeoutMs, 'devices.list', { ffmpegPath })
    const allDevices = devices?.devices ?? []
    const screen = allDevices.find(
      (d) =>
        typeof d?.id === 'string' &&
        d.id.startsWith('screen:screencapturekit:') &&
        d.status === 'available'
    )
    let pass2b
    if (!screen) {
      pass2b = {
        passed: false,
        error: 'No available ScreenCaptureKit display found on runner.',
        deviceIds: allDevices.map((d) => ({ id: d?.id, kind: d?.kind, status: d?.status }))
      }
    } else {
      const samplerB = startFfmpegProcessSampler(50)
      let startErr = null
      let stopErr = null
      let startedSessionId = null
      let cameraUnavailableEvents = []
      try {
        const started = await request(
          ws,
          timeoutMs,
          'session.start',
          make4k60Params({
            layoutPreset: 'screen-camera',
            screenId: screen.id,
            cameraId: 'camera:avfoundation:0',
            outputDir,
            ffmpegBin: ffmpegPath
          })
        )
        startedSessionId = started?.sessionId ?? null
        await sleep(1500)
        try {
          await request(ws, timeoutMs, 'session.stop', {})
        } catch (err) {
          stopErr = err instanceof Error ? err.message : String(err)
        }
        if (startedSessionId) {
          const health = await request(ws, 10_000, 'sessions.healthEvents.list', {
            sessionId: startedSessionId,
            limit: 60
          }).catch(() => null)
          cameraUnavailableEvents = (health?.events ?? [])
            .filter((ev) => ev?.code === 'camera-source-unavailable')
            .map((ev) => ev.message)
        }
      } catch (err) {
        startErr = err instanceof Error ? err.message : String(err)
      }
      const sampledB = samplerB.stop()
      const avfLines = sampledB.observed
      const maxAvfInputCount = avfLines.reduce((max, line) => {
        const matches = line.match(/-f avfoundation/g) ?? []
        return Math.max(max, matches.length)
      }, 0)
      pass2b = {
        screenId: screen.id,
        startedSessionId,
        startErr,
        stopErr,
        cameraUnavailableEvents,
        observedAvfLines: avfLines,
        maxAvfInputCount,
        passed: !startErr && !stopErr && avfLines.length > 0 && maxAvfInputCount === 1
      }
    }

    return {
      passed: pass2a.passed && pass2b.passed,
      pass2a,
      pass2b
    }
  })
}

async function runPass3OddAndUnsafeNamesRefusedBeforeSpawn() {
  return await withBackend(async ({ ws, workDir, outputDir }) => {
    const devicesFile = join(workDir, 'injected-avf-devices.txt')
    const captureSpawnMarker = join(workDir, 'ffmpeg-capture-spawned.txt')
    const wrapper = join(workDir, 'bundled-ffmpeg-wrapper.sh')
    writeFileSync(
      wrapper,
      `#!/bin/sh
is_list=0
is_avf=0
for arg in "$@"; do
  if [ "$arg" = "-list_devices" ]; then
    is_list=1
  fi
  if [ "$arg" = "avfoundation" ]; then
    is_avf=1
  fi
done
if [ "$is_list" = "1" ]; then
  cat "${devicesFile}" >&2
  exit 1
fi
if [ "$is_avf" = "1" ]; then
  printf '%s\\n' "$@" > "${captureSpawnMarker}"
fi
exec "${ffmpegPath}" "$@"
`,
      'utf8'
    )
    chmodSync(wrapper, 0o755)

    const oddCases = [
      {
        label: 'Captures (partial compact prefix of Capture screen)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] Captures
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: 'Capturescreen (no space)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] Capturescreen
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: 'Capture  screen 1 (two spaces)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] Capture  screen 1
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: '4K Camera (leading digit)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] 4K Camera
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: 'USB 2:1 Camera (colon)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] USB 2:1 Camera
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: ' Leading Space Cam (leading space)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0]  Leading Space Cam
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: 'Default Cam (reserved keyword)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] Default Cam
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: 'none (reserved keyword)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] none
[AVFoundation indev @ 0x1] [1] Capture screen 0
`
      },
      {
        label: 'USB Camera (duplicate camera name)',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] USB Camera
[AVFoundation indev @ 0x1] [1] USB Camera
[AVFoundation indev @ 0x1] [2] Capture screen 0
`
      },
      {
        label: 'FaceTime HD (shared prefix with FaceTime HD (Desk))',
        listing: `[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] FaceTime HD
[AVFoundation indev @ 0x1] [1] FaceTime HD (Desk)
[AVFoundation indev @ 0x1] [2] Capture screen 0
`
      }
    ]

    const results = []
    let allPassed = true

    for (const odd of oddCases) {
      writeFileSync(devicesFile, odd.listing, 'utf8')
      rmSync(captureSpawnMarker, { force: true })
      let refusedMessage = null
      let unexpectedlyStarted = false
      try {
        await request(
          ws,
          timeoutMs,
          'session.start',
          make4k60Params({
            layoutPreset: 'camera-only',
            screenId: null,
            cameraId: 'camera:avfoundation:0',
            outputDir,
            ffmpegBin: wrapper
          })
        )
        unexpectedlyStarted = true
        await request(ws, timeoutMs, 'session.stop', {}).catch(() => {})
      } catch (error) {
        refusedMessage = error instanceof Error ? error.message : String(error)
      }
      const ffmpegCaptureSpawned = existsSync(captureSpawnMarker)
      const spawnedArgs = ffmpegCaptureSpawned ? readFileSync(captureSpawnMarker, 'utf8') : null
      const messageMatched = refusedMessage?.includes(EXPECTED_CAMERA_UNSAFE_MSG) ?? false
      const passed = !unexpectedlyStarted && messageMatched && !ffmpegCaptureSpawned
      if (!passed) allPassed = false
      results.push({
        label: odd.label,
        unexpectedlyStarted,
        messageMatched,
        ffmpegCaptureSpawned,
        spawnedArgs,
        refusedMessage,
        passed
      })
    }

    return { passed: allPassed, cases: results }
  })
}

async function main() {
  try {
    report.passes.pass1_bundled_ffmpeg_missing_camera = runPass1BundledFfmpegMissingCamera()
  } catch (error) {
    report.passes.pass1_bundled_ffmpeg_missing_camera = {
      passed: false,
      error: error instanceof Error ? error.message : String(error)
    }
  }

  try {
    report.passes.pass2_real_backend_bundled_ffmpeg = await runPass2RealBackendBundledFfmpeg()
  } catch (error) {
    report.passes.pass2_real_backend_bundled_ffmpeg = {
      passed: false,
      error: error instanceof Error ? error.message : String(error)
    }
  }

  try {
    report.passes.pass3_odd_names_refused_before_spawn =
      await runPass3OddAndUnsafeNamesRefusedBeforeSpawn()
  } catch (error) {
    report.passes.pass3_odd_names_refused_before_spawn = {
      passed: false,
      error: error instanceof Error ? error.message : String(error)
    }
  }

  report.ok = Object.values(report.passes).every((pass) => pass && pass.passed === true)
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`, 'utf8')
  console.log(JSON.stringify(report, null, 2))
  if (!report.ok) {
    process.exit(1)
  }
}

main().catch((error) => {
  console.error(error)
  process.exit(1)
})
