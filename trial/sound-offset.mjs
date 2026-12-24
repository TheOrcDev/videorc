// Trial, never merged: how long after its click does a take show a flash?
// node trial/sound-offset.mjs <camera|screen-still|screen-moving> [flash program]
// Each take is recorded and streamed at once to FFmpeg on this machine.
import { spawn, spawnSync } from 'node:child_process'
import { appendFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from '../scripts/lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from '../scripts/lib/final-recording-path.mjs'
import { flashLags, numberedFixtureCameraId, readClicks } from '../scripts/lib/multi-camera-smoke.mjs'
import { requestSmokeCommand } from '../scripts/lib/smoke-command-client.mjs'
import { connectBackend, request } from '../scripts/smoke-recording-session.mjs'

const [mode, flashProgram] = process.argv.slice(2)
const takes = Number(process.env.TRIAL_TAKES ?? 6)
const fps = 30
const timeoutMs = 90_000
const out = resolve(process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? 'trial-out', mode)
mkdirSync(out, { recursive: true })
const video = { preset: 'custom', width: 1280, height: 720, fps, bitrateKbps: 6000 }
const microphoneId = 'microphone:coreaudio:4294967295'
const results = []

let flash
if (mode !== 'camera') {
  flash = spawn(flashProgram, [mode === 'screen-moving' ? 'moving' : 'still'])
  flash.stdout.on('data', (text) => appendFileSync(join(out, 'flash.txt'), text))
}
const profile = mkdtempSync(join(tmpdir(), 'videorc-sound-trial-'))
const launch = await launchDevApp({
  env: {
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    VIDEORC_SMOKE_PREVIEW_MOTION: '1',
    VIDEORC_DISABLE_AUTO_SOURCE_PREVIEW: '1',
    VIDEORC_FIXTURE_CAMERAS: '4',
    VIDEORC_FIXTURE_CAMERA_DELAYS: '0,0',
    VIDEORC_CAPTION_CONTRACT_TEST: '1',
    VIDEORC_SMOKE_STATE_DIR: out,
    VIDEORC_SMOKE_OUTPUT_DIR: out,
    VIDEORC_USER_DATA_DIR: profile,
    VIDEORC_DATABASE_PATH: join(profile, 'videorc.sqlite3'),
    VIDEORC_SECRETS_PATH: join(profile, 'videorc-secrets.json')
  },
  timeoutMs,
  requiredMarkers: ['backend-ready', 'preview-motion-ready'],
  onLine: (line) => {
    if (/audio epoch established|ERROR|WARN/.test(line)) console.log(line.slice(0, 400))
  }
})
try {
  const ws = await connectBackend(launch.connections['backend-ready'], timeoutMs)
  const call = (method, params) => request(ws, timeoutMs, method, params)
  const command = (name, params = {}) =>
    requestSmokeCommand(launch.connections['preview-motion-ready'], name, params, { timeoutMs })
  const layout = {
    layoutPreset: mode === 'camera' ? 'camera-only' : 'screen-only',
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
  const sources = { screenId: null, windowId: null, cameraId: null, microphoneId, testPattern: false }
  if (mode === 'camera') {
    sources.cameraId = numberedFixtureCameraId(1)
    await call('preview.camera.start', {
      sources: { ...sources, microphoneId: null },
      layout,
      video,
      ffmpegPath: 'ffmpeg'
    })
  } else {
    const { devices } = await call('devices.list')
    const screen = devices.find((it) => it.kind === 'screen' && it.status === 'available')
    if (!screen) throw new Error('SKIP: no screen, the Screen Recording grant is missing')
    sources.screenId = screen.id
    await command('select-screen-device', { sourceId: screen.id, settleMs: 0 })
    await command('select-layout-preset', { preset: 'screen-only' })
    await sleep(3000)
  }
  await sleep(1500)
  for (let take = 1; take <= takes; take += 1) {
    const port = 19_350 + take
    const streamed = join(out, `${mode}-${take}-stream.flv`)
    const receiver = spawn(
      'ffmpeg',
      ['-y', '-hide_banner', '-loglevel', 'error', '-listen', '1'].concat(
        ['-i', `rtmp://127.0.0.1:${port}/live/smoke`, '-c', 'copy', '-f', 'flv', streamed]
      ),
      { stdio: ['ignore', 'ignore', 'inherit'] }
    )
    const received = new Promise((done) => receiver.once('exit', done))
    // Another point of the second for each start.
    await sleep(700 + take * 137)
    const { capabilityId } = await command('authorize-smoke-resource', {
      path: out,
      kind: 'output-directory'
    })
    const started = await call('session.start', {
      sources,
      layout,
      output: {
        recordEnabled: true,
        streamEnabled: true,
        outputDirectoryCapability: capabilityId,
        video,
        rtmp: { preset: 'custom', serverUrl: `rtmp://127.0.0.1:${port}/live`, streamKey: 'smoke' }
      }
    })
    await sleep(9000)
    const stopped = await call('session.stop')
    const recorded = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 60_000 })
    await Promise.race([received, sleep(15_000)])
    if (receiver.exitCode === null) receiver.kill('SIGKILL')
    for (const [output, path] of [
      ['recording', recorded],
      ['stream', streamed]
    ]) {
      const lags = lagsOf(path)
      results.push({ mode, take, output, lags })
      console.log('LAG', mode, take, output, 'median', middle(lags), 'ms, all', lags.join(' '))
    }
    await sleep(1500)
  }
} finally {
  await launch.stop()
  flash?.kill()
  writeFileSync(join(out, 'lags.json'), `${JSON.stringify(results, null, 2)}\n`)
}
for (const output of ['recording', 'stream']) {
  const all = results.filter((it) => it.output === output).map((it) => middle(it.lags))
  console.log('RESULT', mode, output, 'median per take', all.join(' '), '| of all', middle(all))
}
if (results.some((it) => it.lags.length < 5)) {
  console.log('FAIL a take shows fewer than 5 flashes')
  process.exitCode = 1
}

function decode(path, args) {
  const done = spawnSync('ffmpeg', ['-v', 'error', '-i', path, ...args, 'pipe:1'], {
    maxBuffer: 256 * 1024 * 1024
  })
  if (done.status !== 0) throw new Error(`ffmpeg could not read ${path}: ${done.stderr}`)
  return done.stdout
}

/** The camera's box that lights up, or the same place of the flashing screen. */
function lagsOf(path) {
  const box = 'crop=iw/25:ih/50:iw*0.48:ih*0.045,scale=1:1:flags=area,format=gray'
  const picture = decode(path, ['-vf', `fps=${fps}:start_time=0,${box}`, '-f', 'rawvideo'])
  const sound = decode(
    path,
    ['-map', '0:a:0', '-af', 'aresample=48000:async=1:first_pts=0', '-ac', '1', '-f', 'f32le']
  )
  const samples = new Float32Array(
    sound.buffer.slice(sound.byteOffset, sound.byteOffset + (sound.length & ~3))
  )
  const flashes = []
  for (let at = 1; at < picture.length; at += 1) {
    if (picture[at] > 150 && picture[at - 1] <= 150) flashes.push({ camera: 1, seconds: at / fps })
  }
  return flashLags(flashes, readClicks(samples, 48_000), [1])[1]
}

function middle(numbers) {
  const sorted = [...numbers].sort((a, b) => a - b)
  return sorted[Math.floor(sorted.length / 2)] ?? null
}
