#!/usr/bin/env node
// Hide screen on every Linux output while the drawing changes between the
// processor and the graphics chip (plan 210 D8). smoke:smart-scenes is for
// macOS and smoke:hide-screen:windows for Windows; this is Linux's own.
//
// The engine records a test window that draws the time into every picture,
// through the desktop's real portal. Each take hides the screen and shows it
// again at a chosen moment of the chip, records, streams to an FFmpeg on
// 127.0.0.1, writes the Screen file, saves a clip and samples the Preview.
// Every picture of the files is judged by the macOS smoke's rules: none may
// have been drawn while the screen was hidden. A take counts only when the
// engine's own log shows the moment it was about; a leak is red either way.
//
// It runs ONLY in an isolated desktop (lib/hide-screen-linux-gates.mjs,
// isolatedDesktopProblem): no user session, no network, no real device.
// Anywhere else it is a named SKIP. Something there has to answer the portal's
// question for the screen. Debug engine only: the forced stall
// (VIDEORC_TEST_GL_STALL) and the Preview sample do not exist in a packaged one.
//
// Usage: pnpm smoke:hide-screen:linux -- --backend <debug videorc-backend>
//   --ffmpeg <ffmpeg>   default vendor/ffmpeg/linux-x64/bin/ffmpeg
//   --out <dir>         default a new folder in the temporary one
//   --cases a,b         default all (see HIDE_CASES)
//   --takes N           takes that have to count, per case (3)
//   --side <chip|processor>   with --fault: only this one of its takes
//   --wait-for-chip S   before each take, wait up to S seconds for a graphics chip
//                       that nobody else uses (0): on a busy one takes miss their moment
//   --chip-does-not-return   this version stays on the processor after a loss:
//                       the two cases about the way back are named "not possible"
//   --fault <name>      with the scratch build that has faults in it only: the
//                       run is as planned when the check finds the fault

import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  writeFileSync
} from 'node:fs'
import { createServer } from 'node:net'
import { networkInterfaces, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as sleep } from 'node:timers/promises'
import { parseArgs } from 'node:util'

import { siblingFfprobePath } from './lib/ffmpeg-sibling-paths.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import {
  FAULTS,
  FAULT_ENV,
  HIDE_CASES,
  JUDGED_REGION,
  LOSS_WAIT_MS,
  OUTPUTS,
  RETURN_WAIT_MS,
  chipEvents,
  clockOffsetMs,
  engineProblem,
  faultVerdict,
  isolatedDesktopProblem,
  judgeOutput,
  momentHit,
  resultLines,
  runVerdict,
  shownPictures,
  takeVerdict
} from './lib/hide-screen-linux-gates.mjs'
import { PORTAL_MONITOR_SOURCE_ID } from './lib/linux-portal-capture-gates.mjs'
import { takeSiblingPaths } from './lib/separate-source-take-gates.mjs'
import { frostFeaturesFromRawFrames } from './lib/smart-scenes-gate.mjs'
import { FIXTURE_CAMERA_ID } from './lib/smoke-fixture-devices.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const repo = resolve(import.meta.dirname, '..')
const { values: args } = parseArgs({
  args: process.argv.slice(2).filter((arg) => arg !== '--'),
  options: {
    backend: { type: 'string' },
    ffmpeg: { type: 'string' },
    out: { type: 'string' },
    cases: { type: 'string' },
    takes: { type: 'string', default: '3' },
    fault: { type: 'string' },
    side: { type: 'string' },
    'wait-for-chip': { type: 'string', default: '0' },
    'chip-does-not-return': { type: 'boolean', default: false }
  }
})

/** When the held picture was handed over, from the engine's own line about the loss. */
function learn(seen) {
  const on = seen.find((event) => event.kind === 'on')
  const left = seen.find((event) => event.kind === 'left')
  if (on && left?.waitedMs) heldAfterMs = left.atMs - left.waitedMs - on.atMs
}

/** The take could not reach its moment: it is repeated. */
class Missed extends Error {}

const WIDTH = 320
const HEIGHT = 180
const video = { preset: 'custom', width: 1920, height: 1080, fps: 30, bitrateKbps: 6000 }
/** Pictures before the one that is held back: about 4 s after the chip took over. */
const STALL_AFTER = 120
const HOLD_MS = 700
const TRIES = 4

const problem = isolatedDesktopProblem({
  platform: process.platform,
  env: process.env,
  runUser: existsSync('/run/user'),
  interfaces: Object.keys(networkInterfaces()),
  devices: realDevices()
})
if (problem) {
  console.log(`SKIP smoke:hide-screen:linux: ${problem}`)
  process.exit(0)
}

const backend = resolve(args.backend ?? join(repo, 'target/debug/videorc-backend'))
const ffmpeg = resolve(args.ffmpeg ?? join(repo, 'vendor/ffmpeg/linux-x64/bin/ffmpeg'))
const ffprobe = siblingFfprobePath(ffmpeg) ?? 'ffprobe'
const out = resolve(args.out ?? mkdtempSync(join(tmpdir(), 'videorc-hide-linux-')))
mkdirSync(out, { recursive: true })
const program = readFileSync(backend)
const engineTrouble = engineProblem({ hasFaults: program.includes(FAULT_ENV), fault: args.fault })
if (engineTrouble) {
  console.error(`smoke:hide-screen:linux: ${engineTrouble}`)
  process.exit(2)
}
const engineName = `${backend} (sha256 ${createHash('sha256').update(program).digest('hex').slice(0, 16)})`
const wanted = args.cases?.split(',') ?? Object.keys(HIDE_CASES)
for (const name of wanted) if (!(name in HIDE_CASES)) throw new Error(`unknown case ${name}`)

/** How long after `session.start` was sent the chip is asked for; learned from the log. */
let askedAfterMs = 400
/** How long after the chip took over it gets the picture that is held; learned the same way. */
let heldAfterMs = ((STALL_AFTER - 4) * 1000) / video.fps
/** What the test window printed. */
let windowSaid = ''
const fixture = await startWindow()
let code = 1
try {
  code = args.fault ? await faultRun() : await wholeRun()
} catch (error) {
  console.error(`smoke:hide-screen:linux: ERROR ${error?.stack ?? error}`)
} finally {
  fixture.kill()
}
process.exit(code)

async function wholeRun() {
  const takesPerCase = Number(args.takes)
  const takes = []
  for (const name of wanted) {
    for (let run = 0; run < takesPerCase * TRIES; run += 1) {
      const own = takes.filter((take) => take.case === name)
      if (own.filter((take) => take.verdict.ok).length >= takesPerCase) break
      // One that shows no way back is enough: the next would show the same.
      if (own.some((take) => take.verdict.noReturn)) break
      const take = await oneTake(name, run, takesPerCase)
      takes.push(take)
      if (take.verdict.red) break
    }
  }
  const verdict = runVerdict({
    wanted,
    takesPerCase,
    takes,
    chipDoesNotReturn: args['chip-does-not-return']
  })
  writeFileSync(
    join(out, 'result.json'),
    JSON.stringify({ engine: engineName, verdict, takes }, null, 2)
  )
  const desktop = process.env.XDG_CURRENT_DESKTOP ?? 'unknown'
  for (const line of resultLines({ verdict, desktop, engine: engineName })) console.log(line)
  console.log(`smoke:hide-screen:linux: ${verdict.ok ? 'PASS' : 'FAIL'} (${out})`)
  return verdict.ok ? 0 : 1
}

async function faultRun() {
  const plan = FAULTS[args.fault]
  let ok = true
  const sides = plan.greenOnProcessor ? ['chip', 'processor'] : [plan.case]
  for (const side of sides.filter((one) => !args.side || one === args.side)) {
    // Here a fault of the chip has to leave the processor's take green.
    const processor = plan.greenOnProcessor && side === 'processor'
    let take
    for (let run = 0; run < TRIES; run += 1) {
      take = await oneTake(side, run, TRIES)
      if (take.moment.hit) break
    }
    const verdict = take.moment.hit
      ? faultVerdict({ fault: args.fault, outputs: take.outputs, processor })
      : { ok: false, failures: [`the take never counted: ${take.moment.why}`] }
    ok &&= verdict.ok
    console.log(
      `FAULT ${args.fault}, ${side}: ${verdict.ok ? 'as planned' : `NOT AS PLANNED: ${verdict.failures.join('; ')}`}`
    )
  }
  console.log('This was the engine with faults in it: no result about a real version.')
  return ok ? 0 : 1
}

/** One engine, one recording, one or more hides. */
async function oneTake(name, run, of) {
  await calmChip(Number(args['wait-for-chip']))
  const shape = HIDE_CASES[name]
  const dir = join(out, `${name}-${run + 1}`)
  mkdirSync(join(dir, 'files'), { recursive: true })
  // From one end of the moment to the other, not twice the same.
  const part = of > 1 ? (run % of) / (of - 1) : 0.5
  const stall =
    name === 'chip' || name === 'processor'
      ? null
      : name.startsWith('practice')
        ? `first:${HOLD_MS}`
        : `after:${STALL_AFTER}:${HOLD_MS}`
  const engine = await startEngine(dir, { stall, processor: name === 'processor' })
  const spans = []
  const rows = []
  let receiver = null
  let sampling = true
  let sampler = null
  try {
    const { rpc, events } = engine
    const layout = {
      layoutPreset: 'screen-camera',
      cameraTransformMode: 'preset',
      cameraTransform: null,
      cameraCorner: 'bottom-right',
      cameraSize: 'small',
      cameraShape: 'rectangle',
      cameraMargin: 32,
      cameraFit: 'fill',
      cameraMirror: false,
      cameraZoom: 100,
      cameraOffsetX: 0,
      cameraOffsetY: 0,
      cameraChromaKeyEnabled: true,
      cameraChromaKeyColor: '#00FF00',
      sideBySideSplit: '70-30',
      sideBySideCameraSide: 'right'
    }
    const sources = {
      screenId: PORTAL_MONITOR_SOURCE_ID,
      windowId: null,
      cameraId: FIXTURE_CAMERA_ID,
      microphoneId: null,
      testPattern: false
    }
    await rpc('preview.camera.start', { sources, layout, video, ffmpegPath: ffmpeg })
    await until('the test camera', async () => {
      const status = await rpc('preview.camera.status')
      return status.state === 'live' && status.framesCaptured > 0
    })
    await rpc('preview.screen.start', { sources, video, ffmpegPath: ffmpeg })
    await until('the portal screen', async () => {
      const status = await rpc('preview.screen.status')
      return status.state === 'live' && status.framesCaptured >= 10
    })

    const hide = async () => {
      const hideAtMs = Date.now()
      const from = events.length
      await rpc('screen.hide', { reason: 'you' })
      const told = events
        .slice(from)
        .find((event) => event.event === 'screen.privacy.changed' && event.payload?.hidden)
      const since = Date.parse(told?.payload?.since ?? '')
      // Without the gate's own time the press stands in, which is stricter.
      const gateAtMs = Number.isFinite(since) ? Math.max(hideAtMs, since) : hideAtMs
      spans.push({ hideAtMs, gateAtMs, showAtMs: null })
    }
    const show = async () => {
      spans.at(-1).showAtMs = Date.now()
      await rpc('screen.show')
    }
    const at = async (ms, action) => {
      await sleep(Math.max(0, ms - Date.now()))
      await action()
    }
    const chipLog = () => chipEvents(readFileSync(engine.log, 'utf8'))
    const chip = async (kind, ms) => {
      const end = Date.now() + ms
      for (;;) {
        const found = chipLog().find((event) => event.kind === kind)
        if (found || Date.now() > end) return found ?? null
        await sleep(20)
      }
    }

    receiver = await startReceiver(dir)
    if (shape.hiddenFromStart) await hide()
    const grant = await rpc('resource.capability.issue', {
      kind: 'output-directory',
      path: join(dir, 'files')
    })
    sampler = samplePreview(rpc, rows, () => sampling)
    const startAtMs = Date.now()
    const starting = rpc('session.start', sessionParams({ sources, layout, grant, receiver }))
    starting.catch(() => {}) // Thrown below, where it is waited for.

    // Inside of the held practice picture, from its start to its end.
    const inPractice = startAtMs + askedAfterMs + 340 + part * 300
    if (name === 'practice-at-hide') {
      await at(inPractice, hide)
      await at(inPractice + 4000, show)
    } else if (name === 'practice-at-show') await at(inPractice, show)
    const started = await starting
    if (!['recording', 'streaming'].includes(started.state))
      throw new Error(`session.start: ${JSON.stringify(started).slice(0, 300)}`)

    if (name === 'processor') {
      await sleep(3000)
      await hide()
      await sleep(4000)
      await show()
    } else if (!name.startsWith('practice')) {
      const on = await chip('on', 15_000)
      if (!on) throw new Missed('the chip never drew')
      const handedOver = on.atMs + heldAfterMs
      const during = handedOver + 40 + part * (LOSS_WAIT_MS - 80)
      if (name === 'chip') {
        await sleep(2500 + part * 400)
        await hide()
        await sleep(4000)
        await show()
      } else if (name === 'lost-at-hide') {
        await at(during, hide)
        await sleep(4000)
        await show()
      } else if (name === 'lost-at-show') {
        await at(handedOver - 2500, hide)
        await at(during, show)
      } else if (name === 'toggles') {
        for (let press = 0; press < 10; press += 1) {
          await at(handedOver - 1500 + press * 400 + part * 100, hide)
          await sleep(200)
          await show()
        }
      } else {
        await at(handedOver - 1500, hide)
        const left = await chip('left', 10_000)
        if (!left) throw new Missed('the chip was not lost')
        if (name === 'lost-while-hidden') await sleep(1500)
        else if (name === 'lost-and-back') {
          await chip('back', RETURN_WAIT_MS + 1000)
          await sleep(1000)
        } else await at(left.atMs + 10_000 + part * 300, async () => {})
        await show()
        if (name === 'back-at-show' && !(await chip('back', 1000)))
          await at(left.atMs + RETURN_WAIT_MS + 500, async () => {})
      }
    }
    // After a slow practice picture the chip has to be quick for two seconds
    // first, and only its own line then says how long that picture was held.
    if (name.startsWith('practice')) await chip('on', 10_000)
    await sleep(2500)

    const accepted = await rpc('replay.save', { seconds: 60 })
    const saved = await until('the clip', async () =>
      events.find(
        (event) =>
          /^replay\.save(d|Failed)$/.test(event.event) && event.payload?.saveId === accepted.saveId
      )
    )
    if (saved.event !== 'replay.saved')
      throw new Error(`the clip: ${JSON.stringify(saved.payload)}`)
    const untilMs = Date.now()
    writeFileSync(join(dir, 'window.log'), windowSaid)
    sampling = false
    await sampler
    const stopped = await rpc('session.stop')
    const recording = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 60_000 })
    await Promise.race([receiver.gone, sleep(10_000)])
    const shed = events.find(
      (event) =>
        event.event === 'health.event' && event.payload?.code === 'separate-source-recordings-shed'
    )

    const chipSeen = chipLog()
    const on = chipSeen.find((event) => event.kind === 'on')
    if (on) askedAfterMs = Math.max(0, on.atMs - on.afterMs - startAtMs)
    learn(chipSeen)
    const files = {
      recording,
      stream: receiver.path,
      screenFile: takeSiblingPaths(recording).screen,
      clip: saved.payload.path
    }
    const judge = (seen, provenElsewhere) =>
      judgeOutput({
        ...seen,
        spans,
        quick: shape.quick,
        hiddenFromStart: shape.hiddenFromStart,
        provenElsewhere,
        shown: shownPictures(windowSaid)
      })
    const judged = await Promise.all(
      Object.entries(files).map(async ([output, file]) => {
        if (!file || !existsSync(file))
          return [output, { ok: false, failures: ['the file is missing'], judged: 0 }]
        const seen = await readFile(file)
        const offsetMs = clockOffsetMs(seen.features, seen.ptsMs, startAtMs)
        if (offsetMs == null)
          return [output, { ok: false, failures: ['no readable clock in it'], judged: 0 }]
        return [output, judge({ ...seen, offsetMs })]
      })
    )
    const samples = {
      features: rows.map((row, index) => ({ ...row.feature, index })),
      ptsMs: rows.map((row) => row.atMs),
      offsetMs: 0
    }
    const recorded = judged.find(([output]) => output === 'recording')[1]
    judged.push(['preview', judge(samples, new Set(recorded.provenAtShow))])
    const outputs = Object.fromEntries(judged)
    const moment = momentHit(name, { events: chipSeen, spans, untilMs })
    const verdict = takeVerdict({ moment, outputs, shedAtMs: shed?.atMs ?? null })
    return report({ case: name, run: run + 1, moment, verdict, outputs, spans, chip: chipSeen })
  } catch (error) {
    if (!(error instanceof Missed)) throw error
    const moment = { hit: false, why: error.message }
    const verdict = {
      ok: false,
      red: false,
      repeat: error.message,
      noReturn: false,
      failures: []
    }
    return report({ case: name, run: run + 1, moment, verdict, outputs: {}, spans, chip: [] })
  } finally {
    sampling = false
    await sampler?.catch(() => {})
    receiver?.child.kill('SIGKILL')
    await engine.stop()
  }
}

function report(take) {
  const state = take.verdict.red ? 'RED' : take.verdict.ok ? 'ok' : 'repeat'
  const counts = OUTPUTS.map(
    (name) =>
      `${name} ${take.outputs[name]?.judged ?? 0}/${take.outputs[name]?.hiddenPictures ?? 0}`
  ).join(', ')
  console.log(`${state} ${take.case} ${take.run}: ${take.moment.why} | judged/hidden: ${counts}`)
  for (const failure of take.verdict.failures) console.log(`  ${failure}`)
  return take
}

function sessionParams({ sources, layout, grant, receiver }) {
  const target = {
    id: 'hide-screen-sink',
    platform: 'custom',
    label: 'Hide screen sink',
    enabled: true,
    serverUrl: receiver.server,
    streamKey: 'hide-screen',
    urlMode: 'server-and-key',
    streamKeyPresent: true,
    authMode: 'manual-rtmp',
    outputOrientation: 'horizontal',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z'
  }
  return {
    sources,
    layout,
    background: null,
    output: {
      recordEnabled: true,
      streamEnabled: true,
      outputDirectoryCapability: grant.capabilityId,
      separateSourceRecordings: { enabled: true, keepCombined: true },
      video,
      rtmp: { preset: 'custom', serverUrl: target.serverUrl, streamKey: target.streamKey }
    },
    streaming: {
      enabled: true,
      mode: 'multi',
      targets: [target],
      enabledTargetIds: [target.id],
      defaultOutputPreset: 'custom',
      defaultBitrateKbps: video.bitrateKbps
    },
    replay: { seconds: 60 }
  }
}

async function startEngine(dir, { stall, processor }) {
  const home = mkdtempSync(join(tmpdir(), 'hide-engine-'))
  const data = join(home, 'app-data')
  mkdirSync(data)
  const log = join(dir, 'engine.log')
  writeFileSync(log, '')
  const child = spawn(backend, [], {
    stdio: ['pipe', 'pipe', 'pipe'],
    env: {
      ...process.env,
      HOME: home,
      VIDEORC_APP_DATA_DIR: data,
      VIDEORC_DATABASE_PATH: join(data, 'videorc.sqlite3'),
      VIDEORC_SECRETS_PATH: join(data, 'videorc-secrets.json'),
      VIDEORC_BUNDLED_FFMPEG_PATH: ffmpeg,
      VIDEORC_BUNDLED_FFPROBE_PATH: ffprobe,
      VIDEORC_DISABLE_AUTO_PREVIEW: '1',
      VIDEORC_DISABLE_BACKEND_REAP: '1',
      VIDEORC_ENABLE_SMOKE_RPC: '1',
      VIDEORC_FIXTURE_CAMERA: join(repo, 'scripts/fixtures/camera-background'),
      VIDEORC_SMOKE_RUN: '1',
      VIDEORC_SMOKE_STATE_DIR: home,
      ...(processor ? { VIDEORC_LINUX_GPU_COMPOSITOR: 'off' } : {}),
      ...(stall ? { VIDEORC_TEST_GL_STALL: stall } : {}),
      ...(args.fault ? { [FAULT_ENV]: args.fault } : {})
    }
  })
  const gone = new Promise((settle) => child.once('exit', settle))
  child.stderr.on('data', (chunk) => appendFileSync(log, chunk))
  const ready = await new Promise((settle, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`the engine never got ready, see ${log}`)),
      30_000
    )
    child.once('exit', (status) => reject(new Error(`the engine ended (${status}), see ${log}`)))
    createInterface({ input: child.stdout }).on('line', (line) => {
      if (!line.startsWith('READY ')) return
      clearTimeout(timer)
      settle(JSON.parse(line.slice(6)))
    })
  })
  const ws = await connectBackend({ ...ready, token: ready.adminToken ?? ready.token }, 20_000)
  const events = []
  ws.addEventListener('message', (message) => {
    const said = JSON.parse(message.data)
    if (said.event) events.push({ event: said.event, payload: said.payload, atMs: Date.now() })
  })
  return {
    log,
    events,
    rpc: (method, params = {}) => request(ws, 60_000, method, params),
    stop: async () => {
      ws.close()
      child.kill('SIGTERM')
      await Promise.race([gone, sleep(5000)])
      child.kill('SIGKILL')
    }
  }
}

async function startReceiver(dir) {
  const port = await new Promise((settle) => {
    const server = createServer()
    server.listen(0, '127.0.0.1', () => {
      const { port: free } = server.address()
      server.close(() => settle(free))
    })
  })
  const server = `rtmp://127.0.0.1:${port}/live`
  const path = join(dir, 'files', 'stream.flv')
  const child = spawn(
    ffmpeg,
    [
      '-y',
      '-hide_banner',
      '-loglevel',
      'error',
      '-listen',
      '1',
      '-i',
      `${server}/hide-screen`,
      '-c',
      'copy',
      '-f',
      'flv',
      path
    ],
    { stdio: 'ignore' }
  )
  const gone = new Promise((settle) => child.once('exit', settle))
  await sleep(600)
  return { child, gone, server, path }
}

async function startWindow() {
  const child = spawn('python3', [join(repo, 'scripts/fixtures/linux-hide-screen-window.py')], {
    stdio: ['ignore', 'pipe', 'inherit']
  })
  await new Promise((settle, reject) => {
    const timer = setTimeout(() => reject(new Error('the test window never came up')), 15_000)
    child.once('exit', (status) => reject(new Error(`the test window ended (${status})`)))
    createInterface({ input: child.stdout }).on('line', (line) => {
      windowSaid += `${line}\n`
      if (!line.startsWith('ready ')) return
      clearTimeout(timer)
      console.log(`test window ${line}`)
      settle()
    })
  })
  return child
}

/** The Preview's latest picture, about eight times a second, each one once. */
async function samplePreview(rpc, rows, more) {
  const crop = { x: 0, y: 0, w: JUDGED_REGION, h: JUDGED_REGION }
  let before = null
  let last = null
  while (more()) {
    const next = sleep(120)
    const answer = await rpc('preview.debug.sample', { rects: [], crop }).catch(() => null)
    if (answer?.crop && answer.frameId !== last) {
      last = answer.frameId
      const frame = shrink(answer.crop)
      const feature = featuresAfter(before, frame)[0]
      before = frame
      rows.push({ atMs: Date.now(), feature })
    }
    await next
  }
}

/** The sample's full-size pixels, averaged down to the size that is judged. */
function shrink({ width, height, rgbBase64 }) {
  const from = Buffer.from(rgbBase64, 'base64')
  const to = Buffer.alloc(WIDTH * HEIGHT * 3)
  for (let y = 0; y < HEIGHT; y += 1) {
    const y0 = Math.floor((y * height) / HEIGHT)
    const y1 = Math.max(y0 + 1, Math.floor(((y + 1) * height) / HEIGHT))
    for (let x = 0; x < WIDTH; x += 1) {
      const x0 = Math.floor((x * width) / WIDTH)
      const x1 = Math.max(x0 + 1, Math.floor(((x + 1) * width) / WIDTH))
      const sum = [0, 0, 0]
      for (let v = y0; v < y1; v += 1)
        for (let u = x0; u < x1; u += 1)
          for (let c = 0; c < 3; c += 1) sum[c] += from[(v * width + u) * 3 + c]
      const count = (y1 - y0) * (x1 - x0)
      for (let c = 0; c < 3; c += 1) to[(y * WIDTH + x) * 3 + c] = Math.round(sum[c] / count)
    }
  }
  return to
}

/** Features of the pictures in `frames`, the first one compared with `before`. */
function featuresAfter(before, frames) {
  const size = { width: WIDTH, height: HEIGHT }
  if (!before) return frostFeaturesFromRawFrames(frames, size)
  return frostFeaturesFromRawFrames(Buffer.concat([before, frames]), size).slice(1)
}

/** Every picture of a file, read in pieces: a take is too long to hold at once. */
async function readFile(file) {
  const frameBytes = WIDTH * HEIGHT * 3
  const times = []
  const probe = spawn(ffprobe, [
    ...[
      '-v',
      'error',
      '-select_streams',
      'v:0',
      '-show_entries',
      'frame=best_effort_timestamp_time'
    ],
    ...['-of', 'csv=p=0', file]
  ])
  const probed = new Promise((settle) => probe.once('close', settle))
  createInterface({ input: probe.stdout }).on('line', (line) => {
    if (line.trim()) times.push(Number(line.split(',')[0]) * 1000)
  })
  const crop = `crop=iw*${JUDGED_REGION}:ih*${JUDGED_REGION}:0:0,scale=${WIDTH}:${HEIGHT}:flags=area`
  const decode = spawn(ffmpeg, [
    ...['-v', 'error', '-i', file, '-map', '0:v:0', '-vf', crop, '-fps_mode', 'passthrough'],
    ...['-pix_fmt', 'rgb24', '-f', 'rawvideo', 'pipe:1']
  ])
  const decoded = new Promise((settle) => decode.once('close', settle))
  const features = []
  let before = null
  let rest = Buffer.alloc(0)
  for await (const chunk of decode.stdout) {
    rest = Buffer.concat([rest, chunk])
    const whole = Math.floor(rest.length / frameBytes) * frameBytes
    if (!whole) continue
    const frames = rest.subarray(0, whole)
    for (const feature of featuresAfter(before, frames))
      features.push({ ...feature, index: features.length })
    before = Buffer.from(frames.subarray(whole - frameBytes))
    rest = Buffer.from(rest.subarray(whole))
  }
  const [status] = await Promise.all([decoded, probed])
  if (status !== 0) throw new Error(`could not read ${file} (${status})`)
  if (times.length !== features.length)
    throw new Error(`${file}: ${features.length} pictures, ${times.length} times`)
  return { features, ptsMs: times }
}

/** Waits for two calm seconds in a row; goes on when the time is up. Reads only. */
async function calmChip(seconds) {
  const drm = '/sys/class/drm'
  const files = (existsSync(drm) ? readdirSync(drm) : [])
    .map((card) => join(drm, card, 'device/gpu_busy_percent'))
    .filter((file) => existsSync(file))
  const busy = () => Math.max(0, ...files.map((file) => Number(readFileSync(file, 'utf8'))))
  const end = Date.now() + seconds * 1000
  for (let calm = 0; calm < 20 && Date.now() < end; ) {
    calm = busy() < 30 ? calm + 1 : 0
    await sleep(100)
  }
}

async function until(what, answer, ms = 60_000) {
  const end = Date.now() + ms
  for (;;) {
    const found = await answer()
    if (found) return found
    if (Date.now() > end) throw new Error(`timed out: ${what}`)
    await sleep(50)
  }
}

function realDevices() {
  const list = (dir) => {
    try {
      return readdirSync(dir)
    } catch {
      return []
    }
  }
  return [
    ...list('/dev')
      .filter((name) => /^video\d/.test(name))
      .map((name) => `/dev/${name}`),
    ...list('/dev/dri')
      .filter((name) => name.startsWith('card'))
      .map((name) => `/dev/dri/${name}`),
    ...list('/dev/snd').map((name) => `/dev/snd/${name}`)
  ]
}
