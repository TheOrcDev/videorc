#!/usr/bin/env node
// Notes never shows in Videorc's own capture, in the GPUI app, also in the
// moments its window comes onto the captured screen.
//
//   VIDEORC_NOTES_CAPTURE_ATTENDED=1 \
//   VIDEORC_NOTES_CAPTURE_SCREEN=screen:screencapturekit:<display id> \
//   pnpm smoke:notes-capture
//
// ATTENDED ONLY. ScreenCaptureKit has no test display: this records a real
// screen of this Mac for a few seconds per pass, so it refuses to run without
// both, and never picks a screen itself. What it records is a moving test picture
// it lays over that screen (16 px of the desktop, the menu bar and the Dock
// can show at the edges), and a test note in a marker colour. The app runs a
// debug build on an isolated profile: never the streamer's notes, and no
// camera or microphone. Recordings are deleted once read, unless
// VIDEORC_NOTES_CAPTURE_KEEP=1.
//
// Two ways Notes comes onto the screen, each recorded twice:
//
// - opened: Notes is opened during the recording.
// - restored: Notes is minimized when the recording starts, then restored.
//
// The first recording of each must hold Notes in no frame at all (every
// frame is read), and the picture must be moving again at the end. The second
// is the negative control (VIDEORC_NOTES_NO_EXCLUSION=1): Notes is never
// named to the capture and must be found, or the check proves nothing.
//
// In all four, Notes' own sharing type stays readable
// (VIDEORC_NOTES_CAPTURABLE=1): on a macOS that keeps `sharingType = .none`
// out of ScreenCaptureKit, Notes would be hidden with or without the filter.
// The window list must hold the test picture over the whole screen before that
// screen is captured, and Notes in front of it before anything is recorded; if
// not, the check stops there. VIDEORC_NOTES_CAPTURE_DRY=1 does the four passes
// with no capture and no recording, to check only that.
//
// The recording, the livestream, Clips and the Preview all read the one
// capture source this judges. A third way, coming back from another Space,
// has no API: the steps by hand are in docs/gpui/notes-capture-check.md.

import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import {
  coverFailures,
  judgeNotesPass,
  notesInSightFailures,
  readFrames,
  sharingTypeFailures
} from './lib/notes-capture.mjs'
import {
  launchScreenMotionStimulus,
  stimulusWindowOptionsForSource,
  stopScreenMotionStimulus
} from './lib/screen-motion-stimulus.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const SAMPLE = { width: 320, height: 180 }
const BEFORE_MS = 1500
const AFTER_MS = 3500

function frameBytes(file, ffmpeg) {
  const { width, height } = SAMPLE
  const run = spawnSync(
    ffmpeg,
    // Every frame (no fps filter): a leak can be one frame long.
    ['-v', 'error', '-i', file, '-vf', `scale=${width}:${height}`, '-fps_mode', 'passthrough']
      // prettier-ignore
      .concat(['-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']),
    { maxBuffer: 1024 * 1024 * 1024 }
  )
  if (run.status !== 0) throw new Error(`ffmpeg could not read ${file}: ${run.stderr}`)
  return run.stdout
}

/** The windows on every screen, front to back: numbers, layers and frames, no picture. */
function windowsOnScreen() {
  const source = `
import CoreGraphics
import Foundation
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let windows: [[String: Any]] = list.map { info in
  let bounds = info[kCGWindowBounds as String] as? [String: Any] ?? [:]
  return [
    "id": info[kCGWindowNumber as String] ?? 0,
    "layer": info[kCGWindowLayer as String] ?? 0,
    "x": bounds["X"] ?? 0,
    "y": bounds["Y"] ?? 0,
    "width": bounds["Width"] ?? 0,
    "height": bounds["Height"] ?? 0
  ]
}
print(String(data: try! JSONSerialization.data(withJSONObject: windows), encoding: .utf8)!)
`
  const run = spawnSync('swift', ['-e', source], { encoding: 'utf8', timeout: 60000 })
  if (run.status !== 0)
    throw new Error(`the window list could not be read: ${run.error?.message ?? run.stderr}`)
  return JSON.parse(run.stdout)
}

/** Asks again for a moment: a window just placed can be a step behind. */
async function settled(failuresNow) {
  const until = Date.now() + 3000
  let failures = failuresNow()
  while (failures.length > 0 && Date.now() < until) {
    await sleep(250)
    failures = failuresNow()
  }
  return failures
}

async function pass({ way, negative, dry, screenId, outputDirectory, ffmpeg }) {
  const label = `${way}${negative ? '-negative' : ''}`
  const stateDir = join(outputDirectory, label)
  mkdirSync(stateDir, { recursive: true })
  const app = await launchDevApp({
    timeoutMs: 120000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: stateDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_NOTES_SMOKE_MARKER: '1',
      VIDEORC_NOTES_CAPTURABLE: '1',
      ...(negative ? { VIDEORC_NOTES_NO_EXCLUSION: '1' } : {})
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}, timeoutMs = 20000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  let stimulus = null
  try {
    const source = screenId
    const place = stimulusWindowOptionsForSource({ id: source })
    if (!place) throw new Error(`the screen ${source} has no bounds`)
    stimulus = await launchScreenMotionStimulus({
      // All of it said here: no variable may move the cover, shrink it, or
      // have it take a picture of the screen.
      ...place,
      driver: 'native',
      verifyVisible: false,
      outputDirectory: stateDir,
      ffmpegPath: ffmpeg
    })
    const uncovered = await settled(() => coverFailures(windowsOnScreen(), place))
    if (uncovered.length > 0)
      throw new Error(`${label}: the screen was not captured: ${uncovered.join('; ')}`)
    // A dry run never captures the screen.
    if (!dry) {
      await command('select-screen-device', { sourceId: source, settleMs: 0 })
      const until = Date.now() + 15000
      let capture = null
      while (Date.now() < until) {
        capture = (await command('ring-light-state')).capture
        if (capture?.state === 'permission-needed')
          return {
            skip: 'the dev app has no Screen Recording grant (System Settings, Privacy & Security, Screen & System Audio Recording)'
          }
        if (capture?.state === 'live' && capture?.sourceId === source) break
        await sleep(250)
      }
      if (capture?.state !== 'live')
        throw new Error(`no live capture of ${source}: ${JSON.stringify(capture)}`)
    }

    const open = async () => {
      await command('notes-window-open')
      const shown = Date.now() + 5000
      // Placing or raising the window would bring it on screen before the
      // capture knows it: wait until the app itself shows it.
      let state = await command('notes-window-state')
      while (!state.revealed && Date.now() < shown) {
        await sleep(50)
        state = await command('notes-window-state')
      }
      if (!state.revealed) throw new Error('Notes was never shown')
      await command('notes-window-set-bounds', {
        x: place.x + 80,
        y: place.y + 80,
        width: 640,
        height: 420
      })
      // The app raised it above the test picture as it came up (the marker
      // env): or nothing could leak and nothing is proved. Checked again.
      await command('raise-window', { role: 'notes', level: 'screen-saver', focus: false })
      return state
    }
    // Once before, so Notes opens on the captured screen from its first frame
    // (the app remembers the place).
    const first = await open()
    const setupNow = (state) => [
      ...sharingTypeFailures(state.sharingType),
      ...notesInSightFailures(windowsOnScreen(), state.windowId, place)
    ]
    const early = await settled(() => setupNow(first))
    if (early.length > 0)
      throw new Error(`${label}: nothing was recorded, it would prove nothing: ${early.join('; ')}`)
    if (way === 'opened') {
      await command('notes-window-close')
      await sleep(500)
    } else {
      await command('notes-window-set-minimized', { minimized: true })
      await sleep(1500)
    }
    const recording = dry ? null : await command('studio-record', { timeoutMs: 20000 }, 30000)
    await sleep(BEFORE_MS)
    if (way === 'opened') await open()
    else await command('notes-window-set-minimized', { minimized: false })
    await sleep(AFTER_MS)
    const matched = (await command('ring-light-state')).capture?.matchedProtectedWindowIds ?? null
    const notes = await command('notes-window-state')
    if (dry) {
      const failures = setupNow(notes)
      return { label, dry, sharingType: notes.sharingType, pass: failures.length === 0, failures }
    }
    const stopping = await command('studio-stop', { timeoutMs: 30000 }, 40000)
    const setup = setupNow(notes)
    const file = await resolveFinalRecordingPath({
      started: recording.state?.status ?? {},
      stopped: stopping.state?.status ?? {},
      timeoutMs: 60000
    })
    if (!file || !existsSync(file)) throw new Error(`no recording: ${file}`)
    const read = readFrames(frameBytes(file, ffmpeg), SAMPLE)
    if (process.env.VIDEORC_NOTES_CAPTURE_KEEP !== '1') rmSync(file, { force: true })
    const { ratios, ...seen } = read
    return {
      label,
      file,
      notesWindowId: notes.windowId,
      matched,
      sharingType: notes.sharingType,
      ...seen,
      framesWithNotes: ratios.filter((ratio) => ratio >= 0.002).length,
      ...judgeNotesPass({ negative, ...read, notesWindowId: notes.windowId, matched, setup })
    }
  } finally {
    await command('notes-window-close').catch(() => undefined)
    if (stimulus) await stopScreenMotionStimulus(stimulus).catch(() => undefined)
    await app.stop()
  }
}

async function main() {
  if (process.platform !== 'darwin') {
    console.log(
      'SKIP smoke:notes-capture: macOS only (ScreenCaptureKit). Windows hides Notes with content protection, and Linux cannot hide it.'
    )
    return
  }
  if (process.env.VIDEORC_NOTES_CAPTURE_ATTENDED !== '1') {
    console.error(
      'smoke:notes-capture records a real screen of this Mac under a moving test picture: attended only, on a Mac and screen its owner agreed to. Set VIDEORC_NOTES_CAPTURE_ATTENDED=1 to run it.'
    )
    process.exitCode = 1
    return
  }
  const screenId = process.env.VIDEORC_NOTES_CAPTURE_SCREEN ?? ''
  if (!/^screen:screencapturekit:\d+$/.test(screenId)) {
    console.error(
      'smoke:notes-capture never picks a screen itself: name the agreed one with VIDEORC_NOTES_CAPTURE_SCREEN=screen:screencapturekit:<display id> (docs/gpui/notes-capture-check.md says how to list them).'
    )
    process.exitCode = 1
    return
  }
  const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-notes-capture-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  const dry = process.env.VIDEORC_NOTES_CAPTURE_DRY === '1'
  const results = []
  for (const way of ['opened', 'restored']) {
    for (const negative of [false, true]) {
      const result = await pass({
        way,
        negative,
        dry,
        screenId,
        outputDirectory,
        ffmpeg
      })
      if (result.skip) {
        console.log(`SKIP smoke:notes-capture: ${result.skip}.`)
        return
      }
      if (result.dry) {
        results.push(result)
        console.log(
          result.pass
            ? `DRY ${result.label}: Notes is in front of the test picture, sharing type ${result.sharingType}; the screen was not captured`
            : `DRY FAIL ${result.label}: ${result.failures.join('; ')}`
        )
        continue
      }
      results.push(result)
      console.log(
        `${result.pass ? 'PASS' : 'FAIL'} ${result.label}: ${result.framesWithNotes} of ${result.frames} frames show Notes, worst ${result.worst}, ${result.moving} moving at the end`
      )
      for (const failure of result.failures) console.log(`  - ${failure}`)
    }
  }
  if (dry && results.every((result) => result.pass))
    console.log('DRY good in all four passes: nothing was captured or recorded')
  const report = join(outputDirectory, 'notes-capture.json')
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
