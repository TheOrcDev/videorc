#!/usr/bin/env node
// Trial (W154), never merged and for a hosted Mac only, whose screen belongs to
// nobody: records 4K 60 through the app, whose FFmpeg then grabs the screen
// itself, and says how long the picture and the sound are, how many pictures
// moved, and whether the app said that it is falling behind.
//
// Runs, in this order, each a fresh app and profile:
//   main, fix, fix         plain main, and this branch
//   main-background,
//   fix-background         the same with a background picture (the other graph)
//   fix-noclips            this branch without Clips (one encode, not two)
//   fix-1080p30            an ordinary recording, to tell a slow Mac from the fault
//   cost                   FFmpeg alone: how many pictures a second the app's
//                          graph and encoder manage here, from three screen sizes
//   still                  FFmpeg alone on a screen where nothing moves: does
//                          the Mac's grab still send pictures?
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
import {
  encodesOf,
  eventOf,
  graphOf,
  lineStamper,
  timeline,
  writtenEachSecond
} from './lib/trial-4k60-timeline.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const VIDEO = {
  preset: 'record-4k60-experimental',
  width: 3840,
  height: 2160,
  fps: 60,
  bitrateKbps: 50000
}
// The control: can this rented Mac keep up with an ordinary recording at all?
// Videorc's own compositor draws it, so FFmpeg gets no graph of ours to report.
const CONTROL = {
  preset: 'tutorial-1080p30',
  width: 1920,
  height: 1080,
  fps: 30,
  bitrateKbps: 6000
}
const SAMPLE = { width: 320, height: 180 }
const CLIP_MS = 19500
const MAX_CLIP_MS = 30000
// Third trial: does the notice show where it should, and only there? `main` and
// the control were answered in run 51619090031.
const RUNS = ['fix', 'fix-background', 'fix-noclips', 'fix', 'cost']
//   still                  (by name only; answered in run 51602180326)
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

/** How long the picture and the sound of the finished file are, and its longest still. */
function lengthsOf(file, ffprobe) {
  const packets = (stream) =>
    spawnSync(ffprobe, [
      ...['-v', 'error', '-select_streams', stream, '-show_entries', 'packet=pts_time'],
      ...['-of', 'csv=p=0', file]
    ])
      .stdout.toString()
      .split(/[\n,]/)
      .map(Number.parseFloat)
      .filter(Number.isFinite)
      .sort((a, b) => a - b)
  const [picture, sound] = [packets('v:0'), packets('a:0')]
  // In file order: decoding times only ever rise, and keyframes keep coming.
  const rows = spawnSync(ffprobe, [
    ...['-v', 'error', '-select_streams', 'v:0', '-show_entries', 'packet=pts_time,dts_time,flags'],
    ...['-of', 'json', file]
  ])
  const video = JSON.parse(rows.stdout.toString()).packets ?? []
  const dts = video.map((row) => Number(row.dts_time))
  const keys = video.filter((row) => row.flags?.includes('K')).map((row) => Number(row.pts_time))
  const between = keys.slice(1).map((at, index) => at - keys[index])
  return {
    picture: picture.at(-1) ?? 0,
    sound: sound.at(-1) ?? 0,
    times: picture,
    dtsGoesBack: dts.filter((at, index) => index > 0 && !(at > dts[index - 1])).length,
    keyframes: keys.length,
    longestBetweenKeyframes: between.length ? Math.max(...between) : null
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
  const control = run.endsWith('-1080p30')
  const video = control ? CONTROL : VIDEO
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
        video,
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
    const background = run.endsWith('-background')
    await command('studio-scene-background', {
      background: background ? { assetId: 'builtin-bg-01' } : null
    })
    await until('a live capture of the screen', async () => {
      const { capture } = await command('ring-light-state')
      return capture?.state === 'live' && capture?.sourceId === screenId
    })
    const strange = strangeSources(await command('studio-scenes-state'), screenId)
    if (strange.length > 0) throw new Error(`a scene shows ${strange.join(', ')}: stopped`)
    backend = await connectBackend(app.connections['backend-ready'], 20000)
    const clips = !run.endsWith('-noclips')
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
    const shown = { display, place, nearMs: recordingAt, layer: background ? 0.8 : 1 }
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
    const report = follow.of(output) ?? (control ? { args: '', events: [] } : null)
    if (!report) throw new Error(`no FFmpeg report names the recording (${follow.count()} seen)`)
    const { drawn, marked } = framesOf(file, real, shown)
    const lengths = lengthsOf(file, ffprobe)
    const health = await request(backend, 20000, 'sessions.healthEvents.list', {
      sessionId: recording.state?.status?.sessionId
    }).catch(() => null)
    const notice = (health?.events ?? []).find(({ code }) => code === 'recording-degraded')
    const problems = control ? [] : grabFailures([`ffmpeg ${report.args}`], devices)
    const graph = graphOf(report.args)
    if (!control && graph.background !== background) problems.push(`the graph is ${graph.kind}`)
    if (!plain && !control && graph.pace !== 'captured screen')
      problems.push(`the pace is ${graph.pace}`)
    if (drawn.some((at) => at === null)) problems.push('some frames carry no readable time')
    if (spots.on !== (run === 'on')) problems.push(`Blind spots is ${spots.on ? 'on' : 'off'}`)
    return {
      run,
      problems,
      clips: clipsWere,
      encodes: encodesOf(report.args),
      graph,
      writtenEachSecond: writtenEachSecond(report.events, zero),
      blindSpots: { on: spots.on, lit: spots.lit, hold: spots.status?.hold ?? null, marked },
      started: (recordingAt - zero) / 1000,
      stop: { asked: (stopAt - zero) / 1000, done: (stoppedAt - zero) / 1000 },
      ...timeline({
        drawn,
        times: lengths.times,
        events: report.events,
        fps: video.fps,
        hostToWall,
        zero
      }),
      lengths,
      notice: notice
        ? {
            words: notice.message,
            at: (Date.parse(notice.createdAt ?? notice.timestamp ?? '') - zero) / 1000
          }
        : null,
      healthCodes: (health?.events ?? []).map(({ code }) => code),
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

/** The app's plain graph and encoder on one still test picture, as fast as they go. */
async function costRun({ run, real }) {
  const video = 'scale=out_color_matrix=bt709:out_range=tv,format=yuv420p'
  const graph =
    'setpts=PTS-STARTPTS,scale=w=3840:h=2160:force_original_aspect_ratio=decrease,pad=3840:2160:(ow-iw)/2:(oh-ih)/2'
  const h264 = ['-c:v', 'h264_videotoolbox', '-b:v', '50000k', '-realtime', '1']
  const rates = []
  for (const size of ['1920x1080', '3024x1964', '5120x2880'])
    for (const [name, encodes] of [
      ['graph only', 0],
      ['one encode', 1],
      ['two encodes', 2]
    ]) {
      const outs = Array.from({ length: Math.max(1, encodes) }, (_, at) => `[o${at}]`)
      const source = `testsrc2=s=${size}:r=60:d=0.1,format=nv12,loop=loop=-1:size=1`
      const begin = Date.now()
      const { stderr } = await wait(
        real,
        ['-hide_banner', '-loglevel', 'info', '-benchmark', '-f', 'lavfi', '-i', source]
          .concat([
            '-filter_complex',
            `[0:v]${graph},${video},split=${outs.length}${outs.join('')}`
          ])
          .concat(
            outs.flatMap((out) =>
              ['-map', out, '-frames:v', '180']
                .concat(encodes > 0 ? h264 : ['-c:v', 'wrapped_avframe'])
                .concat(['-f', 'null', '-'])
            )
          ),
        { timeout: 60000 }
      )
      const processor = Number(/utime=([\d.]+)s/.exec(stderr)?.[1])
      rates.push({
        size,
        name,
        picturesPerSecond: Math.round(180000 / (Date.now() - begin)),
        processorMsPerPicture: Math.round((processor * 1000) / 180)
      })
    }
  // The app's scene with a background, drawn by the processor alone.
  const art = 'apps/desktop/src/renderer/src/assets/backgrounds/code-demo.webp'
  const scene =
    '[0:v]setpts=PTS-STARTPTS,crop=2:2:0:0,format=rgba,pad=3842:2160:0:0:black,crop=3840:2160:2:0,setsar=1[a];' +
    `movie=filename='${resolve(art)}',trim=end_frame=1,scale=3840:2160:force_original_aspect_ratio=increase,crop=3840:2160,format=rgba[b];` +
    '[a][b]overlay=x=0:y=0:shortest=0:repeatlast=1[c];' +
    '[0:v]setpts=PTS-STARTPTS,scale=3072:1728:force_original_aspect_ratio=decrease,format=rgba,pad=3072:1728:(ow-iw)/2:(oh-ih)/2:color=black@0[d];' +
    `[c][d]overlay=x=384:y=216:format=auto,${video}[o]`
  for (const size of ['1920x1080', '3024x1964', '5120x2880']) {
    const begin = Date.now()
    const { stderr } = await wait(
      real,
      ['-hide_banner', '-loglevel', 'info', '-benchmark', '-f', 'lavfi']
        .concat(['-i', `testsrc2=s=${size}:r=60:d=0.1,format=nv12,loop=loop=-1:size=1`])
        .concat(['-filter_complex', scene, '-map', '[o]', '-frames:v', '120'])
        .concat(['-c:v', 'wrapped_avframe', '-f', 'null', '-']),
      { timeout: 60000 }
    )
    const processor = Number(/utime=([\d.]+)s/.exec(stderr)?.[1])
    rates.push({
      size,
      name: 'background graph only',
      picturesPerSecond: Math.round(120000 / (Date.now() - begin)),
      processorMsPerPicture: Math.round((processor * 1000) / 120)
    })
  }
  return { run, problems: [], rates }
}

/** FFmpeg alone for ten seconds on a screen where nothing moves. */
async function stillRun({ run, real }) {
  const listed = await wait(real, [
    ...['-hide_banner', '-f', 'avfoundation', '-list_devices', 'true', '-i', '']
  ]).catch((error) => error)
  const screen = /\[(\d+)\] Capture screen \d+/.exec(listed.stderr)?.[1]
  await sleep(3000)
  const grab = spawn(
    real,
    ['-hide_banner', '-loglevel', 'info', '-f', 'avfoundation', '-pixel_format', 'nv12']
      .concat(['-framerate', '60', '-i', `${screen}:none`, '-vf', 'showinfo'])
      .concat(['-fps_mode', 'passthrough', '-f', 'null', '-']),
    { stdio: ['pipe', 'ignore', 'pipe'] }
  )
  const times = []
  const sums = new Set()
  const feed = lineStamper((line) => {
    const found = /pts_time:\s*([\d.]+).*?checksum:(\w+)/.exec(line)
    if (!found) return
    times.push(Number(found[1]))
    sums.add(found[2])
  })
  grab.stderr.on('data', (chunk) => feed(chunk.toString('latin1')))
  const ended = new Promise((done) => grab.once('close', done))
  await sleep(10000)
  grab.stdin.end('q\n')
  const killed = setTimeout(() => grab.kill('SIGKILL'), 20000)
  await ended
  clearTimeout(killed)
  const gaps = times.slice(1).map((at, index) => at - times[index])
  return {
    run,
    problems: [],
    grabbed: times.length,
    different: sums.size,
    seconds: times.length ? times.at(-1) - times[0] : 0,
    longestGap: gaps.length ? Math.max(...gaps) : null
  }
}

function print(result) {
  console.log(`\n== ${result.run}${result.failed ? ` FAILED: ${result.failed}` : ''}`)
  for (const problem of result.problems ?? []) console.log(`  PROBLEM ${problem}`)
  for (const rate of result.rates ?? []) console.log(`  COST ${JSON.stringify(rate)}`)
  const { pictures, input, busy, lengths, graph, ...rest } = result
  const { times: _times, ...captured } = input ?? {}
  console.log(`  ${JSON.stringify({ ...rest, input: input && captured })}`)
  if (!pictures) return
  const { picture, sound, times, dtsGoesBack, keyframes, longestBetweenKeyframes } = lengths
  console.log(
    `  RESULT ${picture.toFixed(1)} s of picture, ${sound.toFixed(1)} s of sound, ${pictures.length} different pictures, longest still ${Math.max(0, ...pictures.map(({ shownFor }) => shownFor)).toFixed(1)} s, ${times.length} frames in the file`
  )
  if (graph.graph)
    console.log(
      `  GRAPH ${graph.kind}${graph.background ? ' with a background' : ''}, paced by the ${graph.pace.replace(/^own/, "graph's own")}: ${graph.graph}`
    )
  console.log(
    `  NOTICE ${result.notice ? `at ${result.notice.at} s: ${result.notice.words}` : 'none'}`
  )
  console.log(`  WRITTEN each second: ${result.writtenEachSecond.join(' ')}`)
  console.log(
    `  FILE ${keyframes} keyframes, at most ${longestBetweenKeyframes?.toFixed(2)} s apart, ${dtsGoesBack} decoding times that do not rise`
  )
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
    main: resolve(process.env.VIDEORC_TRIAL_MAIN_TREE ?? '.', 'target/debug/Videorc')
  }
  for (const binary of Object.values(binaries))
    if (!existsSync(binary)) throw new Error(`${binary} is missing`)
  const real = (await wait('which', ['ffmpeg'])).stdout.trim()
  const ffprobe = (await wait('which', ['ffprobe'])).stdout.trim()
  const display = await swift(`
import CoreGraphics
let id = CGMainDisplayID()
let b = CGDisplayBounds(id)
let hz = CGDisplayCopyDisplayMode(id)?.refreshRate ?? -1
print("{\\"id\\": \\(id), \\"refreshHz\\": \\(hz), \\"x\\": \\(b.origin.x), \\"y\\": \\(b.origin.y), \\"width\\": \\(b.width), \\"height\\": \\(b.height)}")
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
    screen: `${display.width}x${display.height}`,
    // -1: the Mac names no mode, and then the app shows no notice.
    refreshHz: display.refreshHz
  }
  console.log(JSON.stringify(machine))
  const only = process.env.VIDEORC_TRIAL_RUNS?.split(',') ?? RUNS
  const results = []
  for (const run of only) {
    const measure = { still: stillRun, cost: costRun }[run] ?? appRun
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
