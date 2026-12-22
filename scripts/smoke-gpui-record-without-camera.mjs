// W50 (owner, 2026-12-21): "I should be able to record as well if my camera
// is turned off. Sometimes I want to just make a voice, not a video."
//
//   pnpm smoke:gpui-record-without-camera
//
// Drives the GPUI app (debug build, isolated profile) through the Studio's
// Record button the way a person presses it, and checks:
//
// (a) Camera off with a screen on a Screen + Camera scene: Record is enabled
//     with no blocked line, a take starts and stops, and the file has a
//     picture and sound. The lab has no screen portal, so the test pattern
//     stands in for the screen (the start gate treats it as one).
// (b) Camera off and Screen None, with a microphone: Record is enabled (Go
//     Live says why it waits), the take records the microphone (a tone is
//     injected into the debug synthetic microphone) over a still picture,
//     and the Library lists it as a voice take ("Voice only", a waveform).
// (c) Camera, screen and microphone all off: Record says there is nothing to
//     record.
// (d) A voice take the dev fixture camera joins while it records: the Library
//     names the camera, not "Voice only", and the quality check finds no
//     fault in the still opening.
// (e) (b) on a computer with no camera: Screen None and no camera in use, with
//     nobody having picked Off for one (blocked in 0.39.11). Record is enabled
//     and the take is a voice take.
//
// `VIDEORC_W50_REPORT_ONLY=1` prints what happens instead of failing, for a
// run against a build without the change (the "before" evidence).
// Screenshots land in VIDEORC_SMOKE_OUTPUT_DIR (`capture-page`), and a
// `w50-report.json` beside them. It never goes live and opens no real device.

import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { mkdtemp } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { nodeWords } from './lib/gpui-studio-smoke.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 180000)
const takeMs = Number(process.env.VIDEORC_W50_TAKE_MS ?? 4000)
const reportOnly = process.env.VIDEORC_W50_REPORT_ONLY === '1'
// The debug backend's synthetic microphone (`VIDEORC_CAPTION_CONTRACT_TEST`),
// silent until `audio.test.inject-pcm`; a fixture, never a real device.
const SYNTHETIC_MICROPHONE = 'microphone:coreaudio:4294967295'
const ffprobe = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'

const RECORD = { role: 'button', id: 'session-record' }
// The pre-W50 reasons that disabled Record with a source turned off.
const OLD_REASON = /but Camera is off|but both are off/
const VOICE_LINE = /Record saves your voice only/
const NOTHING_LINE = /Camera, screen and microphone are all off/

const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const failures = []
const report = { reportOnly, cases: {} }

function expect(holds, message) {
  if (holds) {
    console.log(`gpui-record-without-camera: ${message} ✓`)
    return
  }
  const failure = `gpui-record-without-camera: FAIL — ${message}`
  if (!reportOnly) throw new Error(failure)
  console.log(`${failure} (report only)`)
  failures.push(message)
}

function probeStreams(file) {
  const out = execFileSync(
    ffprobe,
    ['-v', 'error', '-show_entries', 'stream=codec_type,codec_name', '-of', 'json', file],
    { encoding: 'utf8' }
  )
  return JSON.parse(out).streams.map((stream) => stream.codec_type)
}

/** The loudest sample in the file's audio, in dBFS (volumedetect). */
function maxVolumeOf(file) {
  const result = spawnSync(
    ffmpeg,
    ['-hide_banner', '-nostats', '-i', file, '-vn', '-af', 'volumedetect', '-f', 'null', '-'],
    { encoding: 'utf8' }
  )
  const match = /max_volume:\s*(-?[\d.]+|-inf) dB/.exec(result.stderr ?? '')
  if (!match) return null
  return match[1] === '-inf' ? -Infinity : Number(match[1])
}

async function main() {
  const stateDir = resolve(
    process.env.VIDEORC_SMOKE_STATE_DIR ??
      (await mkdtemp(join(tmpdir(), 'videorc-gpui-record-without-camera-')))
  )
  const outputDir = resolve(process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(stateDir, 'shots'))
  mkdirSync(outputDir, { recursive: true })
  const app = await launchDevApp({
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: outputDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_CAPTION_CONTRACT_TEST: '1'
    },
    timeoutMs,
    requiredMarkers: ['preview-motion-ready', 'backend-ready'],
    onLine: (line) => {
      if (process.env.VIDEORC_SMOKE_VERBOSE === '1') console.log(line)
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const ws = await connectBackend(app.connections['backend-ready'], timeoutMs)
  const rpc = (method, params = {}) => request(ws, 15000, method, params)
  const command = (name, params = {}, ms = 30000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs: ms })
  const ui = createUiDriver(smoke, { app: 'gpui' })

  // The window's own picture; where `capture-page` names no window (Linux),
  // the whole output through grim (the lab's grim talks only to its Sway).
  const shot = async (name) => {
    let taken = await ui.capture(name).catch((error) => ({ error: error.message }))
    if (taken?.error) {
      const file = join(outputDir, `${name}.png`)
      const grim = spawnSync('grim', [file], { encoding: 'utf8' })
      taken = grim.status === 0 ? { file } : { error: `${taken.error}; grim: ${grim.stderr}` }
    }
    console.log(`gpui-record-without-camera: screenshot ${name} ${JSON.stringify(taken)}`)
    return taken
  }
  const recordNode = () => ui.waitFor(RECORD, { timeoutMs: 15000 })
  // Everything the window says, from its accessibility tree: the line under
  // the buttons and the Preview's empty card are text in plain containers
  // (no role, so no node of their own), so they are matched by their words.
  const windowWords = async () => nodeWords(await ui.tree().catch(() => null))
  const recordFacts = async () => {
    const node = await recordNode()
    return {
      words: nodeWords(node),
      enabled: node?.enabled !== false,
      // The reason rides on the button too (its description and tooltip).
      description: node?.description ?? null,
      text: await windowWords()
    }
  }
  const recordingState = async (holds, ms) => {
    const until = Date.now() + ms
    let seen = await rpc('recording.status')
    while (!holds(seen) && Date.now() < until) {
      await sleep(250)
      seen = await rpc('recording.status')
    }
    return seen
  }
  const configure = (sources) => command('studio-capture-configure', { config: { sources } })

  // One take through the Record button: start, the caller's `during`, stop,
  // and the finished file.
  const take = async (label, during = async () => {}) => {
    await ui.click(RECORD).catch((error) => console.log(`click: ${error.message}`))
    const started = await recordingState((seen) => seen?.state === 'recording', 15000)
    if (started?.state !== 'recording') {
      return { started: false, status: started }
    }
    console.log(`gpui-record-without-camera: ${label} take ${started.sessionId} started`)
    await during(started)
    await sleep(takeMs)
    await ui.click(RECORD)
    const stopped = await recordingState((seen) => seen?.state !== 'recording', 30000)
    const output = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 90000 }).catch(
      () => stopped?.outputPath ?? started?.outputPath
    )
    const result = { started: true, sessionId: started.sessionId, output }
    if (output && existsSync(output)) {
      result.streams = probeStreams(output)
      result.maxVolumeDb = maxVolumeOf(output)
    }
    return result
  }

  try {
    await ui.click({ name: 'Skip setup', role: 'button' }, { timeoutMs: 4000 }).catch(() => {})
    await command('studio-replay-buffer', { armed: false }).catch(() => undefined)
    await command('select-layout-preset', { preset: 'screen-camera' })

    // (a) Camera off, a screen (the test pattern) on.
    await configure({
      testPattern: true,
      cameraId: null,
      cameraOff: true,
      microphoneId: SYNTHETIC_MICROPHONE
    })
    await sleep(1500)
    const a = { before: await recordFacts() }
    await shot('w50-a-camera-off-studio')
    expect(
      a.before.enabled,
      `(a) Record is enabled with the camera off (${JSON.stringify({ ...a.before, text: undefined })})`
    )
    expect(!OLD_REASON.test(a.before.text), '(a) nothing says the camera must be on')
    a.take = await take('(a) camera off')
    report.cases.a = a
    expect(a.take.started, '(a) the camera-off take started')
    if (a.take.started) {
      expect(
        a.take.streams?.includes('video') && a.take.streams?.includes('audio'),
        `(a) the take has a picture and sound (${JSON.stringify(a.take.streams)})`
      )
    }

    // (e) No camera in use and Screen None, with no Off picked for a camera.
    await configure({
      testPattern: false,
      screenId: null,
      windowId: null,
      captureOff: true,
      cameraId: null,
      cameraOff: null,
      microphoneId: SYNTHETIC_MICROPHONE
    })
    await sleep(1500)
    const e = { before: await recordFacts() }
    await shot('w50-e-no-camera-studio')
    report.cases.e = e
    expect(
      e.before.enabled,
      `(e) Record is enabled with no camera and no Off picked (${JSON.stringify({ ...e.before, text: undefined })})`
    )
    expect(VOICE_LINE.test(e.before.text), '(e) the Studio says Record saves the voice')
    e.take = await take('(e) no camera')
    expect(e.take.started, '(e) the voice take started')
    if (e.take.started) {
      const page = await rpc('sessions.list', { limit: 20 })
      const row = (page.items ?? page.sessions ?? page).find?.(
        (item) => item.id === e.take.sessionId
      )
      expect(
        row?.voiceOnly === true,
        `(e) the Library row is a voice take (${JSON.stringify(row?.sceneLabel)})`
      )
    }

    // (b) Camera off and Screen None, with the microphone: a voice take.
    await configure({
      testPattern: false,
      screenId: null,
      windowId: null,
      captureOff: true,
      cameraId: null,
      cameraOff: true,
      microphoneId: SYNTHETIC_MICROPHONE
    })
    await sleep(1500)
    const b = { before: await recordFacts() }
    await shot('w50-b-voice-only-studio')
    expect(
      b.before.enabled,
      `(b) Record is enabled for a voice take (${JSON.stringify({ ...b.before, text: undefined })})`
    )
    expect(
      VOICE_LINE.test(b.before.text),
      '(b) the Studio says Record saves the voice and why Go Live waits'
    )
    b.take = await take('(b) voice only', async (started) => {
      const injection = await command('backend-debug-rpc', {
        method: 'audio.test.inject-pcm',
        params: { sessionId: started.sessionId, durationMs: 1500, rawPeak: 0.25 },
        timeoutMs: 15000
      }).catch((error) => ({ error: error.message }))
      console.log(`gpui-record-without-camera: tone ${JSON.stringify(injection)}`)
      await sleep(500)
      await shot('w50-b-voice-only-recording')
    })
    report.cases.b = b
    expect(b.take.started, '(b) the voice take started')
    if (b.take.started) {
      expect(
        b.take.streams?.includes('audio'),
        `(b) the voice take has sound (${JSON.stringify(b.take.streams)})`
      )
      expect(
        typeof b.take.maxVolumeDb === 'number' && b.take.maxVolumeDb > -30,
        `(b) the injected tone is in the file (max ${b.take.maxVolumeDb} dB)`
      )
      const page = await rpc('sessions.list', { limit: 20 })
      const row = (page.items ?? page.sessions ?? page).find?.(
        (item) => item.id === b.take.sessionId
      )
      b.libraryRow = row && {
        sceneLabel: row.sceneLabel,
        voiceOnly: row.voiceOnly ?? false,
        mp4Path: row.mp4Path,
        qualityStatus: row.qualityStatus
      }
      expect(
        row?.voiceOnly === true && row?.sceneLabel === 'Voice only',
        `(b) the Library row is a voice take (${JSON.stringify(b.libraryRow)})`
      )
      await command('open-tab', { tab: 'library' })
      await sleep(2500)
      await shot('w50-b-library')
      await command('open-tab', { tab: 'studio' })
      await sleep(1000)
    }

    // (d) A voice take the fixture camera joins: the Library names what the
    // take shows, and only the still opening is excused by the quality check.
    const d = {}
    d.take = await take('(d) camera joins', async () => {
      await sleep(5000)
      d.joined = await command('select-camera-device').catch((error) => ({ error: error.message }))
      if (/isn't available on Linux yet/.test(d.joined?.error ?? '')) {
        // Linux refuses the picker's device switch in a session, but a scene
        // that shows a camera can still be applied: the same commit.
        const { sceneLayout } = await rpc('compositor.status')
        const applied = await rpc('scene.layout.apply_live', {
          sources: {
            screenId: null,
            windowId: null,
            cameraId: FIXTURE_CAMERA_ID,
            microphoneId: SYNTHETIC_MICROPHONE,
            testPattern: false
          },
          layout: { ...sceneLayout, layoutPreset: 'camera-only' },
          background: null,
          protectedOverlayWindowIds: []
        }).catch((error) => ({ error: error.message }))
        d.joined = applied?.applied
          ? { cameraId: FIXTURE_CAMERA_ID, via: 'scene.layout.apply_live' }
          : { error: applied?.error ?? 'not applied' }
      }
      console.log(`gpui-record-without-camera: (d) camera ${JSON.stringify(d.joined)}`)
      await sleep(4000)
    })
    report.cases.d = d
    expect(d.take.started, '(d) the voice take started')
    expect(Boolean(d.joined?.cameraId), '(d) the fixture camera joined the running take')
    if (d.take.started) {
      const page = await rpc('sessions.list', { limit: 20 })
      const row = (page.items ?? page.sessions ?? page).find?.(
        (item) => item.id === d.take.sessionId
      )
      d.libraryRow = row && { sceneLabel: row.sceneLabel, voiceOnly: row.voiceOnly ?? false }
      expect(
        row && !row.voiceOnly && row.sceneLabel === 'Camera only',
        `(d) the Library row names the camera (${JSON.stringify(d.libraryRow)})`
      )
      await command('open-tab', { tab: 'library' })
      await sleep(2500)
      await shot('w50-d-library')
      await command('open-tab', { tab: 'studio' })
      await sleep(1000)
    }

    // (c) The microphone off too: nothing to record.
    await configure({ cameraId: null, cameraOff: true, microphoneId: null })
    await sleep(1500)
    const c = { before: await recordFacts() }
    await shot('w50-c-all-off-studio')
    report.cases.c = c
    expect(
      !c.before.enabled,
      `(c) Record is disabled with nothing on (${JSON.stringify({ ...c.before, text: undefined })})`
    )
    expect(
      NOTHING_LINE.test(`${c.before.text} ${c.before.description ?? ''}`),
      '(c) the Studio says there is nothing to record'
    )

    // (b) and (d) again: the post-recording quality check (it starts after
    // 30 s idle) reads a picture held still on purpose as still, never as a
    // freeze.
    for (const [name, entry] of [
      ['b', b],
      ['d', d]
    ]) {
      if (!entry.take?.started) continue
      const until = Date.now() + Number(process.env.VIDEORC_W50_QUALITY_WAIT_MS ?? 180000)
      let quality = null
      while (!quality && Date.now() < until) {
        await sleep(5000)
        const page = await rpc('sessions.list', { limit: 20 })
        const row = (page.items ?? page.sessions ?? page).find?.(
          (item) => item.id === entry.take.sessionId
        )
        quality = row?.qualityStatus ?? null
      }
      entry.quality = quality
      console.log(`gpui-record-without-camera: (${name}) quality ${JSON.stringify(quality)}`)
      expect(quality !== null, `(${name}) the take got its quality verdict`)
      expect(
        quality?.status === 'ready',
        `(${name}) the quality check finds no fault in the still picture (${JSON.stringify(quality)})`
      )
    }
  } finally {
    report.failures = failures
    writeFileSync(join(outputDir, 'w50-report.json'), JSON.stringify(report, null, 2))
    ws.close()
    await app.stop()
  }
}

main().then(
  () => console.log(`gpui-record-without-camera: ${reportOnly ? 'REPORTED' : 'PASS'}`),
  (error) => {
    console.error(error?.stack ?? String(error))
    process.exitCode = 1
  }
)
