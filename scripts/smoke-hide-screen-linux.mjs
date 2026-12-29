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
// question for the screen. Debug engine only: the Preview sample does not exist
// in a packaged one. A loss is made from outside, by letting the engine's drawing
// thread stand still (fixtures/linux-pause-thread.py), so any version can be judged.
//
// Usage: pnpm smoke:hide-screen:linux -- --backend <debug videorc-backend>
//   --ffmpeg <ffmpeg>   default vendor/ffmpeg/linux-x64/bin/ffmpeg
//   --out <dir>         default a new folder in the temporary one
//   --cases a,b         default all (see HIDE_CASES)
//   --takes N           takes that have to count, per case (3)
//   --judge <folder>    no engine, no desktop: judge the saved takes in it again
//   --side <chip|processor>   with --fault: only this one of its takes
//   --wait-for-chip S   before each take, wait up to S seconds for a graphics chip
//                       that nobody else uses (0): on a busy one takes miss their moment
//   --without a,b       what this version cannot do with the chip: return (it stays on
//                       the processor after a loss), practice. The cases that need it
//                       are named "not possible", if the run confirms it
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
import { join, relative, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as sleep } from 'node:timers/promises'
import { parseArgs } from 'node:util'

import { siblingFfprobePath } from './lib/ffmpeg-sibling-paths.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import {
  ABILITIES,
  FAULTS,
  FAULT_ENV,
  HIDE_CASES,
  JUDGED_REGION,
  LOSS_WAIT_MS,
  OUTPUTS,
  RETURN_WAIT_MS,
  chipEvents,
  engineProblem,
  faultVerdict,
  isolatedDesktopProblem,
  resultLines,
  runVerdict,
  screenFileEndedAt
} from './lib/hide-screen-linux-gates.mjs'
import { PORTAL_MONITOR_SOURCE_ID } from './lib/linux-portal-capture-gates.mjs'
import { featuresAfter, judgeTake, shrink } from './lib/hide-screen-linux-take.mjs'
import { takeSiblingPaths } from './lib/separate-source-take-gates.mjs'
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
    judge: { type: 'string', multiple: true },
    'wait-for-chip': { type: 'string', default: '0' },
    without: { type: 'string' }
  }
})

/** The take could not reach its moment: it is repeated. */
class Missed extends Error {}

const video = { preset: 'custom', width: 1920, height: 1080, fps: 30, bitrateKbps: 6000 }
const ffmpeg = resolve(args.ffmpeg ?? join(repo, 'vendor/ffmpeg/linux-x64/bin/ffmpeg'))
const ffprobe = siblingFfprobePath(ffmpeg) ?? 'ffprobe'
/** How long the chip does not answer: longer than any version waits for it. */
const HOLD_MS = 700
/** The engine's thread that talks to the chip, in every version. */
const CHIP_THREAD = 'linux-gpu-compositor'
const TRIES = 4

if (args.judge) process.exit(await judgeAgain(args.judge))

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
const without = args.without?.split(',') ?? []
for (const name of without) if (!(name in ABILITIES)) throw new Error(`unknown ability ${name}`)
for (const name of wanted) if (!(name in HIDE_CASES)) throw new Error(`unknown case ${name}`)

/** How long after `session.start` was sent the chip is asked for; learned from the log. */
let askedAfterMs = 400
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

/** Every saved take below the folders, by today's rules. Red ones make it fail. */
async function judgeAgain(folders) {
  const dirs = folders.flatMap((folder) =>
    readdirSync(folder, { recursive: true })
      .filter((name) => name.endsWith('take.json'))
      .map((name) => join(folder, name, '..'))
  )
  let red = 0
  for (const dir of dirs.sort()) {
    console.log(dir)
    red += report(await judgeTake(dir, { ffmpeg, ffprobe })).verdict.red ? 1 : 0
  }
  console.log(`${dirs.length} takes judged again, ${red} red`)
  return dirs.length && !red ? 0 : 1
}

async function wholeRun() {
  const takesPerCase = Number(args.takes)
  const takes = []
  for (const name of wanted) {
    for (let run = 0; run < takesPerCase * TRIES; run += 1) {
      const own = takes.filter((take) => take.case === name)
      if (own.filter((take) => take.verdict.ok).length >= takesPerCase) break
      // One that shows what this engine cannot do is enough.
      if (own.some((take) => take.verdict.lacks)) break
      const take = await oneTake(name, run, takesPerCase)
      takes.push(take)
      if (take.verdict.red) break
    }
  }
  const verdict = runVerdict({
    wanted,
    takesPerCase,
    takes,
    without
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
  const engine = await startEngine(dir, {
    slowPractice: name.startsWith('practice'),
    processor: name === 'processor'
  })
  const spans = []
  const rows = []
  const windowFrom = windowSaid.length
  let missed = null
  let processorBefore = null
  let processorPictures = null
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

    const processorDrew = async () => {
      const stats = await rpc('diagnostics.stats')
      const count = stats.compositorCpuFrames + stats.compositorCpuFallbackFrames
      return Number.isFinite(count) ? count : null
    }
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
    if (name.startsWith('practice')) processorBefore = await processorDrew()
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

    // The next picture goes to the chip within one tick and is not answered.
    const during = (heldAtMs) => heldAtMs + 45 + part * (LOSS_WAIT_MS - 80)
    if (!name.startsWith('practice')) {
      if (name !== 'processor' && !(await chip('on', 15_000)))
        throw new Missed('the chip never drew')
      await sleep(2500 + part * 400)
      processorBefore = await processorDrew()
    }
    if (name === 'processor' || name === 'chip') {
      await hide()
      await sleep(4000)
      await show()
    } else if (name === 'lost-at-hide') {
      const heldAtMs = await engine.holdChip()
      await at(during(heldAtMs ?? Date.now()), hide)
      await sleep(4000)
      await show()
    } else if (name === 'lost-at-show') {
      await hide()
      await sleep(2500)
      const heldAtMs = await engine.holdChip()
      await at(during(heldAtMs ?? Date.now()), show)
    } else if (name === 'toggles') {
      const from = Date.now() + 100
      const holding = at(from + 1500 + part * 300, engine.holdChip)
      for (let press = 0; press < 10; press += 1) {
        await at(from + press * 400, hide)
        await sleep(200)
        await show()
      }
      await holding
    } else if (!name.startsWith('practice')) {
      await hide()
      await sleep(1500)
      await engine.holdChip()
      const left = await chip('left', 3000)
      // The screen is hidden by now, so this take is judged as well.
      if (!left) missed = 'the chip was not lost'
      else if (name === 'lost-while-hidden') await sleep(1500)
      else if (name === 'lost-and-back') {
        await chip('back', RETURN_WAIT_MS + 1000)
        await sleep(1000)
      } else await at(left.atMs + 9_450 + part * 300, async () => {})
      await show()
      if (left && name === 'back-at-show' && !(await chip('back', 1000)))
        await at(left.atMs + RETURN_WAIT_MS + 500, async () => {})
    }
    // After a slow practice picture the chip has to be quick for two seconds
    // first, and only its own line then says how long that picture was held.
    if (name.startsWith('practice')) await chip('on', 10_000)
    await sleep(2500)
    if (processorBefore != null) {
      const after = await processorDrew()
      // A count that began anew is all from this take.
      if (after != null)
        processorPictures = after >= processorBefore ? after - processorBefore : after
    }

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
    writeFileSync(join(dir, 'window.log'), windowSaid.slice(windowFrom))
    sampling = false
    await sampler
    const stopped = await rpc('session.stop')
    const recording = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 60_000 })
    await Promise.race([receiver.gone, sleep(10_000)])
    const chipSeen = chipLog()
    const on = chipSeen.find((event) => event.kind === 'on')
    if (on?.afterMs != null) askedAfterMs = Math.max(0, on.atMs - on.afterMs - startAtMs)
    const files = {
      recording,
      stream: receiver.path,
      screenFile: takeSiblingPaths(recording).screen,
      clip: saved.payload.path
    }
    const saw = {
      case: name,
      run: run + 1,
      startAtMs,
      untilMs,
      spans,
      chip: chipSeen,
      processorPictures,
      missed,
      shedAtMs: screenFileEndedAt(readFileSync(engine.log, 'utf8')),
      files: Object.fromEntries(
        Object.entries(files).map(([output, file]) => [output, file && relative(dir, file)])
      ),
      preview: rows
    }
    writeFileSync(join(dir, 'take.json'), JSON.stringify(saw))
    return report(await judgeTake(dir, { ffmpeg, ffprobe }))
  } catch (error) {
    if (!(error instanceof Missed)) throw error
    const moment = { hit: false, why: error.message }
    const verdict = {
      ok: false,
      red: false,
      repeat: error.message,
      lacks: null,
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

async function startEngine(dir, { slowPractice, processor }) {
  const home = mkdtempSync(join(tmpdir(), 'hide-engine-'))
  const data = join(home, 'app-data')
  mkdirSync(data)
  const log = join(dir, 'engine.log')
  writeFileSync(log, '')
  const starter = join(repo, 'scripts/fixtures/linux-pause-thread.py')
  const child = spawn('python3', [starter, backend], {
    stdio: ['pipe', 'pipe', 'pipe', 'pipe'],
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
      ...(slowPractice ? { VIDEORC_TEST_GL_STALL: `first:${HOLD_MS}` } : {}),
      ...(args.fault ? { [FAULT_ENV]: args.fault } : {})
    }
  })
  const gone = new Promise((settle) => child.once('exit', settle))
  child.stderr.on('data', (chunk) => appendFileSync(log, chunk))
  const answers = []
  createInterface({ input: child.stdio[3] }).on('line', (line) => answers.push(line))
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
    /** The chip stops answering now, for a moment. Since when, or null. */
    holdChip: async () => {
      child.stdio[3].write(`pause ${CHIP_THREAD} ${HOLD_MS}\n`)
      const from = answers.length
      const said = await until('the chip to stand still', () => answers[from], 5000)
      if (!said.startsWith('paused ')) console.log(`  the chip could not be held: ${said}`)
      return said.startsWith('paused ') ? Number(said.split(' ')[1]) : null
    },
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
    // When it was asked for: a picture that came before the show was on air before it.
    const atMs = Date.now()
    const answer = await rpc('preview.debug.sample', { rects: [], crop }).catch(() => null)
    if (answer?.crop && answer.frameId !== last) {
      last = answer.frameId
      const frame = shrink(answer.crop)
      const feature = featuresAfter(before, frame)[0]
      before = frame
      rows.push({ atMs, feature })
    }
    await next
  }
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
