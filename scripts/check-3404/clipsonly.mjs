// #3404: with only Clips running, captions and Point must send nothing; a recording starts them, stopping ends them. The whole app, stand-in service on this Mac, my own window, the test microphone and a spoken test file.
// Between the app and the stand-in sits a counter that notes every request (kind and size only). "Sent" = a stream asked for, a stream opened, sound on it, a piece uploaded.
import { spawn, execFileSync } from 'node:child_process'
import { chmodSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, request as httpRequest } from 'node:http'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
const lib = (f) => import(pathToFileURL(join(process.cwd(), 'scripts', f)).href)
const { launchDevApp } = await lib('lib/app-launcher.mjs'),
  { requestSmokeCommand } = await lib('lib/smoke-command-client.mjs'),
  { createUiDriver } = await lib('lib/ui-driver.mjs'),
  { connectBackend, request } = await lib('smoke-recording-session.mjs'),
  { startFakeCaptionService } = await lib('lib/fake-caption-service.mjs')
// On the owner's Mac only under the device guard. A hosted Mac has no camera, microphone or screen of anybody.
const HOSTED =
    process.env.GITHUB_ACTIONS === 'true' ||
    (process.platform === 'win32' && process.env.CLEAN_VM === 'win11'),
  PATTERN = process.env.SOURCE === 'pattern'
if (
  !HOSTED &&
  (!process.env.GUARD_PROOF || !/videorc-guarded$/.test(process.env.VIDEORC_GPUI_APP_BINARY ?? ''))
) {
  console.log('STOP: only run.py may start this, with the device guard')
  process.exit(97)
}
const d = process.env.VIDEORC_SMOKE_OUTPUT_DIR,
  T = process.env.TOOLS,
  P = join(d, 'profile'),
  MIC = 'microphone:coreaudio:4294967295',
  TALK = +(process.env.TALK_S ?? 6)
const wait = (ms) => new Promise((r) => setTimeout(r, ms)),
  t0 = Date.now(),
  at = () => ((Date.now() - t0) / 1000).toFixed(1),
  rows = []
let bad = 0
const say = (ok, t) => {
    bad += !ok
    console.log(`${ok ? 'PASS' : 'FAIL'} ${t}`)
  },
  info = (t) => console.log(`info [${at()}] ${t}`)
const until = async (f, ms, what) => {
  const e = Date.now() + ms
  let v, x
  for (;;) {
    try {
      v = await f()
      if (v) return v
    } catch (y) {
      x = y.message
    }
    if (Date.now() > e) throw new Error(`waited ${ms} ms for ${what}${x ? ` (${x})` : ''}`)
    await wait(60)
  }
}
rmSync(P, { recursive: true, force: true })
mkdirSync(P, { recursive: true })
const session = 'clips-only-session',
  secrets = join(P, 'videorc-secrets.json')
writeFileSync(secrets, JSON.stringify({ 'account:videorc:session': session }))
chmodSync(secrets, 0o600)
const pcm = join(d, 'speech.f32le')
execFileSync(process.env.FFMPEG ?? 'ffmpeg', [
  '-v',
  'error',
  '-nostdin',
  '-y',
  '-i',
  process.env.SPEECH,
  '-ac',
  '1',
  '-ar',
  '48000',
  '-c:a',
  'pcm_f32le',
  '-f',
  'f32le',
  pcm
])
const fake = await startFakeCaptionService({
    smokeSessionToken: session,
    smokeRealtimeToken: 'clips-only-realtime',
    finalText: 'STAND-IN CAPTION',
    chunkText: 'STAND-IN PIECE'
  }),
  seen = []
const proxy = createServer((q, r) => {
  let n = 0
  q.on('data', (b) => (n += b.length))
  q.on('end', () => seen.push({ s: +at(), what: `${q.method} ${q.url.split('?')[0]}`, bytes: n }))
  const o = httpRequest(fake.httpOrigin + q.url, { method: q.method, headers: q.headers }, (a) => {
    r.writeHead(a.statusCode, a.headers)
    a.pipe(r)
  })
  o.on('error', () => r.destroy())
  q.pipe(o)
})
await new Promise((r) => proxy.listen(0, '127.0.0.1', r))
let win = null,
  W = null,
  text = ''
if (!PATTERN) {
  win = spawn(join(T, 'standin'), ['120', '150', '540'], { stdio: ['pipe', 'pipe', 'ignore'] })
  process.on('exit', () => win.kill('SIGKILL'))
  win.stdout.on('data', (b) => (text += b))
  await until(() => /id \d+/.test(text), 10000, 'my window')
  W = `window:screencapturekit:${/id (\d+)/.exec(text)[1]}`
}
let app, ws, c, rpc, ui
const start = async () => {
  app = await launchDevApp({
    timeoutMs: 60000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: () => {},
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: d,
      VIDEORC_SMOKE_OUTPUT_DIR: d,
      VIDEORC_USER_DATA_DIR: P,
      VIDEORC_APP_DATA_DIR: P,
      VIDEORC_PREMIUM_FEATURES: '1',
      VIDEORC_API_BASE_URL: `http://127.0.0.1:${proxy.address().port}`,
      VIDEORC_CAPTION_CONTRACT_TEST: '1',
      VIDEORC_RNNOISE_TEST_PCM_PATH: pcm
    }
  })
  const b = app.connections['backend-ready'],
    s = app.connections['preview-motion-ready']
  ws = await connectBackend({ ...b, token: b.adminToken ?? b.token }, 30000)
  rpc = (m, p = {}) => request(ws, 20000, m, p)
  c = (n, p = {}, ms = 30000) => requestSmokeCommand(s, n, p, { timeoutMs: ms })
  ui = createUiDriver(s, { app: 'gpui' })
}
const early = (n, p) => until(async () => (await c(n, p)) ?? true, 20000, n)
const clips = () =>
  until(
    async () => {
      const s = await rpc('recording.status')
      return s.state === 'recording' && s.replayOnly && s.sessionId ? s : null
    },
    25000,
    'Clips to run alone'
  )
// What left the app so far. Usage reports settle minutes after a stream and carry no sound: counted apart.
const sent = () => {
  const f = fake.state
  return {
    asked: f.realtimeTokenRequests,
    opened: f.realtimeUpgradeAttempts,
    frames: f.audioAppends,
    bytes: f.audioBytes,
    pieces: f.chunkRequests,
    settled: f.usageReports
  }
}
const minus = (a, b) => Object.fromEntries(Object.keys(a).map((k) => [k, a[k] - b[k]])),
  nothing = (x) => !x.asked && !x.opened && !x.frames && !x.pieces,
  words = (x) =>
    `streams asked for ${x.asked}, opened ${x.opened}, sound frames ${x.frames} (${x.bytes} bytes), pieces ${x.pieces}, minutes settled ${x.settled}`
const talk = async (id) => {
  let packets = 0
  for (const e = Date.now() + TALK * 1000; Date.now() < e; )
    packets += (
      await c('backend-debug-rpc', {
        method: 'audio.test.inject-pcm',
        params: { sessionId: id, durationMs: 2000, rawPeak: 0.4 },
        timeoutMs: 20000
      })
    ).packetsGenerated
  return packets
}
const alone = async (name) => {
  const s = await clips(),
    a = sent(),
    n = await talk(s.sessionId)
  await wait(4000)
  const x = minus(sent(), a),
    still = (await rpc('recording.status')).replayOnly === true
  rows.push({ name, ...x })
  say(
    nothing(x) && n > 0 && still,
    `${name}, only Clips running, ${TALK} s of speech (${n} sound packets in the app): ${nothing(x) ? 'nothing sent' : 'SENT'}; ${words(x)}${still ? '' : '; Clips was NOT alone the whole time'}`
  )
  return s
}
const safe = async () => {
  let v = (await rpc('ui.settings.get', { keys: ['videorc.captureConfig'] })).entries?.[
    'videorc.captureConfig'
  ]
  if (typeof v === 'string') v = JSON.parse(v)
  const x = v?.sources
  if (!x) throw new Error('STOP: the app names no sources, nothing recorded')
  const pic = [x.windowId, x.screenId].filter(Boolean),
    pattern = PATTERN && (await c('studio-state')).testPattern === true
  if (
    x.microphoneId !== MIC ||
    (PATTERN ? pic.length || !pattern : !pic.length || pic.some((i) => i !== W)) ||
    (x.cameraId && x.cameraOff !== true) ||
    v.streamEnabled ||
    x.systemAudioId
  )
    throw new Error(
      `STOP: another source or a livestream is picked, nothing recorded: ${JSON.stringify({ ...x, stream: v.streamEnabled }).slice(0, 300)}`
    )
}
const take = async (name, how) => {
  await safe()
  const a = sent(),
    from = Date.now()
  let first = null
  const eye = setInterval(() => {
    const x = minus(sent(), a)
    if (first === null && (x.frames || x.pieces)) first = Date.now() - from
  }, 20)
  await c('studio-record', { timeoutMs: 25000 }, 35000)
  const s = await until(
      async () => {
        const s = await rpc('recording.status')
        return s.state === 'recording' && !s.replayOnly ? s : null
      },
      15000,
      'a real recording'
    ),
    up = Date.now() - from
  await talk(s.sessionId)
  await wait(3500)
  const x = minus(sent(), a)
  clearInterval(eye)
  const ok = how === 'stream' ? x.opened > 0 && x.frames > 0 : x.pieces > 0
  rows.push({ name: `${name}, recording`, ...x, first })
  say(
    ok,
    `${name}, recording: ${ok ? `starts by itself, first sound out ${first} ms after Record (recording itself after ${up} ms)` : 'NOTHING SENT'}; ${words(x)}`
  )
  const b = sent()
  await c('studio-stop', { timeoutMs: 30000 }, 40000)
  await clips()
  await wait(5000)
  info(`${name}, the 5 s around the stop: ${words(minus(sent(), b))}`)
  await alone(`${name}, after the recording`)
}
// On a small screen the control can sit below the window's edge: scroll a notch at a time, as smoke-first-run-gpui does.
const press = async (sel) => {
  for (let notch = 0; ; notch++)
    try {
      return await ui.click(sel)
    } catch (e) {
      if (!/outside the window|scroll it into view/.test(e.message) || notch >= 12) throw e
      await ui.scroll(undefined, { dy: 200 })
      await wait(400)
    }
}
const captions = async (on) => {
  await ui.openTab('captions', { waitFor: { id: 'captions-enabled' } })
  if ((await ui.isChecked({ id: 'captions-enabled' })) !== on)
    await press({ id: 'captions-enabled' })
  await until(
    async () => (await ui.isChecked({ id: 'captions-enabled' })) === on,
    5000,
    `the captions switch ${on ? 'on' : 'off'}`
  )
}
const page = async (when) => {
  const line = await ui.readText({ id: 'captions-switch-line' }).catch((e) => `? ${e.message}`),
    retry = await ui.waitFor({ id: 'captions-retry' }, { timeoutMs: 400 }).then(
      () => true,
      () => false
    ),
    st = await rpc('captions.status.get')
  info(
    `Captions page ${when}: "${line}", Retry ${retry ? 'shown' : 'not shown'}, engine says ${st.state}${st.reasonCode ? ` (${st.reasonCode})` : ''}`
  )
  return { line, retry }
}
const point = async (when) => {
  const p = await rpc('point.get')
  info(
    `Point ${when}: on ${p.enabled}, hears ${p.hearing?.on}${p.hearing?.reasonCode ? ` (${p.hearing.reasonCode})` : ''}`
  )
  return p
}
try {
  await start()
  await early('studio-capture-configure', {
    config: { replayBuffer: { enabled: false, explicit: true } }
  })
  await early('studio-replay-buffer', { armed: false, seconds: 30 })
  await early('select-camera-device', { off: true, settleMs: 0 })
  await early('select-microphone-device', { microphoneId: MIC })
  if (PATTERN) await early('enable-synthetic-source', { settleMs: 500 })
  else await early('select-screen-device', { sourceId: W, settleMs: 500 })
  await c('studio-scene-layout', { patch: { layoutPreset: 'screen-only' } })
  await early('studio-ai-consent', { consent: true })
  await c('studio-capture-configure', {
    config: {
      recordEnabled: true,
      streamEnabled: false,
      video: { preset: 'custom', width: 1280, height: 720, fps: 30, bitrateKbps: 4000 },
      replayBuffer: { enabled: true, explicit: true }
    }
  })
  await c('studio-replay-buffer', { armed: true, seconds: 30 })
  await clips()
  await safe()
  await wait(1500)
  await alone('Everything off')
  await captions(true)
  await alone('Captions on, fast stream')
  const p1 = await page('with only Clips')
  say(
    /Starts with your next recording or livestream/.test(p1.line) && !p1.retry,
    `the Captions page says it waits for the next recording: "${p1.line}", Retry ${p1.retry ? 'shown' : 'not shown'}`
  )
  await take('Captions on, fast stream', 'stream')
  fake.state.realtimeAvailable = false
  fake.state.realtimeFailureCode = 'captions-realtime-disabled'
  await take('Captions on, stream refused', 'pieces')
  await captions(false)
  await ui.openTab('studio')
  if (!(await rpc('point.get')).enabled)
    await press({ gpui: { label: 'Point', role: 'button' } })
  await until(async () => (await rpc('point.get')).enabled, 8000, 'Point to be on')
  await alone('Point on')
  const q = await point('with only Clips')
  say(
    q.hearing?.on === false && q.hearing?.reasonCode === 'no-capture',
    `Point says it listens once you record or go live (hears ${q.hearing?.on}, ${q.hearing?.reasonCode ?? 'no reason'})`
  )
  const k = fake.state.chunkPurposes.length
  await take('Point on', 'pieces')
  info(
    `what Point's pieces were for: ${JSON.stringify([...new Set(fake.state.chunkPurposes.slice(k))])}`
  )
  // As most people have it: everything left on, the app opened again, Clips comes on by itself.
  await captions(true)
  fake.state.realtimeAvailable = true
  await wait(1000)
  ws.close()
  await app.stop()
  await wait(800)
  const l = sent()
  await start()
  if (PATTERN) await early('enable-synthetic-source', { settleMs: 500 })
  await clips()
  await alone('Captions and Point left on, the app opened again')
  const x = minus(sent(), l)
  say(nothing(x), `from the launch on: ${words(x)}`)
  await point('after the launch')
} catch (e) {
  say(false, `the run stopped: ${e.message}`)
} finally {
  try {
    ws?.close()
  } catch {}
  await app?.stop().catch(() => {})
  win?.kill('SIGTERM')
  proxy.close()
  await fake.close()
  const sum = {}
  for (const s of seen) {
    const k = s.what
    ;(sum[k] ??= [0, 0])[0]++
    sum[k][1] += s.bytes
  }
  writeFileSync(join(d, 'clipsonly.json'), JSON.stringify({ rows, seen }, null, 1))
  console.log(
    `info every request the app made in the whole run: ${
      Object.entries(sum)
        .map(([k, [n, b]]) => `${k} x${n} (${b} bytes)`)
        .join('; ') || 'none'
    }`
  )
  process.exit(bad ? 1 : 0)
}
