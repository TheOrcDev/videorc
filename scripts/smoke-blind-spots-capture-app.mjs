#!/usr/bin/env node
// The blind spots outline (plan 283) never shows in Videorc's own capture, in
// the GPUI app on macOS, and lies exactly where the camera is.
//
//   VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 \
//   VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=virtual \
//   pnpm smoke:blind-spots-capture
//
// ATTENDED ONLY, as smoke:notes-capture. `virtual` makes a display for the run
// (scripts/fixtures/virtual-display.m): empty, beside the real ones, and gone
// with it, so nobody's screen is recorded. `main` (the one with the menu bar)
// or screen:screencapturekit:<display id> records a real screen, and needs its
// owner's yes for that run. It refuses to run without both variables and never
// picks a screen itself. It lays a moving test picture over the screen first
// (the menu bar, the Dock and 16 px at the edges can show). A debug build, an
// isolated profile, the fixture camera and no microphone.
//
// Exactly one clip per pass, of about six seconds: a clip is stopped at
// MAX_CLIP_MS whatever happens and never tried again. As a pass ends, also when
// it failed, its clip, the separate files and its whole profile (which holds
// the Library's pictures) are deleted.
//
// The outline is drawn as a solid block in a marker colour: a thin line blurs
// away in H.264. It lies under the camera, which would hide a leak in the
// finished video, so the check reads every frame of the separate Screen file
// too. Its window keeps a readable sharing type in every pass, so that only
// Videorc's own filter can keep it out.
//
// - control: turned on, and never named to the capture. It must be found in
//   the Screen file, as big as the app said, and be covered by the camera in
//   the finished video; or the check proves nothing.
// - on: turned on and lit while nothing records, then Record. Before that it
//   is followed on another page, where no compositor runs.
// - during: turned on in the middle of the recording.
// - look10, look3: shown for a moment in the middle of the recording.
// - grab: the fallback that records the screen through FFmpeg, which can leave
//   no window out (4K at 60 fps takes it). Lit before Record, the outline must
//   be dark in the recording and come back after it.
//
// VIDEORC_BLIND_SPOTS_CAPTURE_ONLY=on,look3 runs some passes, always after the
// control. VIDEORC_BLIND_SPOTS_CAPTURE_DRY=1 stops before the screen is
// captured: it only checks the test picture's place in the window list.
// VIDEORC_BLIND_SPOTS_CAPTURE_COST=1 records nothing and measures the CPU time
// of a still picture with the outline off and on.

import { execFile, spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

import { launchDevApp } from './lib/app-launcher.mjs'
import {
  BLIND_SPOTS_MARKER,
  PICTURE_LEVEL,
  QUIET_CAMERA,
  expectedShare,
  judgeBlindSpotsPass,
  judgeGrabPass,
  placeFailures,
  takeFiles,
  waysOf,
  windowFailures
} from './lib/blind-spots-capture.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { coverFailures, readFrames } from './lib/notes-capture.mjs'
import {
  launchScreenMotionStimulus,
  stimulusWindowOptionsForSource,
  stopScreenMotionStimulus
} from './lib/screen-motion-stimulus.mjs'
import { takeSiblingPaths } from './lib/separate-source-take-gates.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'

const SAMPLE = { width: 320, height: 180 }
const BEFORE_MS = 1500
const AFTER_MS = 3000
/** Longer than this to light up, and the clip is over. */
const LIGHT_MS = 2000
/** The owner agrees to clips of about six seconds. */
const MAX_CLIP_MS = 7500
const NAME = 'smoke:blind-spots-capture'
const wait = promisify(execFile)

function framesOf(file, ffmpeg) {
  const { width, height } = SAMPLE
  const run = spawnSync(
    ffmpeg,
    // Every frame (no fps filter): a leak can be one frame long.
    ['-v', 'error', '-i', file, '-map', '0:v:0', '-vf', `scale=${width}:${height}`]
      // prettier-ignore
      .concat(['-fps_mode', 'passthrough', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']),
    { maxBuffer: 1024 * 1024 * 1024 }
  )
  if (run.status !== 0) throw new Error(`ffmpeg could not read ${file}: ${run.stderr}`)
  return readFrames(run.stdout, { ...SAMPLE, marker: BLIND_SPOTS_MARKER })
}

/** The video's size, or null while it can't be read yet. */
function sizeOf(file, ffprobe) {
  const run = spawnSync(
    ffprobe,
    ['-v', 'error', '-select_streams', 'v:0', '-show_entries', 'stream=width,height']
      // prettier-ignore
      .concat(['-of', 'json', file]),
    { encoding: 'utf8' }
  )
  return run.status === 0 ? (JSON.parse(run.stdout).streams[0] ?? null) : null
}

/** Never blocks: it also runs beside a recording, which must not grow. */
const swift = async (source) =>
  JSON.parse((await wait('swift', ['-e', source], { timeout: 60000 })).stdout)

/** The windows on every screen, front to back: numbers and frames, no picture. */
const windowsOnScreen = () =>
  swift(`
import CoreGraphics
import Foundation
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let windows: [[String: Any]] = list.map { info in
  let bounds = info[kCGWindowBounds as String] as? [String: Any] ?? [:]
  return ["id": info[kCGWindowNumber as String] ?? 0,
    "x": bounds["X"] ?? 0, "y": bounds["Y"] ?? 0,
    "width": bounds["Width"] ?? 0, "height": bounds["Height"] ?? 0]
}
print(String(data: try! JSONSerialization.data(withJSONObject: windows), encoding: .utf8)!)
`)

/** The display of `virtual`, for as long as the run lasts. */
async function virtualDisplay(directory) {
  const program = join(directory, 'virtual-display')
  const source = fileURLToPath(new URL('./fixtures/virtual-display.m', import.meta.url))
  await wait(
    'cc',
    ['-fobjc-arc', '-framework', 'Foundation', '-framework', 'CoreGraphics', source, '-o', program],
    { timeout: 60000 }
  )
  const child = spawn(program, ['1920', '1080'], { stdio: ['pipe', 'pipe', 'inherit'] })
  const id = await new Promise((answer, refuse) => {
    createInterface({ input: child.stdout }).once('line', answer)
    child.once('exit', (code) => refuse(new Error(`no virtual display (exit ${code})`)))
    child.once('error', refuse)
  })
  return { screen: `screen:screencapturekit:${id}`, close: () => child.stdin.end() }
}

/** The CPU seconds each process has used so far. */
function cpuSeconds(pids) {
  const run = spawnSync('ps', ['-o', 'pid=,time=', '-p', pids.join(',')], { encoding: 'utf8' })
  return Object.fromEntries(
    run.stdout
      .trim()
      .split('\n')
      .map((line) => line.trim().split(/\s+/))
      .map(([pid, time]) => [
        pid,
        time.split(':').reduce((sum, part) => sum * 60 + Number(part), 0)
      ])
  )
}

/** The agreed screen: `main`, or the display its source id names. */
const displayOf = (screen) =>
  swift(`
import CoreGraphics
let id = ${screen === 'main' ? 'CGMainDisplayID()' : `CGDirectDisplayID(${screen.split(':').pop()})`}
let bounds = CGDisplayBounds(id)
print("{\\"id\\": \\(id), \\"width\\": \\(bounds.width), \\"height\\": \\(bounds.height)}")
`)

async function until(what, read, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs
  let last
  while (Date.now() < deadline) {
    last = await read()
    if (last) return last
    await sleep(200)
  }
  throw new Error(`timed out waiting for ${what}`)
}

async function pass({ way, dry, screenId, display, outputDirectory, ffmpeg, ffprobe }) {
  const negative = way === 'control'
  const grab = way === 'grab'
  // A folder of its own: it is deleted whole.
  const stateDir = join(outputDirectory, `${way}-${process.pid}`)
  const cameraDir = join(stateDir, 'camera')
  mkdirSync(cameraDir, { recursive: true })
  writeFileSync(join(cameraDir, 'fixture.json'), JSON.stringify(QUIET_CAMERA))
  const app = await launchDevApp({
    timeoutMs: 120000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: stateDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_FIXTURE_CAMERA: cameraDir,
      VIDEORC_BLIND_SPOTS_VISIBLE: '1',
      VIDEORC_BLIND_SPOTS_MARKER: '1',
      VIDEORC_BLIND_SPOTS_READABLE: '1',
      ...(negative ? { VIDEORC_BLIND_SPOTS_NO_EXCLUSION: '1' } : {}),
      ...(grab ? { VIDEORC_RECORDING_ENCODER_BRIDGE: '0' } : {})
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}, timeoutMs = 20000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  const state = () => command('blind-spots-state')
  const set = (params) => command('blind-spots-set', params)
  const lights = (timeoutMs) =>
    until(
      'the outline to light',
      async () => {
        const now = await state()
        return now.lit ? now : null
      },
      timeoutMs
    )
  const configure = (config) => command('studio-capture-configure', { config })
  let stimulus = null
  const takes = []
  let clipEnds = null
  try {
    const place = stimulusWindowOptionsForSource({ id: screenId })
    if (!place) throw new Error(`the screen ${screenId} has no bounds`)
    // The cost is that of a still screen: nothing is laid over it, and nothing
    // is recorded.
    if (way !== 'cost') {
      stimulus = await launchScreenMotionStimulus({
        ...place,
        driver: 'native',
        level: PICTURE_LEVEL,
        withoutMagenta: true,
        verifyVisible: false,
        outputDirectory: stateDir,
        ffmpegPath: ffmpeg
      })
      await until(
        'the test picture over the whole screen',
        async () => coverFailures(await windowsOnScreen(), place).length === 0
      ).catch(() => {
        throw new Error(`${way}: the test picture does not cover the screen: nothing was captured`)
      })
    }
    if (dry) {
      // Its window comes up clear with the switch, and is raised like the lit
      // one: everything about it but the light can be checked here.
      await set({ on: true })
      const { window } = await until('the outline to have a window', async () => {
        const now = await state()
        return now.window ? now : null
      })
      const failures = placeFailures(window, await windowsOnScreen(), place)
      return { way, dry, window, pass: failures.length === 0, failures }
    }

    await configure({
      // FFmpeg's own grab records one file.
      separateSourceRecordings: { enabled: !grab, keepCombined: true },
      // The marker fills the camera's box, so the camera has to as well.
      layout: {
        cameraShape: 'rectangle',
        cameraFit: 'fill',
        // The Screen file is fitted the same way, whole.
        horizontalScreenFraming: 'fit'
      }
    })
    await command('select-layout-preset', { preset: 'screen-camera' })
    await command('select-camera-device', { cameraId: FIXTURE_CAMERA_ID, settleMs: 0 })
    await command('select-screen-device', { sourceId: screenId, settleMs: 0 })
    const live = await until('a live capture of the screen', async () => {
      const { capture } = await command('ring-light-state')
      if (capture?.state === 'permission-needed') return { skip: true }
      return capture?.state === 'live' && capture?.sourceId === screenId ? capture : null
    })
    if (live.skip)
      return {
        skip: 'the dev app has no Screen Recording grant (System Settings, Privacy & Security, Screen & System Audio Recording)'
      }
    if (way === 'cost') return await cost({ app, command, set, lights })
    const before = ['control', 'on', 'grab'].includes(way)
    let idle = null
    if (before) {
      await set({ on: true })
      idle = await lights(15000)
    }
    if (way === 'on') await followsAtRest({ command, configure, state, idle })
    if (!before && (await state()).lit)
      throw new Error(`${way}: the outline is lit before its turn`)

    const recording = await command('studio-record', { timeoutMs: 20000 }, 30000)
    takes.push(recording.state?.status?.outputPath)
    clipEnds = setTimeout(() => {
      command('studio-stop', { timeoutMs: 5000 }).catch(() => app.stop())
    }, MAX_CLIP_MS)
    await sleep(BEFORE_MS)
    if (way === 'during') await set({ on: true })
    if (way.startsWith('look')) await set({ [way]: true })
    const lit = grab ? await state() : await lights(LIGHT_MS)
    const [windows] = await Promise.all([windowsOnScreen(), sleep(way === 'look3' ? 0 : AFTER_MS)])
    const last = await state()
    const setup = grab ? [] : windowFailures(lit, windows, place, last)
    if (way === 'look3') {
      await until('the outline to go by itself', async () => !(await state()).lit, 4000)
      await sleep(500)
    }
    const stopping = await command('studio-stop', { timeoutMs: 30000 }, 40000)
    clearTimeout(clipEnds)
    // Turned on, it outlives the recording; a look ends by itself.
    if (way.startsWith('look')) {
      await until('the outline to go by itself', async () => !(await state()).lit, 12000)
    } else await lights(10000)
    const finishedPath = await resolveFinalRecordingPath({
      started: recording.state?.status ?? {},
      stopped: stopping.state?.status ?? {},
      timeoutMs: 60000
    })
    takes.push(stopping.state?.status?.outputPath, finishedPath)
    if (!finishedPath || !existsSync(finishedPath))
      throw new Error(`${way}: no recording at ${finishedPath}`)
    if (grab) {
      const finished = framesOf(finishedPath, ffmpeg)
      const { ratios: _ratios, ...read } = finished
      return { way, finished: read, window: last.window, ...judgeGrabPass({ finished, last }) }
    }
    const files = takeSiblingPaths(finishedPath)
    // The app exports the finished video first and the separate files after it
    // (0.1 to 0.2 s, measured): there, and whole enough to read.
    const video = await until(
      `the Screen file ${files.screen}`,
      async () => existsSync(files.screen) && sizeOf(files.screen, ffprobe),
      60000
    )
    const [screen, finished] = [files.screen, files.combined].map((file) => framesOf(file, ffmpeg))
    const expected = expectedShare(last.status?.spots, display, video)
    const summary = ({ ratios: _ratios, ...read }) => read
    return {
      way,
      screen: summary(screen),
      finished: summary(finished),
      expected,
      window: last.window,
      ...judgeBlindSpotsPass({
        negative,
        screen,
        finished,
        expected,
        windowNumber: last.window?.windowNumber,
        leftOut: last.capture?.leftOut,
        setup
      })
    }
  } finally {
    clearTimeout(clipEnds)
    await app.stop().catch((error) => console.error(`stopping the app: ${error?.message}`))
    // The test picture goes last: it covers the screen until nothing captures.
    if (stimulus) await stopScreenMotionStimulus(stimulus).catch(() => undefined)
    for (const file of takes.flatMap(takeFiles)) rmSync(file, { force: true })
    rmSync(stateDir, { recursive: true, force: true })
  }
}

/**
 * On another page the Preview rests and no compositor runs. The outline stays,
 * and still follows a changed layout.
 */
async function followsAtRest({ command, configure, state, idle }) {
  const spotOf = (now) => JSON.stringify(now.status?.spots?.[0]?.covered ?? null)
  await command('open-tab', { tab: 'library' })
  // Longer than the Preview takes to rest (REST_AFTER, 1 s).
  await sleep(2500)
  const resting = await state()
  if (!resting.lit || spotOf(resting) !== spotOf(idle))
    throw new Error(`on: on another page the outline is ${resting.lit ? 'elsewhere' : 'dark'}`)
  const corner = async (cameraCorner) => {
    await configure({ layout: { cameraCorner } })
    return until('the outline to follow the camera', async () => {
      const now = await state()
      const moved = spotOf(now) !== spotOf(idle)
      return now.lit && moved === (cameraCorner === 'top-left') ? now : null
    })
  }
  await corner('top-left')
  await corner('bottom-right')
  await command('open-tab', { tab: 'studio' })
  await sleep(1500)
}

/** Still picture, outline off and on, in the Studio and on another page. */
async function cost({ app, command, set, lights }) {
  const PHASE_MS = 12000
  const names = spawnSync('ps', ['-axo', 'pid=,comm='], { encoding: 'utf8' }).stdout.split('\n')
  const server = names.find((line) => line.endsWith('/WindowServer'))
  const pids = {
    app: app.connections['preview-motion-ready'].appPid,
    backend: app.connections['backend-ready'].pid,
    windowServer: Number(server?.trim().split(/\s+/)[0])
  }
  const known = Object.entries(pids).filter(([, pid]) => Number.isSafeInteger(pid) && pid > 1)
  const rows = []
  for (const [tab, on] of [
    ['studio', false],
    ['studio', true],
    ['library', false],
    ['library', true]
  ]) {
    await command('open-tab', { tab })
    await set({ on })
    if (on) await lights(15000)
    await sleep(3000)
    const start = cpuSeconds(known.map(([, pid]) => pid))
    await sleep(PHASE_MS)
    const end = cpuSeconds(known.map(([, pid]) => pid))
    const share = known.map(([name, pid]) => [
      name,
      Number((((end[pid] - start[pid]) / (PHASE_MS / 1000)) * 100).toFixed(1))
    ])
    rows.push({ tab, on, ...Object.fromEntries(share) })
  }
  return { way: 'cost', rows, pass: true, failures: [] }
}

async function main() {
  if (process.platform !== 'darwin') {
    console.log(`SKIP ${NAME}: macOS only (ScreenCaptureKit)`)
    return
  }
  const agreed = process.env.VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN ?? ''
  const named = /^(virtual|main|screen:screencapturekit:\d+)$/.test(agreed)
  if (process.env.VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED !== '1' || !named) {
    console.error(
      `${NAME} records a screen under a moving test picture: attended only. Set VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 and VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=virtual (a display made for the run), or main or screen:screencapturekit:<display id> for a real screen its owner agreed to (docs/gpui/blind-spots-check.md).`
    )
    process.exitCode = 1
    return
  }
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
      join(tmpdir(), `videorc-blind-spots-capture-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  const costs = process.env.VIDEORC_BLIND_SPOTS_CAPTURE_COST === '1'
  const ways = costs ? ['cost'] : waysOf(process.env.VIDEORC_BLIND_SPOTS_CAPTURE_ONLY)
  const made = agreed === 'virtual' ? await virtualDisplay(outputDirectory) : null
  try {
    await run({ agreed: made?.screen ?? agreed, ways, costs, outputDirectory })
  } finally {
    made?.close()
  }
}

async function run({ agreed, ways, costs, outputDirectory }) {
  const display = await displayOf(agreed)
  const screenId = `screen:screencapturekit:${display.id}`
  const dry = process.env.VIDEORC_BLIND_SPOTS_CAPTURE_DRY === '1'
  const what =
    dry || costs
      ? 'nothing is recorded'
      : `${ways.length} clips of about six seconds, deleted once read`
  console.log(`${what}: ${agreed} is ${screenId}, ${display.width}x${display.height}`)
  const results = []
  for (const way of ways) {
    const result = await pass({
      way,
      dry,
      screenId,
      display,
      outputDirectory,
      ffmpeg: process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg',
      ffprobe: process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
    })
    if (result.skip) {
      console.log(`SKIP ${NAME}: ${result.skip}.`)
      return
    }
    results.push(result)
    if (result.rows) {
      for (const row of result.rows) console.log(`COST ${JSON.stringify(row)}`)
      continue
    }
    console.log(
      result.dry
        ? `DRY ${result.pass ? 'good' : 'FAIL'} ${way}: the outline's window over the test picture; nothing was captured`
        : `${result.pass ? 'PASS' : 'FAIL'} ${way}: ${result.screen ? `Screen file worst ${result.screen.worst} in ${result.screen.frames} frames, the app said ${result.expected}; ` : ''}finished video worst ${result.finished.worst} in ${result.finished.frames} frames`
    )
    for (const failure of result.failures) console.log(`  - ${failure}`)
    // A control that sees nothing makes the others worthless: record no more.
    if (way === 'control' && !result.pass) break
  }
  const report = join(outputDirectory, 'blind-spots-capture.json')
  writeFileSync(report, JSON.stringify(results, null, 2))
  console.log(`report ${report}`)
  if (results.some((result) => !result.pass)) process.exitCode = 1
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => {
    console.error(error?.stack ?? String(error))
    process.exitCode = 1
  })
}
