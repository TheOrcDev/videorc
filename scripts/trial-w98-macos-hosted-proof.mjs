// Trial (W98), never merged: hosted macOS 15 proof for PR #3392.
// Drives the real debug `videorc-backend` binary + real `ffmpeg` on a hosted
// GitHub Actions macOS runner (refuses to run anywhere else) and writes JSON
// numbers only (no video, no screenshots).

import { execFileSync, spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { devAppSpawnOptions, stopProcess } from './lib/app-launcher.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { awaitPublishedRecordingMp4 } from './lib/recording-smoke-guards.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

if (process.platform !== 'darwin' || process.env.GITHUB_ACTIONS !== 'true') {
  console.error(
    'Refusing to run trial-w98-macos-hosted-proof.mjs outside a hosted macOS GitHub Actions runner.'
  )
  process.exit(2)
}

const EXPECTED_MISSING_SCREEN_MSG =
  "Videorc can't find the screen you chose. Pick it again in Sources."
const EXPECTED_WINDOW_LEGACY_MSG =
  "Window capture can't run with this recording setting. Choose a screen, or choose 30 fps."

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
  process.env.VIDEORC_TRIAL_REPORT_PATH ?? join(tmpdir(), 'w98-macos-hosted-proof.json')
const ffmpegPath =
  process.env.VIDEORC_SMOKE_FFMPEG_PATH ||
  execFileSync('which', ['ffmpeg'], { encoding: 'utf8' }).trim()
const ffprobePath =
  process.env.VIDEORC_SMOKE_FFPROBE_PATH ||
  execFileSync('which', ['ffprobe'], { encoding: 'utf8' }).trim()
const backendBinary = join(process.cwd(), 'target', 'debug', 'videorc-backend')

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
  virtualSecondDisplay: { attempted: false, supported: false },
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
          !line.includes('signalstats')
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
      return { samples, commands: [...observed] }
    }
  }
}

function listCaptureScreensFromFfmpeg() {
  let stderr = ''
  try {
    execFileSync(ffmpegPath, ['-f', 'avfoundation', '-list_devices', 'true', '-i', ''], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe']
    })
  } catch (error) {
    stderr = String(error?.stderr ?? '')
  }
  let inVideo = false
  const screens = []
  for (const line of stderr.split(/\r?\n/)) {
    if (line.includes('AVFoundation video devices:')) {
      inVideo = true
      continue
    }
    if (line.includes('AVFoundation audio devices:')) {
      inVideo = false
      continue
    }
    if (!inVideo) continue
    const match = line.match(/\[(\d+)\]\s+Capture screen (\d+)\s*$/)
    if (match) {
      screens.push({ avfoundationIndex: Number(match[1]), screenNumber: Number(match[2]) })
    }
  }
  return screens
}

function probeVideoFile(filePath) {
  const raw = execFileSync(
    ffprobePath,
    [
      '-v',
      'error',
      '-select_streams',
      'v:0',
      '-show_entries',
      'stream=width,height,codec_name,nb_frames,r_frame_rate:format=duration,size',
      '-of',
      'json',
      filePath
    ],
    { encoding: 'utf8' }
  )
  return JSON.parse(raw)
}

function measureSignalStats(filePath) {
  const stdout = execFileSync(
    ffmpegPath,
    [
      '-v',
      'error',
      '-i',
      filePath,
      '-vf',
      'signalstats,metadata=print:file=-',
      '-frames:v',
      '60',
      '-f',
      'null',
      '-'
    ],
    { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 }
  )
  let frames = 0
  let yMinLowest = Infinity
  let yMaxHighest = -Infinity
  let satMaxHighest = -Infinity
  for (const line of stdout.split(/\r?\n/)) {
    if (line.startsWith('frame:')) {
      frames += 1
    } else if (line.startsWith('lavfi.signalstats.YMIN=')) {
      const value = Number(line.split('=')[1])
      if (Number.isFinite(value)) yMinLowest = Math.min(yMinLowest, value)
    } else if (line.startsWith('lavfi.signalstats.YMAX=')) {
      const value = Number(line.split('=')[1])
      if (Number.isFinite(value)) yMaxHighest = Math.max(yMaxHighest, value)
    } else if (line.startsWith('lavfi.signalstats.SATMAX=')) {
      const value = Number(line.split('=')[1])
      if (Number.isFinite(value)) satMaxHighest = Math.max(satMaxHighest, value)
    }
  }
  return { frames, yMinLowest, yMaxHighest, satMaxHighest }
}

function buildSessionParams({
  screenId = null,
  windowId = null,
  microphoneId = null,
  video = VIDEO_4K60
}) {
  return {
    sources: {
      screenId,
      windowId,
      cameraId: null,
      microphoneId,
      testPattern: false
    },
    layout: {
      layoutPreset: 'screen-only',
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
    },
    output: {
      recordEnabled: true,
      streamEnabled: false,
      ffmpegPath,
      video,
      rtmp: {
        preset: 'custom',
        serverUrl: '',
        streamKey: ''
      }
    }
  }
}

async function withBackend(extraEnv, fn) {
  const root = mkdtempSync(join(tmpdir(), 'videorc-w98-proof-'))
  const appDataDir = join(root, 'app-data')
  const recordingsDir = join(root, 'recordings')
  mkdirSync(appDataDir, { recursive: true })
  mkdirSync(recordingsDir, { recursive: true })

  let child
  let ws
  try {
    child = spawn(backendBinary, [], {
      ...devAppSpawnOptions({
        env: {
          ...process.env,
          VIDEORC_DISABLE_AUTO_PREVIEW: '1',
          VIDEORC_DISABLE_BACKEND_REAP: '1',
          VIDEORC_CAPTION_CONTRACT_TEST: '1',
          VIDEORC_BUNDLED_FFMPEG_PATH: ffmpegPath,
          VIDEORC_BUNDLED_FFPROBE_PATH: ffprobePath,
          VIDEORC_FFMPEG_PATH: ffmpegPath,
          VIDEORC_SMOKE_FFMPEG_PATH: ffmpegPath,
          VIDEORC_APP_DATA_DIR: appDataDir,
          VIDEORC_DATABASE_PATH: join(appDataDir, 'videorc.sqlite3'),
          VIDEORC_SECRETS_PATH: join(appDataDir, 'videorc-secrets.json'),
          VIDEORC_RECORDINGS_DIR: recordingsDir,
          ...extraEnv
        }
      }),
      stdio: ['ignore', 'pipe', 'pipe']
    })
    const ready = await waitForBackendReady(child, timeoutMs)
    ws = await connectBackend(ready, timeoutMs)
    return await fn({ ws, recordingsDir, root })
  } finally {
    try {
      if (ws) {
        await request(ws, 5_000, 'session.stop', {}).catch(() => {})
        ws.close()
      }
    } finally {
      if (child) {
        await stopProcess(child).catch(() => {})
      }
      rmSync(root, { recursive: true, force: true })
    }
  }
}

function listRecordings(dir) {
  return readdirSync(dir)
    .filter((name) => name.endsWith('.mkv') || name.endsWith('.mp4'))
    .map((name) => join(dir, name))
}

function hasAvfoundationVideoInput(commands) {
  return commands.some(
    (cmd) => cmd.includes('-f avfoundation') && /\s-i\s+\d+:none(?:\s|$)/.test(cmd)
  )
}

// Best-effort helper using macOS CoreGraphics CGVirtualDisplay (private ObjC API)
// to test a real 2-display setup and unplug on a hosted macOS runner. Never blocks
// the run if the runner's VM graphics driver does not support CGVirtualDisplay.
function tryStartVirtualDisplay(workDir) {
  const sourcePath = join(workDir, 'virtual-display.m')
  const binPath = join(workDir, 'virtual-display')
  const objcSource = `
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <objc/runtime.h>
#import <objc/message.h>

int main(void) {
  @autoreleasepool {
    Class descCls = NSClassFromString(@"CGVirtualDisplayDescriptor");
    Class modeCls = NSClassFromString(@"CGVirtualDisplayMode");
    Class settingsCls = NSClassFromString(@"CGVirtualDisplaySettings");
    Class dispCls = NSClassFromString(@"CGVirtualDisplay");
    if (!descCls || !modeCls || !settingsCls || !dispCls) {
      fprintf(stderr, "UNAVAILABLE: CGVirtualDisplay classes missing\\n");
      return 2;
    }
    id desc = [[descCls alloc] init];
    [desc setValue:@"W98 Virtual Display" forKey:@"name"];
    [desc setValue:@(1280) forKey:@"maxPixelsWide"];
    [desc setValue:@(720) forKey:@"maxPixelsHigh"];
    [desc setValue:@(0x1234) forKey:@"vendorID"];
    [desc setValue:@(0x5678) forKey:@"productID"];
    [desc setValue:@(0x0098) forKey:@"serialNum"];
    [desc setValue:[NSValue valueWithSize:NSMakeSize(300, 170)] forKey:@"sizeInMillimeters"];
    [desc setValue:dispatch_get_main_queue() forKey:@"queue"];

    id disp = ((id (*)(id, SEL, id))objc_msgSend)([dispCls alloc], sel_registerName("initWithDescriptor:"), desc);
    if (!disp) {
      fprintf(stderr, "UNAVAILABLE: initWithDescriptor returned nil\\n");
      return 3;
    }
    id mode = ((id (*)(id, SEL, unsigned int, unsigned int, double))objc_msgSend)(
      [modeCls alloc], sel_registerName("initWithWidth:height:refreshRate:"), 1280, 720, 60.0
    );
    id settings = [[settingsCls alloc] init];
    [settings setValue:@(0) forKey:@"hiDPI"];
    [settings setValue:@[mode] forKey:@"modes"];
    BOOL applied = ((BOOL (*)(id, SEL, id))objc_msgSend)(disp, sel_registerName("applySettings:"), settings);
    if (!applied) {
      fprintf(stderr, "UNAVAILABLE: applySettings returned NO\\n");
      return 4;
    }
    unsigned int displayId = ((unsigned int (*)(id, SEL))objc_msgSend)(disp, sel_registerName("displayID"));
    printf("VIRTUAL_DISPLAY_ID %u\\n", displayId);
    fflush(stdout);
    [[NSRunLoop mainRunLoop] run];
  }
  return 0;
}
`
  writeFileSync(sourcePath, objcSource)
  try {
    execFileSync(
      'clang',
      [
        '-fobjc-arc',
        '-framework',
        'Foundation',
        '-framework',
        'CoreGraphics',
        sourcePath,
        '-o',
        binPath
      ],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }
    )
  } catch (error) {
    return Promise.resolve({
      supported: false,
      reason: `clang compile failed: ${String(error?.stderr ?? error).slice(0, 300)}`
    })
  }

  return new Promise((resolve) => {
    const proc = spawn(binPath, [], { stdio: ['ignore', 'pipe', 'pipe'] })
    let stdout = ''
    let stderr = ''
    const timer = setTimeout(() => {
      proc.kill('SIGTERM')
      resolve({
        supported: false,
        reason: `timed out waiting for displayID: ${stderr.slice(0, 300)}`
      })
    }, 8_000)
    proc.stdout.setEncoding('utf8')
    proc.stderr.setEncoding('utf8')
    proc.stdout.on('data', (chunk) => {
      stdout += chunk
      const match = stdout.match(/VIRTUAL_DISPLAY_ID\s+(\d+)/)
      if (match) {
        clearTimeout(timer)
        resolve({ supported: true, displayId: Number(match[1]), proc })
      }
    })
    proc.stderr.on('data', (chunk) => {
      stderr += chunk
    })
    proc.once('exit', (code) => {
      clearTimeout(timer)
      resolve({
        supported: false,
        reason: `exited with code ${code}: ${stderr.trim().slice(0, 300)}`
      })
    })
  })
}

try {
  const initialCaptureScreens = listCaptureScreensFromFfmpeg()
  report.ffmpegCaptureScreens = initialCaptureScreens

  const requiredFailures = []

  await withBackend({}, async ({ ws, recordingsDir, root }) => {
    // Pass 1: missing chosen display at 4K 60 refuses with plain copy, zero avfoundation spawns.
    try {
      const sampler = startFfmpegProcessSampler(50)
      let errorMessage = null
      try {
        await request(
          ws,
          timeoutMs,
          'session.start',
          buildSessionParams({ screenId: 'screen:screencapturekit:999999' })
        )
      } catch (error) {
        errorMessage = String(error?.message ?? error)
      }
      const sampled = sampler.stop()
      const status = await request(ws, timeoutMs, 'recording.status', {})
      const files = listRecordings(recordingsDir)
      const pass = {
        errorMessage,
        statusState: status?.state ?? null,
        processSamples: sampled.samples,
        avfoundationVideoSeen: hasAvfoundationVideoInput(sampled.commands),
        filesCreated: files.length,
        ok:
          errorMessage !== null &&
          errorMessage.includes(EXPECTED_MISSING_SCREEN_MSG) &&
          status?.state === 'idle' &&
          !hasAvfoundationVideoInput(sampled.commands) &&
          files.length === 0
      }
      report.passes.missingDisplay4k60Refused = pass
      if (!pass.ok) requiredFailures.push('missingDisplay4k60Refused')
    } catch (error) {
      report.passes.missingDisplay4k60Refused = { ok: false, error: String(error?.stack ?? error) }
      requiredFailures.push('missingDisplay4k60Refused')
    }

    // Pass 2: chosen window at 4K 60 refuses with plain copy, zero avfoundation spawns.
    try {
      const sampler = startFfmpegProcessSampler(50)
      let errorMessage = null
      try {
        await request(
          ws,
          timeoutMs,
          'session.start',
          buildSessionParams({ windowId: 'window:screencapturekit:42' })
        )
      } catch (error) {
        errorMessage = String(error?.message ?? error)
      }
      const sampled = sampler.stop()
      const status = await request(ws, timeoutMs, 'recording.status', {})
      const files = listRecordings(recordingsDir)
      const pass = {
        errorMessage,
        statusState: status?.state ?? null,
        processSamples: sampled.samples,
        avfoundationVideoSeen: hasAvfoundationVideoInput(sampled.commands),
        filesCreated: files.length,
        ok:
          errorMessage !== null &&
          errorMessage.includes(EXPECTED_WINDOW_LEGACY_MSG) &&
          status?.state === 'idle' &&
          !hasAvfoundationVideoInput(sampled.commands) &&
          files.length === 0
      }
      report.passes.chosenWindow4k60Refused = pass
      if (!pass.ok) requiredFailures.push('chosenWindow4k60Refused')
    } catch (error) {
      report.passes.chosenWindow4k60Refused = { ok: false, error: String(error?.stack ?? error) }
      requiredFailures.push('chosenWindow4k60Refused')
    }

    // Pass 3: Screen Off + Camera Off (voice-only with synthetic microphone) at
    // 4K 60 opens NO display, emits NO testsrc2 / sine, and records solid black
    // 3840x2160 frames matching 1080p with everything off, passing the analyzer.
    try {
      const sampler = startFfmpegProcessSampler(50)
      const started = await request(
        ws,
        timeoutMs,
        'session.start',
        buildSessionParams({
          screenId: null,
          windowId: null,
          microphoneId: SYNTHETIC_MICROPHONE_ID
        })
      )
      await sleep(2500)
      const stopped = await request(ws, timeoutMs, 'session.stop', {})
      const sampled = sampler.stop()
      const { mp4Path: outputPath } = await awaitPublishedRecordingMp4({
        scenarioLabel: 'screenOffCameraOff4k60Blank',
        stopped,
        timeoutMs,
        loadSessionItem: async (sessionId) => {
          const response = await request(ws, 10_000, 'sessions.list', { limit: 50 })
          return (response?.items ?? []).find((item) => item.id === sessionId) ?? null
        },
        loadHealthEvents: async (sessionId) => {
          const health = await request(ws, 10_000, 'sessions.healthEvents.list', {
            sessionId,
            limit: 120
          })
          return health?.items ?? []
        }
      })
      const probe = outputPath && existsSync(outputPath) ? probeVideoFile(outputPath) : null
      const stats = outputPath && existsSync(outputPath) ? measureSignalStats(outputPath) : null
      const analysis =
        outputPath && existsSync(outputPath)
          ? await analyzeRecording(outputPath, {
              ffmpegPath,
              ffprobePath,
              intendedFps: 60,
              microphoneAvailable: false,
              gates: { requireMotion: false }
            })
          : null
      const stream = probe?.streams?.[0] ?? null
      const sawBlankCanvas = sampled.commands.some((cmd) =>
        cmd.includes('color=c=black:s=3840x2160:r=60')
      )
      const sawTestsrc2 = sampled.commands.some((cmd) => cmd.includes('testsrc2'))
      const sawSine = sampled.commands.some((cmd) => cmd.includes('sine='))
      const avfoundationVideoSeen = hasAvfoundationVideoInput(sampled.commands)
      const solidBlack =
        stats !== null &&
        stats.frames > 0 &&
        stats.yMinLowest >= 14 &&
        stats.yMaxHighest <= 18 &&
        stats.satMaxHighest <= 2
      const analyzerPassed = analysis?.verdict?.pass === true
      const pass = {
        startedState: started?.state ?? null,
        stoppedState: stopped?.state ?? null,
        processSamples: sampled.samples,
        sawBlankCanvas,
        sawTestsrc2,
        sawSine,
        avfoundationVideoSeen,
        width: stream?.width ?? null,
        height: stream?.height ?? null,
        codec: stream?.codec_name ?? null,
        signalStats: stats,
        analyzer: analysis
          ? {
              pass: analysis.verdict.pass,
              failures: analysis.verdict.failures,
              warnings: analysis.verdict.warnings,
              durationSeconds: analysis.metrics.durationSeconds,
              hasAudio: analysis.metrics.hasAudio,
              cadenceFps: analysis.metrics.cadenceFps,
              avSkewMs: analysis.metrics.avSkewMs
            }
          : null,
        ok:
          started?.state === 'recording' &&
          !avfoundationVideoSeen &&
          !sawTestsrc2 &&
          !sawSine &&
          sawBlankCanvas &&
          stream?.width === 3840 &&
          stream?.height === 2160 &&
          solidBlack &&
          analyzerPassed
      }
      report.passes.screenOffCameraOff4k60Blank = pass
      if (!pass.ok) requiredFailures.push('screenOffCameraOff4k60Blank')
    } catch (error) {
      await request(ws, 5_000, 'session.stop', {}).catch(() => {})
      report.passes.screenOffCameraOff4k60Blank = {
        ok: false,
        error: String(error?.stack ?? error)
      }
      requiredFailures.push('screenOffCameraOff4k60Blank')
    }

    // Pass 4: real chosen display at real 4K 60 (no env bridge override) opens the
    // exact avfoundation Capture screen index and finishes a valid 3840x2160 recording.
    try {
      const deviceList = await request(ws, timeoutMs, 'devices.list', { ffmpegPath })
      const sckScreen = (deviceList?.devices ?? []).find(
        (device) =>
          device.kind === 'screen' &&
          typeof device.id === 'string' &&
          device.id.startsWith('screen:screencapturekit:')
      )
      if (!sckScreen) {
        throw new Error(
          `No screen:screencapturekit:<id> returned by devices.list: ${JSON.stringify(deviceList?.devices ?? [])}`
        )
      }
      const screen0 = initialCaptureScreens.find((entry) => entry.screenNumber === 0)
      if (!screen0) {
        throw new Error(
          `No Capture screen 0 found in ffmpeg -list_devices: ${JSON.stringify(initialCaptureScreens)}`
        )
      }
      const expectedFlag = `-i ${screen0.avfoundationIndex}:none`
      const sampler = startFfmpegProcessSampler(50)
      const started = await request(
        ws,
        timeoutMs,
        'session.start',
        buildSessionParams({ screenId: sckScreen.id })
      )
      await sleep(2500)
      const stopped = await request(ws, timeoutMs, 'session.stop', {})
      const sampled = sampler.stop()
      const { mp4Path: outputPath } = await awaitPublishedRecordingMp4({
        scenarioLabel: 'chosenRealDisplay4k60ExactIndex',
        stopped,
        timeoutMs,
        loadSessionItem: async (sessionId) => {
          const response = await request(ws, 10_000, 'sessions.list', { limit: 50 })
          return (response?.items ?? []).find((item) => item.id === sessionId) ?? null
        },
        loadHealthEvents: async (sessionId) => {
          const health = await request(ws, 10_000, 'sessions.healthEvents.list', {
            sessionId,
            limit: 120
          })
          return health?.items ?? []
        }
      })
      const probe = outputPath && existsSync(outputPath) ? probeVideoFile(outputPath) : null
      const stats = outputPath && existsSync(outputPath) ? measureSignalStats(outputPath) : null
      const stream = probe?.streams?.[0] ?? null
      const matchedExpectedIndex = sampled.commands.some(
        (cmd) => cmd.includes('-f avfoundation') && cmd.includes(expectedFlag)
      )
      const pass = {
        screenId: sckScreen.id,
        expectedAvfoundationIndex: screen0.avfoundationIndex,
        processSamples: sampled.samples,
        matchedExpectedIndex,
        width: stream?.width ?? null,
        height: stream?.height ?? null,
        codec: stream?.codec_name ?? null,
        framesDecoded: stats?.frames ?? 0,
        ok:
          started?.state === 'recording' &&
          matchedExpectedIndex &&
          stream?.width === 3840 &&
          stream?.height === 2160 &&
          (stats?.frames ?? 0) > 0
      }
      report.passes.chosenRealDisplay4k60ExactIndex = pass
      if (!pass.ok) requiredFailures.push('chosenRealDisplay4k60ExactIndex')
    } catch (error) {
      await request(ws, 5_000, 'session.stop', {}).catch(() => {})
      report.passes.chosenRealDisplay4k60ExactIndex = {
        ok: false,
        error: String(error?.stack ?? error)
      }
      requiredFailures.push('chosenRealDisplay4k60ExactIndex')
    }

    // Pass 5 (best-effort, non-blocking if runner cannot create CGVirtualDisplay):
    // create a second virtual display, confirm 4K 60 picks its exact index, then
    // remove the second display and prove 4K 60 refuses instead of recording display 0.
    try {
      report.virtualSecondDisplay.attempted = true
      const vdisp = await tryStartVirtualDisplay(root)
      if (!vdisp.supported) {
        report.virtualSecondDisplay = {
          attempted: true,
          supported: false,
          reason: vdisp.reason
        }
      } else {
        try {
          await sleep(1500)
          const secondScreenId = `screen:screencapturekit:${vdisp.displayId}`
          const deviceList = await request(ws, timeoutMs, 'devices.list', { ffmpegPath })
          const screens = (deviceList?.devices ?? []).filter(
            (device) =>
              device.kind === 'screen' &&
              typeof device.id === 'string' &&
              device.id.startsWith('screen:screencapturekit:')
          )
          const captureScreens2 = listCaptureScreensFromFfmpeg()
          const hasSecond = screens.some((device) => device.id === secondScreenId)
          if (!hasSecond || captureScreens2.length < 2) {
            report.virtualSecondDisplay = {
              attempted: true,
              supported: false,
              reason: `virtual display ${vdisp.displayId} did not appear in both ScreenCaptureKit (${screens.length}) and ffmpeg (${captureScreens2.length})`
            }
          } else {
            const screen1 = captureScreens2.find((entry) => entry.screenNumber === 1)
            const expectedFlag = screen1 ? `-i ${screen1.avfoundationIndex}:none` : null
            // Record second display briefly at 4K 60.
            const samplerWithSecond = startFfmpegProcessSampler(50)
            const started = await request(
              ws,
              timeoutMs,
              'session.start',
              buildSessionParams({ screenId: secondScreenId })
            )
            await sleep(2000)
            await request(ws, timeoutMs, 'session.stop', {})
            const sampledWithSecond = samplerWithSecond.stop()
            const matchedSecondIndex =
              expectedFlag !== null &&
              sampledWithSecond.commands.some(
                (cmd) => cmd.includes('-f avfoundation') && cmd.includes(expectedFlag)
              )

            // Now unplug (kill) the virtual display and wait for macOS to drop it.
            vdisp.proc.kill('SIGTERM')
            await sleep(1500)

            const filesBeforeUnplugged = listRecordings(recordingsDir).length
            const samplerAfterUnplug = startFfmpegProcessSampler(50)
            let unplugError = null
            try {
              await request(
                ws,
                timeoutMs,
                'session.start',
                buildSessionParams({ screenId: secondScreenId })
              )
            } catch (error) {
              unplugError = String(error?.message ?? error)
            }
            const sampledAfterUnplug = samplerAfterUnplug.stop()
            const statusAfterUnplug = await request(ws, timeoutMs, 'recording.status', {})
            const filesAfterUnplugged = listRecordings(recordingsDir).length

            const virtualOk =
              started?.state === 'recording' &&
              matchedSecondIndex &&
              unplugError !== null &&
              unplugError.includes(EXPECTED_MISSING_SCREEN_MSG) &&
              statusAfterUnplug?.state === 'idle' &&
              !hasAvfoundationVideoInput(sampledAfterUnplug.commands) &&
              filesAfterUnplugged === filesBeforeUnplugged

            report.virtualSecondDisplay = {
              attempted: true,
              supported: true,
              virtualDisplayId: vdisp.displayId,
              screensObserved: screens.length,
              ffmpegScreensObserved: captureScreens2.length,
              matchedSecondIndex,
              unplugError,
              statusAfterUnplug: statusAfterUnplug?.state ?? null,
              avfoundationVideoSeenAfterUnplug: hasAvfoundationVideoInput(
                sampledAfterUnplug.commands
              ),
              ok: virtualOk
            }
            if (!virtualOk) requiredFailures.push('virtualSecondDisplay')
          }
        } finally {
          try {
            vdisp.proc.kill('SIGTERM')
          } catch {
            // Already exited.
          }
        }
      }
    } catch (error) {
      await request(ws, 5_000, 'session.stop', {}).catch(() => {})
      report.virtualSecondDisplay = {
        attempted: true,
        supported: true,
        ok: false,
        error: String(error?.stack ?? error)
      }
      requiredFailures.push('virtualSecondDisplay')
    }
  })

  report.requiredFailures = requiredFailures
  report.ok = requiredFailures.length === 0
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`)
  if (!report.ok) {
    console.error('W98 hosted macOS proof FAIL:', JSON.stringify(report, null, 2))
    process.exit(1)
  }
  console.log('W98 hosted macOS proof PASS:', JSON.stringify(report, null, 2))
} catch (error) {
  report.error = String(error?.stack ?? error)
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`)
  console.error('W98 hosted macOS proof FAIL:', report.error)
  process.exit(1)
}
