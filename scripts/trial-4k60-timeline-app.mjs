#!/usr/bin/env node
// Trial (plan 283), never merged and for a hosted Mac only, whose screen
// belongs to nobody: records 4K 60 through the app, whose FFmpeg then grabs the
// screen itself, and says for every picture in the video when it was drawn,
// captured, read by FFmpeg and written.
//
// Runs, in this order, each a fresh app and profile:
//   main, off, on, on, off, main   plain main; this branch, Blind spots off, on
//   main-noclips                   plain main without Clips (one encode, not two)
//   ffmpeg                         FFmpeg alone, no Videorc, the same screen
//   encoder                        FFmpeg's encoder alone, no screen
//
// The app is not changed: its FFmpeg is a wrapper that only asks the real one
// for a timestamp report in a file. Every video is deleted once read.

import { execFile, spawn, spawnSync } from 'node:child_process'
import {
  chmodSync,
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  readSync,
  readdirSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { cpus, totalmem } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { promisify } from 'node:util'

import { launchDevApp } from './lib/app-launcher.mjs'
import {
  BLIND_SPOTS_MARKER,
  PICTURE_CLOCK,
  PICTURE_LEVEL,
  QUIET_CAMERA,
  drawnAt,
  grabFailures,
  startPatiently,
  strangeSources
} from './lib/blind-spots-capture.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { MAX_CLEAN_RATIO, readFrames } from './lib/notes-capture.mjs'
import {
  launchScreenMotionStimulus,
  stimulusWindowOptionsFromDisplayBounds,
  stopScreenMotionStimulus
} from './lib/screen-motion-stimulus.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'
import { encodesOf, eventOf, lineStamper, timeline } from './lib/trial-4k60-timeline.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const VIDEO = {
  preset: 'record-4k60-experimental',
  width: 3840,
  height: 2160,
  fps: 60,
  bitrateKbps: 50000
}
const SAMPLE = { width: 320, height: 180 }
const CLIP_MS = 19500
const MAX_CLIP_MS = 30000
const RUNS = ['main', 'off', 'on', 'on', 'off', 'main', 'main-noclips', 'ffmpeg', 'encoder']
const wait = promisify(execFile)
const swift = async (source) =>
  JSON.parse((await wait('swift', ['-e', source], { timeout: 120000 })).stdout)

async function until(what, read, timeoutMs = 60000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const value = await read()
    if (value) return value
    await sleep(200)
  }
  throw new Error(`timed out waiting for ${what}`)
}

/** FFmpeg for the app: only a session's own run also writes a report. */
function wrapFfmpeg(directory, real) {
  const path = join(directory, 'ffmpeg')
  writeFileSync(
    path,
    `#!/bin/bash
case " $* " in
  *" -progress pipe:2 "*" -f avfoundation "*)
    printf '%s\\n' "$*" > "$VIDEORC_TRIAL_REPORTS/$$.args"
    export FFREPORT="file=$VIDEORC_TRIAL_REPORTS/$$.log:level=32"
    exec "${real}" -debug_ts "$@" ;;
  *) exec "${real}" "$@" ;;
esac
`
  )
  chmodSync(path, 0o755)
  return path
}

/** Follows every report in `directory`; each line is stamped as it appears. */
function followReports(directory) {
  const files = new Map()
  const buffer = Buffer.alloc(1 << 20)
  const look = () => {
    for (const name of readdirSync(directory).filter((name) => name.endsWith('.log'))) {
      if (!files.has(name)) {
        const events = []
        const feed = lineStamper((line, wall) => {
          const event = eventOf(line, wall)
          if (event) events.push(event)
        })
        files.set(name, { fd: openSync(join(directory, name), 'r'), at: 0, events, feed })
      }
      const file = files.get(name)
      for (;;) {
        const size = readSync(file.fd, buffer, 0, buffer.length, file.at)
        if (size === 0) break
        file.at += size
        file.feed(buffer.toString('latin1', 0, size), Date.now())
      }
    }
  }
  const timer = setInterval(look, 20)
  return {
    /** The report of the run that wrote `output`. */
    of(output) {
      look()
      for (const [name, { events }] of files) {
        const args = readFileSync(join(directory, name.replace(/\.log$/, '.args')), 'utf8')
        if (args.includes(output)) return { args, events }
      }
      return null
    },
    count: () => files.size,
    stop() {
      clearInterval(timer)
      for (const { fd } of files.values()) closeSync(fd)
    }
  }
}

function framesOf(file, ffmpeg, shown) {
  const { width, height } = SAMPLE
  const run = spawnSync(
    ffmpeg,
    ['-v', 'error', '-i', file, '-map', '0:v:0', '-vf', `scale=${width}:${height}`]
      // prettier-ignore
      .concat(['-fps_mode', 'passthrough', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']),
    { maxBuffer: 1024 * 1024 * 1024 }
  )
  if (run.status !== 0) throw new Error(`ffmpeg could not read the video: ${run.stderr}`)
  const read = readFrames(run.stdout, { ...SAMPLE, marker: BLIND_SPOTS_MARKER })
  const size = width * height * 3
  return {
    marked: read.ratios.filter((ratio) => ratio >= MAX_CLEAN_RATIO).length,
    drawn: Array.from({ length: read.frames }, (_, at) =>
      drawnAt(run.stdout.subarray(at * size, (at + 1) * size), SAMPLE, shown)
    )
  }
}

/** How busy the Mac is, a moment into the clip. */
const load = async () =>
  (
    await wait('top', ['-l', '2', '-s', '1', '-n', '6', '-o', 'cpu', '-stats', 'command,cpu'])
  ).stdout
    .split('\n\n')
    .at(-1)
    .trim()
    .split('\n')
    .slice(-6)
    .map((line) => line.trim().replace(/\s+/g, ' '))

async function appRun({ run, display, screenId, hostToWall, directory, real, ffprobe, binaries }) {
  const plain = run.startsWith('main')
  const stateDir = join(directory, `run-${Date.now()}`)
  const cameraDir = join(stateDir, 'camera')
  const reports = join(stateDir, 'reports')
  mkdirSync(cameraDir, { recursive: true })
  mkdirSync(reports)
  writeFileSync(join(cameraDir, 'fixture.json'), JSON.stringify(QUIET_CAMERA))
  const app = await launchDevApp({
    timeoutMs: 120000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_GPUI_APP_BINARY: plain ? binaries.main : binaries.branch,
      VIDEORC_BUNDLED_FFMPEG_PATH: wrapFfmpeg(stateDir, real),
      VIDEORC_BUNDLED_FFPROBE_PATH: ffprobe,
      VIDEORC_TRIAL_REPORTS: reports,
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: stateDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_FIXTURE_CAMERA: cameraDir,
      VIDEORC_BLIND_SPOTS_VISIBLE: '1',
      VIDEORC_BLIND_SPOTS_MARKER: '1',
      VIDEORC_BLIND_SPOTS_READABLE: '1',
      VIDEORC_SMOKE_NO_DISPLAY: '1'
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}, timeoutMs = 80000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  let stimulus = null
  let backend = null
  let ends = null
  const follow = followReports(reports)
  try {
    const place = stimulusWindowOptionsFromDisplayBounds(display)
    stimulus = await launchScreenMotionStimulus({
      ...place,
      driver: 'native',
      level: PICTURE_LEVEL,
      withoutMagenta: true,
      clock: PICTURE_CLOCK,
      verifyVisible: false,
      outputDirectory: stateDir,
      ffmpegPath: real
    })
    await command('select-screen-device', { sourceId: screenId, settleMs: 0 })
    await command('studio-capture-configure', {
      config: {
        separateSourceRecordings: { enabled: false, keepCombined: true },
        video: VIDEO,
        layout: {
          cameraShape: 'circle',
          cameraSize: 'large',
          cameraFit: 'fill',
          horizontalScreenFraming: 'fit'
        }
      }
    })
    await command('select-layout-preset', { preset: 'screen-camera' })
    await command('select-camera-device', { cameraId: FIXTURE_CAMERA_ID, settleMs: 0 })
    await until('a live capture of the screen', async () => {
      const { capture } = await command('ring-light-state')
      return capture?.state === 'live' && capture?.sourceId === screenId
    })
    const strange = strangeSources(await command('studio-scenes-state'), screenId)
    if (strange.length > 0) throw new Error(`a scene shows ${strange.join(', ')}: stopped`)
    backend = await connectBackend(app.connections['backend-ready'], 20000)
    const clips = run !== 'main-noclips'
    await command('studio-replay-buffer', { armed: clips, seconds: 10 })
    const replay = async () => (await request(backend, 20000, 'replay.status', {})).state
    // A slow Mac may not manage Clips: that is a result, not a reason to stop.
    await until('Clips', async () => clips === ((await replay()) === 'on'), 40000).catch(() => null)
    const clipsWere = await replay()
    const state = () => command('blind-spots-state')
    if (run === 'on') {
      await command('blind-spots-set', { on: true })
      await until('the outline to light', async () => (await state()).lit)
    }
    await sleep(3000)

    const devices = await wait(real, [
      ...['-hide_banner', '-f', 'avfoundation', '-list_devices', 'true', '-i', '']
    ]).then(
      ({ stderr }) => stderr,
      ({ stderr }) => stderr ?? ''
    )
    let zero = 0
    const recording = await startPatiently(
      () => {
        zero = Date.now()
        return command('studio-record', { timeoutMs: 80000 }, 120000)
      },
      { tries: 5, pause: () => sleep(2000) }
    )
    ends = setTimeout(() => {
      command('studio-stop', { timeoutMs: 5000 }).catch(() => app.stop())
    }, MAX_CLIP_MS)
    const recordingAt = Date.now()
    const shown = { display, place, nearMs: recordingAt }
    await sleep(4000)
    const busy = await load().catch((error) => [String(error?.message)])
    const spots = await state()
    await sleep(Math.max(0, recordingAt + CLIP_MS - Date.now()))
    const stopAt = Date.now()
    const stopping = await command('studio-stop', { timeoutMs: 60000 }, 80000)
    clearTimeout(ends)
    const stoppedAt = Date.now()
    const output = recording.state?.status?.outputPath
    const file = await resolveFinalRecordingPath({
      started: recording.state?.status ?? {},
      stopped: stopping.state?.status ?? {},
      timeoutMs: 60000
    })
    const report = follow.of(output)
    if (!report) throw new Error(`no FFmpeg report names the recording (${follow.count()} seen)`)
    const { drawn, marked } = framesOf(file, real, shown)
    const problems = grabFailures([`ffmpeg ${report.args}`], devices)
    if (drawn.some((at) => at === null)) problems.push('some frames carry no readable time')
    if (spots.on !== (run === 'on')) problems.push(`Blind spots is ${spots.on ? 'on' : 'off'}`)
    return {
      run,
      problems,
      clips: clipsWere,
      encodes: encodesOf(report.args),
      blindSpots: { on: spots.on, lit: spots.lit, hold: spots.status?.hold ?? null, marked },
      started: (recordingAt - zero) / 1000,
      stop: { asked: (stopAt - zero) / 1000, done: (stoppedAt - zero) / 1000 },
      ...timeline({ drawn, events: report.events, fps: VIDEO.fps, hostToWall, zero }),
      busy
    }
  } finally {
    clearTimeout(ends)
    backend?.close()
    follow.stop()
    await app.stop().catch((error) => console.error(`stopping the app: ${error?.message}`))
    if (stimulus) await stopScreenMotionStimulus(stimulus).catch(() => undefined)
    rmSync(stateDir, { recursive: true, force: true })
  }
}

const ENCODER = [
  '-c:v',
  'h264_videotoolbox',
  '-allow_sw',
  '1',
  '-realtime',
  '1',
  '-prio_speed',
  '1'
]
const OUTPUT = ['-r', '60', '-pix_fmt', 'nv12', ...ENCODER, '-b:v', '50000k']

/** FFmpeg alone on the same screen: is it Videorc at all? */
async function ffmpegRun({ run, display, hostToWall, directory, real }) {
  const stateDir = join(directory, `run-${Date.now()}`)
  const reports = join(stateDir, 'reports')
  mkdirSync(reports, { recursive: true })
  const file = join(stateDir, 'alone.mkv')
  const place = stimulusWindowOptionsFromDisplayBounds(display)
  const stimulus = await launchScreenMotionStimulus({
    ...place,
    driver: 'native',
    level: PICTURE_LEVEL,
    withoutMagenta: true,
    clock: PICTURE_CLOCK,
    verifyVisible: false,
    outputDirectory: stateDir,
    ffmpegPath: real
  })
  const follow = followReports(reports)
  try {
    const listed = await wait(real, [
      ...['-hide_banner', '-f', 'avfoundation', '-list_devices', 'true', '-i', '']
    ]).catch((error) => error)
    const screen = /\[(\d+)\] Capture screen \d+/.exec(listed.stderr)?.[1]
    const args = ['-n', '-hide_banner', '-loglevel', 'warning', '-progress', 'pipe:2']
      .concat(['-fflags', 'nobuffer', '-flags', 'low_delay', '-probesize', '32'])
      .concat(['-analyzeduration', '0', '-f', 'avfoundation', '-pixel_format', 'nv12'])
      .concat(['-framerate', '60', '-i', `${screen}:none`, '-filter_complex'])
      .concat([
        `[0:v]setpts=PTS-STARTPTS,scale=3840:2160,fps=60[v]`,
        '-map',
        '[v]',
        ...OUTPUT,
        file
      ])
    const zero = Date.now()
    const child = spawn(wrapFfmpeg(stateDir, real), args, {
      env: { ...process.env, VIDEORC_TRIAL_REPORTS: reports },
      stdio: ['pipe', 'ignore', 'ignore']
    })
    const ended = new Promise((done) => child.once('close', done))
    await sleep(4000)
    const busy = await load().catch((error) => [String(error?.message)])
    await sleep(Math.max(0, zero + CLIP_MS - Date.now()))
    const stopAt = Date.now()
    child.stdin.end('q\n')
    const killed = setTimeout(() => child.kill('SIGKILL'), 60000)
    await ended
    clearTimeout(killed)
    const report = follow.of(file)
    const { drawn } = framesOf(file, real, { display, place, nearMs: zero })
    return {
      run,
      problems: [],
      encodes: 1,
      stop: { asked: (stopAt - zero) / 1000, done: (Date.now() - zero) / 1000 },
      ...timeline({ drawn, events: report.events, fps: VIDEO.fps, hostToWall, zero }),
      busy
    }
  } finally {
    follow.stop()
    await stopScreenMotionStimulus(stimulus).catch(() => undefined)
    rmSync(stateDir, { recursive: true, force: true })
  }
}

/** Five seconds of 4K 60, encoded as fast as this Mac can. */
function encoderRun({ run, real }) {
  const encode = (from, output) => {
    const begin = Date.now()
    const done = spawnSync(
      real,
      ['-v', 'error', '-f', 'lavfi', '-i', `testsrc2=s=${from}:r=60:d=5`, '-vf', 'scale=3840:2160']
        .concat(output)
        .concat(['-f', 'null', '-']),
      { encoding: 'utf8', timeout: 120000 }
    )
    return done.status === 0
      ? {
          seconds: (Date.now() - begin) / 1000,
          framesPerSecond: 300 / ((Date.now() - begin) / 1000)
        }
      : {
          failed: String(done.stderr || done.error)
            .trim()
            .split('\n')[0]
        }
  }
  return {
    run,
    problems: [],
    asTheApp: encode('1024x768', OUTPUT),
    // `-allow_sw 0` fails on a Mac without an encoder in hardware.
    hardwareOnly: encode(
      '1024x768',
      OUTPUT.map((arg, at) => (OUTPUT[at - 1] === '-allow_sw' ? '0' : arg))
    ),
    scaleOnly: encode('1024x768', ['-pix_fmt', 'nv12'])
  }
}

function print(result) {
  console.log(`\n== ${result.run}${result.failed ? ` FAILED: ${result.failed}` : ''}`)
  for (const problem of result.problems ?? []) console.log(`  PROBLEM ${problem}`)
  const { pictures, input, busy, ...rest } = result
  const { times: _times, ...captured } = input ?? {}
  console.log(`  ${JSON.stringify({ ...rest, input: input && captured })}`)
  if (!pictures) return
  console.log(`  ${pictures.length} pictures; seconds since Record was pressed:`)
  console.log('  video at   shown for   drawn   captured   read   written')
  for (const row of pictures)
    console.log(
      `  ${[row.videoAt, row.shownFor, row.drawn, row.captured, row.read, row.written].join('   ')}`
    )
  console.log(`  busy: ${busy?.join(' | ')}`)
}

async function main() {
  if (process.platform !== 'darwin' || process.env.RUNNER_ENVIRONMENT !== 'github-hosted')
    throw new Error('hosted Macs only: this records the whole screen')
  const directory = resolve(process.env.VIDEORC_SMOKE_OUTPUT_DIR)
  mkdirSync(directory, { recursive: true })
  const binaries = {
    branch: resolve('target/debug/Videorc'),
    main: resolve(process.env.VIDEORC_TRIAL_MAIN_TREE, 'target/debug/Videorc')
  }
  for (const binary of Object.values(binaries))
    if (!existsSync(binary)) throw new Error(`${binary} is missing`)
  const real = (await wait('which', ['ffmpeg'])).stdout.trim()
  const ffprobe = (await wait('which', ['ffprobe'])).stdout.trim()
  const display = await swift(`
import CoreGraphics
let id = CGMainDisplayID()
let b = CGDisplayBounds(id)
print("{\\"id\\": \\(id), \\"x\\": \\(b.origin.x), \\"y\\": \\(b.origin.y), \\"width\\": \\(b.width), \\"height\\": \\(b.height)}")
`)
  // Captured frames carry the Mac's host clock.
  const { offset } = await swift(`
import CoreMedia
import Foundation
let host = CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock()))
print("{\\"offset\\": \\((Date().timeIntervalSince1970 - host) * 1000)}")
`)
  const shared = {
    display,
    screenId: `screen:screencapturekit:${display.id}`,
    hostToWall: (micros) => micros / 1000 + offset,
    directory,
    real,
    ffprobe,
    binaries
  }
  const machine = {
    model: (await wait('sysctl', ['-n', 'hw.model'])).stdout.trim(),
    cores: cpus().length,
    memoryGb: totalmem() / 2 ** 30,
    macos: (await wait('sw_vers', ['-productVersion'])).stdout.trim(),
    ffmpeg: (await wait(real, ['-version'])).stdout.split('\n')[0],
    screen: `${display.width}x${display.height}`
  }
  console.log(JSON.stringify(machine))
  const only = process.env.VIDEORC_TRIAL_RUNS?.split(',') ?? RUNS
  const results = []
  for (const run of only) {
    const measure = run === 'ffmpeg' ? ffmpegRun : run === 'encoder' ? encoderRun : appRun
    const result = await Promise.resolve()
      .then(() => measure({ ...shared, run }))
      .catch((error) => ({ run, failed: String(error?.stack ?? error) }))
    results.push(result)
    print(result)
    writeFileSync(join(directory, 'timeline.json'), JSON.stringify({ machine, results }, null, 2))
  }
  if (results.some(({ failed, problems }) => failed || problems?.length)) process.exitCode = 1
}

main().catch((error) => {
  console.error(error?.stack ?? String(error))
  process.exitCode = 1
})
