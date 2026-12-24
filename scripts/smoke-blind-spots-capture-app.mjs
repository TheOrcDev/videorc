#!/usr/bin/env node
// The blind spots outline (plan 283) never shows in Videorc's own capture, in
// the GPUI app on macOS, and lies exactly where the camera is.
//
//   VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 \
//   VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=main \
//   pnpm smoke:blind-spots-capture
//
// ATTENDED ONLY, as smoke:notes-capture: it refuses to run without both
// variables and never picks a screen itself. What it shares is agreed first:
//
// - `main` (the screen with the menu bar) or screen:screencapturekit:<id>
//   records that whole screen. A person's screen needs its owner's yes for
//   that run; a hosted runner's belongs to nobody. A moving test picture is
//   laid over it first (the menu bar, the Dock and 16 px at the edges can
//   show).
// - `window` shares a test window of its own and records nothing: the CPU time
//   with the outline off and on, pictures of Videorc's own window, and what the
//   outline's window says about being shared.
//
// Until the agreed source is picked, no scene names a display, and every scene
// is read back before the layout, the outline and Record. A debug build, an
// isolated profile, the fixture camera and no microphone.
//
// Exactly one clip per pass, of about six seconds: a clip is stopped at
// MAX_CLIP_MS whatever happens and never tried again. As a pass ends, also when
// it failed, its clip, the separate files and its whole profile (which holds
// the Library's pictures) are deleted.
//
// The outline is drawn as a solid block in a marker colour: a thin line blurs
// away in H.264. It lies under the camera, which is round here: a leak shows at
// its corners in the finished video, and whole in the separate Screen file. The
// check reads every frame of both. The test picture carries the time it was
// drawn, so only pictures drawn while the outline was lit count as proof. Its
// window keeps a readable sharing type in every pass, so that only Videorc's
// own filter can keep it out.
//
// - control: turned on, and never named to the capture. It must be found in
//   the Screen file, as big as the app said, and only around the camera in the
//   finished video; or the check proves nothing.
// - on: turned on and lit while nothing records, then Record. Before that it
//   is followed on another page, where no compositor runs.
// - during: turned on in the middle of the recording.
// - look10, look3: shown for a moment in the middle of the recording.
// - grab: the fallback that records the screen through FFmpeg, which can leave
//   no window out. A 4K 60 fps recording takes it, and this is one. Lit before
//   Record, the outline must be dark in the recording and come back after it. FFmpeg picks a screen by
//   its place in a list, so this runs only where there is one screen.
// - refused: the same, with an app that never says its outline is dark. Record
//   must be refused, in words that say what to do, and nothing is recorded.
//
// VIDEORC_BLIND_SPOTS_CAPTURE_ONLY=on,look3 runs some passes, always after the
// control. VIDEORC_BLIND_SPOTS_CAPTURE_DRY=1 stops before the screen is
// captured: it only checks the test picture's place in the window list.

import { execFile, spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { promisify } from 'node:util'

import { launchDevApp } from './lib/app-launcher.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'
import {
  BLIND_SPOTS_MARKER,
  PICTURE_CLOCK,
  PICTURE_LEVEL,
  QUIET_CAMERA,
  drawnAt,
  expectedShare,
  grabFailures,
  judgeBlindSpotsPass,
  judgeGrabPass,
  judgeRefusedPass,
  litSpans,
  picturesWithin,
  placeFailures,
  samePlace,
  startPatiently,
  strangeSources,
  takeFiles,
  uncoveredShare,
  waysOf,
  windowFailures
} from './lib/blind-spots-capture.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { coverFailures, readFrames } from './lib/notes-capture.mjs'
import {
  launchScreenMotionStimulus,
  stimulusWindowOptionsFromDisplayBounds,
  stopScreenMotionStimulus
} from './lib/screen-motion-stimulus.mjs'
import { takeSiblingPaths } from './lib/separate-source-take-gates.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'

/** The quality whose recording FFmpeg grabs the screen for, set as Output does. */
const GRAB_VIDEO = {
  preset: 'record-4k60-experimental',
  width: 3840,
  height: 2160,
  fps: 60,
  bitrateKbps: 50000
}
const SAMPLE = { width: 320, height: 180 }
const BEFORE_MS = 1500
/** Longer than this to light up, and the clip is over. */
const LIGHT_MS = 2000
/**
 * Every wait four times as long, starts tried again, no pass ending the others
 * and a Screen file that may end early: for a slow hosted Mac whose screen
 * belongs to nobody.
 */
const SLOW = process.env.VIDEORC_BLIND_SPOTS_CAPTURE_SLOW === '1'
const PATIENCE = SLOW ? 4 : 1
const AFTER_MS = 3000 * (SLOW ? 2 : 1)
/** A slow hosted Mac draws under one new picture a second at 4K 60, and ten are needed. */
const GRAB_AFTER_MS = 3000 * (SLOW ? 6 : 1)
/** The owner agrees to clips of about six seconds. */
const MAX_CLIP_MS = 7500 * PATIENCE
const NAME = 'smoke:blind-spots-capture'
const wait = promisify(execFile)

/** Every frame's share of the marker, and when its picture was drawn. */
function framesOf(file, ffmpeg, shown) {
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
  const read = readFrames(run.stdout, { ...SAMPLE, marker: BLIND_SPOTS_MARKER })
  const size = width * height * 3
  const drawn = Array.from({ length: read.frames }, (_, at) =>
    drawnAt(run.stdout.subarray(at * size, (at + 1) * size), SAMPLE, shown)
  )
  return { ...read, drawn }
}

/** What a report holds of a file: numbers, never a picture. */
const summary = ({ ratios: _ratios, drawn, moving: _moving, ...read }) => ({
  ...read,
  readable: drawn.filter((at) => at !== null).length,
  pictures: new Set(drawn.filter((at) => at !== null)).size
})

/**
 * Asks whether the outline is lit, again and again, until told to stop. Every
 * step is kept, not only lit and dark: after lost events the app forgets all it
 * knew and asks again, and a filter without the window looks different.
 */
function watchLight(state) {
  const answers = []
  let last = null
  let watching = true
  const watched = (async () => {
    while (watching) {
      const asked = Date.now()
      const now = await state().catch(() => null)
      const lit = now?.lit === true
      if (lit) last = now
      answers.push({ asked, answered: Date.now(), lit, knew: knewOf(now) })
      await sleep(100)
    }
  })()
  return async () => {
    watching = false
    await watched
    const steps = answers.map(({ asked, lit, knew }) => ({
      atMs: asked - answers[0].asked,
      lit,
      ...knew
    }))
    const facts = ({ atMs: _atMs, ...rest }) => JSON.stringify(rest)
    const changes = steps.filter((step, at) => at === 0 || facts(step) !== facts(steps[at - 1]))
    return { spans: litSpans(answers), changes, last }
  }
}

/** What decides the light, as the app knew it. */
const knewOf = (now) =>
  now && {
    line: now.line,
    live: now.capture?.live,
    sourceId: now.capture?.sourceId,
    leftOut: now.capture?.leftOut,
    window: now.window?.windowNumber,
    following: now.status?.enabled,
    spots: now.status?.spots?.length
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

const WINDOWS_ON_SCREEN = `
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
`

let windowLister = null
/** Compiled once: `swift -e` can take longer than a three second look. */
async function buildWindowLister(directory) {
  const source = join(directory, 'windows-on-screen.swift')
  const program = join(directory, 'windows-on-screen')
  writeFileSync(source, WINDOWS_ON_SCREEN)
  await wait('swiftc', ['-O', source, '-o', program], { timeout: 180000 })
  rmSync(source)
  windowLister = program
}

/** The windows on every screen, front to back: numbers and frames, no picture. */
const windowsOnScreen = async () => JSON.parse((await wait(windowLister, [])).stdout)

/** The test window of `window`: like any app's, and it holds still. */
const TEST_WINDOW = { x: 160, y: 160, width: 1280, height: 720 }

const sameFrame = (place) => (window) =>
  ['x', 'y', 'width', 'height'].every((side) => Math.abs(window[side] - place[side]) < 1)

/** What FFmpeg can record; asking for the list always ends in an error. */
const ffmpegDevices = (ffmpeg) =>
  wait(ffmpeg, ['-hide_banner', '-f', 'avfoundation', '-list_devices', 'true', '-i', '']).then(
    ({ stderr }) => stderr,
    ({ stderr }) => stderr ?? ''
  )

const commandLines = async () =>
  (await wait('ps', ['-axww', '-o', 'command='], { maxBuffer: 1 << 26 })).stdout.split('\n')

const screenCount = async () =>
  (
    await swift(`
import CoreGraphics
var count: UInt32 = 0
CGGetActiveDisplayList(0, nil, &count)
print("{\\"count\\": \\(count)}")
`)
  ).count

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
print("{\\"id\\": \\(id), \\"x\\": \\(bounds.origin.x), \\"y\\": \\(bounds.origin.y), \\"width\\": \\(bounds.width), \\"height\\": \\(bounds.height)}")
`)

async function until(what, read, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs * PATIENCE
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
  const grab = way === 'grab' || way === 'refused'
  const testWindow = screenId === null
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
      VIDEORC_SMOKE_NO_DISPLAY: '1',
      // `cost` runs it as it ships.
      ...(testWindow ? {} : { VIDEORC_BLIND_SPOTS_MARKER: '1' }),
      ...(way === 'cost' ? {} : { VIDEORC_BLIND_SPOTS_READABLE: '1' }),
      ...(negative ? { VIDEORC_BLIND_SPOTS_NO_EXCLUSION: '1' } : {}),
      ...(way === 'refused' ? { VIDEORC_BLIND_SPOTS_NO_ANSWER: '1' } : {})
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
  const onlyShares = async (sourceId) => {
    const strange = strangeSources(await command('studio-scenes-state'), sourceId)
    if (strange.length > 0) throw new Error(`${way}: a scene shows ${strange.join(', ')}: stopped`)
  }
  const record = () =>
    startPatiently(
      () => command('studio-record', { timeoutMs: 20000 * PATIENCE }, 30000 * PATIENCE),
      { tries: SLOW ? 5 : 1, pause: () => sleep(2000) }
    )
  let stimulus = null
  const takes = []
  let clipEnds = null
  let light = null
  let backend = null
  // Clips is on by default, keeps the backend drawing on every page and starts
  // by itself some seconds after the first picture: a test window's run says
  // which way it is. The ring's few seconds go with the profile.
  const clips = async (armed) => {
    await command('studio-replay-buffer', { armed, seconds: 10 })
    const wanted = armed ? 'on' : 'off'
    await until(
      `Clips to be ${wanted}`,
      async () => (await request(backend, 20000, 'replay.status', {})).state === wanted,
      30000
    )
    await sleep(3000)
  }
  try {
    await onlyShares(null)
    const place = testWindow ? TEST_WINDOW : stimulusWindowOptionsFromDisplayBounds(display)
    if (!place) throw new Error(`the screen ${screenId} has no bounds`)
    stimulus = await launchScreenMotionStimulus({
      ...place,
      driver: 'native',
      level: testWindow ? 0 : PICTURE_LEVEL,
      freeze: testWindow,
      withoutMagenta: true,
      clock: testWindow ? null : PICTURE_CLOCK,
      verifyVisible: false,
      outputDirectory: stateDir,
      ffmpegPath: ffmpeg
    })
    const picture = await until('the test picture', async () => {
      const windows = await windowsOnScreen()
      return coverFailures(windows, place).length === 0 && windows.find(sameFrame(place))
    }).catch(() => {
      throw new Error(`${way}: the test picture is not where it should be: nothing was captured`)
    })
    const sourceId = screenId ?? `window:screencapturekit:${picture.id}`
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

    // The test window opened after the app: it lists its windows again only when
    // someone asks, a person by opening the Screen picker.
    if (testWindow) {
      backend = await connectBackend(app.connections['backend-ready'], 20000)
      await until('the test window to be listed', async () =>
        (await request(backend, 20000, 'devices.list', {})).devices.some(
          ({ id, status }) => id === sourceId && status === 'available'
        )
      )
    }
    // The source before anything else: only then may a scene show something.
    await command('select-screen-device', { sourceId, settleMs: 0 })
    await onlyShares(sourceId)
    await configure({
      // FFmpeg's own grab records one file.
      separateSourceRecordings: { enabled: !grab, keepCombined: true },
      ...(grab ? { video: GRAB_VIDEO } : {}),
      // The marker fills the camera's box: it would show around a round one.
      layout: {
        cameraShape: testWindow ? 'rectangle' : 'circle',
        cameraSize: testWindow ? 'medium' : 'large',
        cameraFit: 'fill',
        // The Screen file is fitted the same way, whole.
        horizontalScreenFraming: 'fit'
      }
    })
    await command('select-layout-preset', { preset: 'screen-camera' })
    await command('select-camera-device', { cameraId: FIXTURE_CAMERA_ID, settleMs: 0 })
    const live = await until('a live capture of the screen', async () => {
      const { capture } = await command('ring-light-state')
      if (capture?.state === 'permission-needed') return { skip: true }
      return capture?.state === 'live' && capture?.sourceId === sourceId ? capture : null
    })
    if (live.skip)
      return {
        skip: 'the dev app has no Screen Recording grant (System Settings, Privacy & Security, Screen & System Audio Recording)'
      }
    await onlyShares(sourceId)
    if (way === 'cost') return await cost({ app, command, clips, set, lights, state })
    if (way === 'look')
      return await look({
        command,
        clips,
        set,
        lights,
        state,
        picture,
        outputDirectory,
        ffmpeg,
        ffprobe
      })
    const before = ['control', 'on', 'grab', 'refused'].includes(way)
    let idle = null
    if (before) {
      await set({ on: true })
      idle = await lights(15000)
    }
    if (way === 'on') await followsElsewhere({ command, state, idle })
    if (!before && (await state()).lit)
      throw new Error(`${way}: the outline is lit before its turn`)

    await onlyShares(sourceId)
    if (way === 'refused') {
      const answer = await record().then(
        (started) => {
          takes.push(started.state?.status?.outputPath)
          return null
        },
        (error) => String(error.message)
      )
      if (answer === null) await command('studio-stop', { timeoutMs: 30000 }, 40000)
      const after = await lights(10000)
      await sleep(500)
      copyFileSync(
        (await command('capture-page', { name: 'refused' })).file,
        join(outputDirectory, 'refused.png')
      )
      return { way, answer, ...judgeRefusedPass({ answer, after }) }
    }
    const screens = grab ? await ffmpegDevices(ffmpeg) : ''
    const recording = await record()
    takes.push(recording.state?.status?.outputPath)
    clipEnds = setTimeout(() => {
      command('studio-stop', { timeoutMs: 5000 }).catch(() => app.stop())
    }, MAX_CLIP_MS)
    const shown = { display, place, nearMs: Date.now() }
    light = watchLight(state)
    await sleep(BEFORE_MS)
    if (way === 'during') await set({ on: true })
    if (way.startsWith('look')) await set({ [way]: true })
    const lit = grab ? await state() : await lights(LIGHT_MS)
    const after = grab ? GRAB_AFTER_MS : way === 'look3' ? 0 : AFTER_MS
    const [windows] = await Promise.all([windowsOnScreen(), sleep(after)])
    const now = await state()
    const setup = grab
      ? [...coverFailures(windows, place), ...grabFailures(await commandLines(), screens)]
      : []
    if (way === 'look3') {
      await until('the outline to go by itself', async () => !(await state()).lit, 4000)
      await sleep(500)
    }
    const { spans, changes, last: lastLit } = await light()
    const last = grab ? now : lastLit
    if (!grab) setup.push(...windowFailures(lit, windows, place, last))
    else if (lastLit) setup.push('the outline was lit while FFmpeg grabbed the screen')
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
      const finished = framesOf(finishedPath, ffmpeg, shown)
      const read = summary(finished)
      const size = sizeOf(finishedPath, ffprobe)
      return {
        way,
        finished: read,
        changes,
        window: last.window,
        size,
        ...judgeGrabPass({ finished, pictures: read.pictures, last, size, setup })
      }
    }
    const files = takeSiblingPaths(finishedPath)
    // The app exports the finished video first and the separate files after it
    // (0.1 to 0.2 s, measured): there, and whole enough to read.
    const video = await until(
      `the Screen file ${files.screen}`,
      async () => existsSync(files.screen) && sizeOf(files.screen, ffprobe),
      60000
    )
    const [screen, finished] = [files.screen, files.combined].map((file) =>
      framesOf(file, ffmpeg, shown)
    )
    const expected = expectedShare(last?.status?.spots, display, video)
    const around = uncoveredShare(last?.status?.spots, display, sizeOf(files.combined, ffprobe))
    const litFrames = {
      screen: picturesWithin(screen.drawn, spans),
      finished: picturesWithin(finished.drawn, spans)
    }
    return {
      way,
      screen: summary(screen),
      finished: summary(finished),
      litFrames,
      expected,
      around,
      changes,
      window: last?.window,
      ...judgeBlindSpotsPass({
        negative,
        screen,
        finished,
        litFrames,
        expected,
        around,
        mayEnd: SLOW,
        windowNumber: last?.window?.windowNumber,
        leftOut: last?.capture?.leftOut,
        setup
      })
    }
  } finally {
    clearTimeout(clipEnds)
    backend?.close()
    await light?.()
    await app.stop().catch((error) => console.error(`stopping the app: ${error?.message}`))
    // The test picture goes last: it covers the screen until nothing captures.
    if (stimulus) await stopScreenMotionStimulus(stimulus).catch(() => undefined)
    for (const file of takes.flatMap(takeFiles)) rmSync(file, { force: true })
    rmSync(stateDir, { recursive: true, force: true })
  }
}

/**
 * On another page the Preview rests, and without Clips no compositor runs. The
 * outline stays, and still follows a changed layout. The layout changes the way
 * a streamer changes it: a stored setup alone is not taken while Clips runs.
 */
async function followsElsewhere({ command, state, idle }) {
  const spotOf = (now) => now?.status?.spots?.[0]?.covered
  const seen = (now) => `${now?.lit ? 'lit' : 'dark'} at ${JSON.stringify(spotOf(now) ?? null)}`
  await command('open-tab', { tab: 'library' })
  // Longer than the Preview takes to rest (REST_AFTER, 1 s).
  await sleep(2500)
  const resting = await state()
  if (!resting.lit || !samePlace(spotOf(resting), spotOf(idle)))
    throw new Error(`on: on another page the outline is ${seen(resting)}, it was ${seen(idle)}`)
  const corner = async (cameraCorner) => {
    await command('studio-scene-layout', { patch: { cameraCorner } })
    let last = null
    return until('the outline to follow the camera', async () => {
      last = await state()
      const back = samePlace(spotOf(last), spotOf(idle))
      return last.lit && spotOf(last) && back === (cameraCorner === 'bottom-right')
    }).catch((error) => {
      throw new Error(
        `on: ${error.message} to ${cameraCorner}: ${seen(last)}, at first ${seen(idle)}`
      )
    })
  }
  await corner('top-left')
  await corner('bottom-right')
  await command('open-tab', { tab: 'studio' })
  await sleep(1500)
}

/**
 * A still window shared, outline off and on, twice in turn: what a second "off"
 * costs beside the first says how much of a difference is only noise.
 */
async function cost({ app, command, clips, set, lights, state }) {
  const PHASE_MS = 10000
  const names = spawnSync('ps', ['-axo', 'pid=,comm='], { encoding: 'utf8' }).stdout.split('\n')
  const server = names.find((line) => line.endsWith('/WindowServer'))
  const pids = {
    app: app.connections['preview-motion-ready'].appPid,
    backend: app.connections['backend-ready'].pid,
    windowServer: Number(server?.trim().split(/\s+/)[0])
  }
  const known = Object.entries(pids).filter(([, pid]) => Number.isSafeInteger(pid) && pid > 1)
  const rows = []
  let sharing = null
  const turns = [
    [false, 'studio'],
    [false, 'library'],
    [true, 'studio']
  ].flatMap(([armed, tab]) => [false, true, false, true].map((on) => [armed, tab, on]))
  let running = null
  for (const [armed, tab, on] of turns) {
    if (armed !== running) await clips(armed)
    running = armed
    await command('open-tab', { tab })
    await set({ on })
    if (on) await lights(15000)
    sharing = (await state()).window?.sharingType ?? sharing
    await sleep(3000)
    const start = cpuSeconds(known.map(([, pid]) => pid))
    await sleep(PHASE_MS)
    const end = cpuSeconds(known.map(([, pid]) => pid))
    const share = known.map(([name, pid]) => [
      name,
      Number((((end[pid] - start[pid]) / (PHASE_MS / 1000)) * 100).toFixed(1))
    ])
    rows.push({ clips: armed, tab, on, ...Object.fromEntries(share) })
  }
  const failures =
    sharing === 'none' ? [] : [`the outline's window says it can be shared: ${sharing}`]
  return { way: 'cost', rows, sharing, pass: failures.length === 0, failures }
}

/**
 * Pictures of Videorc's own window with the popover open, and of the outline
 * over the test window: each window alone, by its number, then laid over each
 * other. Never a piece of the screen.
 */
async function look(tools) {
  const { command, clips, set, lights, state, picture, outputDirectory, ffmpeg, ffprobe } = tools
  const page = async (name) => {
    const { file } = await command('capture-page', { name })
    copyFileSync(file, join(outputDirectory, `${name}.png`))
  }
  const dark = () => until('the outline to go', async () => !(await state()).lit, 12000)
  await command('open-tab', { tab: 'studio' })
  for (const theme of ['dark', 'light']) {
    await command('ui-appearance', { theme })
    await set({ on: false })
    await dark()
    await sleep(800)
    await command('ui-click', { id: 'blind-spots-settings-button' })
    await sleep(800)
    await page(`${theme}-choices`)
    await command('ui-click', { id: 'blind-spots-look-long' })
    await lights(3000)
    await sleep(400)
    await page(`${theme}-10-seconds`)
    await command('ui-click', { id: 'blind-spots-switch' })
    const lit = await lights(3000)
    await sleep(400)
    await page(`${theme}-turned-on`)
    if (theme === 'dark') {
      const number = lit.window.windowNumber
      const outline = (await windowsOnScreen()).find(({ id }) => id === number)
      const [under, over] = ['test-window', 'outline'].map((name) =>
        join(outputDirectory, `${name}.png`)
      )
      const alone = (id, file) => wait('/usr/sbin/screencapture', ['-x', '-o', `-l${id}`, file])
      await alone(picture.id, under)
      await alone(number, over)
      const size = sizeOf(under, ffprobe)
      if (!size) throw new Error(`look: ${ffprobe} could not read the picture of the test window`)
      const scale = size.width / picture.width
      const at = [outline.x - picture.x, outline.y - picture.y].map((side) =>
        Math.round(side * scale)
      )
      const both = join(outputDirectory, 'outline-over-the-test-window.png')
      const filter = `overlay=${at.join(':')}`
      await wait(ffmpeg, [
        '-v',
        'error',
        '-y',
        '-i',
        under,
        '-i',
        over,
        '-filter_complex',
        filter,
        both
      ])
    }
    await command('ui-key', { key: 'Escape' })
    await sleep(300)
  }
  // A look must not turn off what is on, and alone it must end.
  const failures = []
  await set({ look3: true })
  await sleep(4500)
  const idle = await state()
  if (!idle.lit) failures.push('a look turned it off')
  else
    for (const armed of [false, true]) {
      await clips(armed)
      await followsElsewhere({ ...tools, idle })
    }
  await set({ on: false })
  await dark()
  await set({ look3: true })
  await lights(3000)
  await dark()
  // A capture runs on under a scene that shows no screen: the looks are off
  // there, and the line says why (#3377's check on Windows found them on).
  const offered = (can) =>
    until(`the looks to be ${can ? 'offered' : 'greyed out'}`, async () => {
      const now = await state()
      return now.canLook === can && now.line.startsWith('Show a screen') !== can
    })
  await offered(true)
  await command('select-layout-preset', { preset: 'camera-only' })
  await offered(false)
  await command('select-layout-preset', { preset: 'screen-camera' })
  await offered(true)
  return { way: 'look', pass: failures.length === 0, failures }
}

const dryLine = ({ way, pass }) =>
  `DRY ${pass ? 'good' : 'FAIL'} ${way}: the outline's window over the test picture; nothing was captured`

function passLine({ way, pass, screen, finished, litFrames, expected, around, answer, sharing }) {
  const said = [
    screen &&
      `Screen file worst ${screen.worst} in ${screen.frames} frames (${litFrames.screen} pictures drawn while lit), a leak covers ${expected}`,
    finished &&
      `finished video worst ${finished.worst} in ${finished.frames} frames (${litFrames ? `${litFrames.finished} pictures drawn while lit), a leak covers ${around}` : `${finished.pictures} pictures of the screen)`}`,
    sharing && `the outline's window is shared: ${sharing}`,
    answer
  ]
  return `${pass ? 'PASS' : 'FAIL'} ${way}: ${said.filter(Boolean).join('; ') || 'pictures taken'}`
}

async function main() {
  if (process.platform !== 'darwin') {
    console.log(`SKIP ${NAME}: macOS only (ScreenCaptureKit)`)
    return
  }
  const agreed = process.env.VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN ?? ''
  const named = /^(window|main|screen:screencapturekit:\d+)$/.test(agreed)
  if (process.env.VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED !== '1' || !named) {
    console.error(
      `${NAME} records a screen under a moving test picture: attended only. Set VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 and VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=window (a test window; no file is kept), or main or screen:screencapturekit:<display id> for a screen its owner agreed to (docs/gpui/blind-spots-check.md).`
    )
    process.exitCode = 1
    return
  }
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
      join(tmpdir(), `videorc-blind-spots-capture-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  const testWindow = agreed === 'window'
  const ways = testWindow ? ['cost', 'look'] : waysOf(process.env.VIDEORC_BLIND_SPOTS_CAPTURE_ONLY)
  if ((ways.includes('grab') || ways.includes('refused')) && (await screenCount()) !== 1)
    throw new Error(
      'FFmpeg picks a screen by its place in a list, so with more than one the grab and refused passes could record another. Name the other passes in VIDEORC_BLIND_SPOTS_CAPTURE_ONLY.'
    )
  const display = testWindow ? null : await displayOf(agreed)
  const screenId = testWindow ? null : `screen:screencapturekit:${display.id}`
  // The test window's run records nothing as it is: there is nothing to try first.
  const dry = !testWindow && process.env.VIDEORC_BLIND_SPOTS_CAPTURE_DRY === '1'
  console.log(
    testWindow
      ? 'no screen is captured and no file is kept: a test window is shared'
      : `${dry ? 'nothing is recorded' : `at most ${ways.length} clips of ${SLOW ? 'up to 30' : 'about six'} seconds, deleted once read`}: ${agreed} is ${screenId}, ${display.width}x${display.height}`
  )
  await buildWindowLister(outputDirectory)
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
    }).catch((error) => {
      if (!SLOW && !testWindow) throw error
      return { way, dry, pass: false, failures: [String(error?.message ?? error)] }
    })
    if (result.skip) {
      console.log(`SKIP ${NAME}: ${result.skip}.`)
      return
    }
    results.push(result)
    for (const row of result.rows ?? []) console.log(`COST ${JSON.stringify(row)}`)
    console.log(result.dry ? dryLine(result) : passLine(result))
    for (const failure of result.failures) console.log(`  - ${failure}`)
    if (result.changes) console.log(`  light: ${JSON.stringify(result.changes)}`)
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
