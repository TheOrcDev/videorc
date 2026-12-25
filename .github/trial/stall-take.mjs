// Trial only, never merged. Records takes of the test picture through the dev app, pauses the engine
// process once for 0.7 s in the middle, waits for the automatic quality check and repair, then
// measures the recorded file and the repaired one. Run from the root of the tree under test.
import { execFileSync, spawn } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { cpus, loadavg, tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { pathToFileURL } from 'node:url'

const lib = (name) => import(pathToFileURL(resolve('scripts', name)).href)
const { launchDevApp } = await lib('lib/app-launcher.mjs')
const { resolveFinalRecordingPath } = await lib('lib/final-recording-path.mjs')
const { requestSmokeCommand } = await lib('lib/smoke-command-client.mjs')
const { readFinalBridgeCounters } = await lib('lib/recording-final-counters.mjs')
const { connectBackend, request } = await lib('smoke-recording-session.mjs')

const out = resolve(process.env.STALL_OUT)
const appFfmpeg = resolve(process.env.STALL_APP_FFMPEG) // the one the app ships
const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobe = ffmpeg.replace(/ffmpeg$/, 'ffprobe')
const PAUSE_MS = Number(process.env.STALL_PAUSE_MS ?? 700)
const T = 90_000
const FPS = 30
// seconds, pause in the middle or not
const TAKES = (process.env.STALL_TAKES ?? '20:no,20:yes,50:yes,90:yes').split(',').map((t) => {
  const [seconds, pause] = t.split(':')
  return {
    seconds: Number(seconds),
    pause: pause === 'yes',
    name: `${seconds}s-${pause === 'yes' ? 'paused' : 'plain'}`
  }
})
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const median = (a) => (a.length ? [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)] : null)
const r1 = (x) => (x == null ? null : Math.round(x * 10) / 10)

mkdirSync(out, { recursive: true })
const userDataDir = mkdtempSync(join(tmpdir(), 'videorc-stall-'))
const databasePath = join(userDataDir, 'videorc.sqlite3')

function run(command, args, { binary = false } = {}) {
  return execFileSync(command, args, {
    maxBuffer: 1 << 30,
    encoding: binary ? 'buffer' : 'utf8',
    stdio: ['ignore', 'pipe', 'inherit']
  })
}

// ---------------------------------------------------------------- measuring a file
const BANNER = { x: 0.7, y: 0.7, w: 0.2, h: 0.2 }

function measure(file) {
  const probe = JSON.parse(
    run(ffprobe, ['-v', 'error', '-show_streams', '-show_format', '-of', 'json', file])
  )
  const video = probe.streams.find((s) => s.codec_type === 'video')
  const audio = probe.streams.find((s) => s.codec_type === 'audio')
  const pts = run(ffprobe, [
    '-v',
    'error',
    '-select_streams',
    'v:0',
    '-show_entries',
    'frame=best_effort_timestamp_time',
    '-of',
    'csv=p=0',
    file
  ])
    .split('\n')
    .map((l) => Number.parseFloat(l))
    .filter(Number.isFinite)
  // One cell per pixel of the 64-wide test picture (the app crops it to 16:9). The white bar stands
  // at number % 64 and the ground's brightness at number % 12: together the number, modulo 192.
  const raw = run(
    ffmpeg,
    [
      '-v',
      'error',
      '-i',
      file,
      '-map',
      '0:v:0',
      '-vf',
      'format=rgb24,scale=64:36:flags=area',
      '-fps_mode',
      'passthrough',
      '-f',
      'rawvideo',
      'pipe:1'
    ],
    { binary: true }
  )
  const size = 64 * 36 * 3
  const count = raw.length / size
  if (count !== pts.length)
    console.log(`  note: ${count} pictures decoded, ${pts.length} times read`)
  const frames = []
  let last = null
  for (let i = 0; i < Math.min(count, pts.length); i++) {
    const cell = (x, y) => {
      const o = i * size + (y * 64 + x) * 3
      return [raw[o], raw[o + 1], raw[o + 2]]
    }
    const white = []
    const ground = []
    for (let x = 0; x < 64; x++) {
      let rows = 0
      for (let y = 0; y < 24; y++) {
        const [r, g, b] = cell(x, y)
        if (Math.min(r, g, b) > 215) rows++
        else if (Math.abs(g - r - 18) < 7 && Math.abs(b - r - 36) < 8) ground.push(r)
      }
      white.push(rows >= 6)
    }
    let banner = 0
    for (let y = 26; y < 32; y++)
      for (let x = 46; x < 56; x++) {
        const [r, g, b] = cell(x, y)
        banner += (r + b - 2 * g) / 60
      }
    // Readable only when the bar is 7 whole cells and the ground sits on one of its 12 steps.
    let phase = null
    for (let x = 0; x < 64 && phase == null; x++) {
      if (
        !white[(x + 63) % 64] &&
        white[x] &&
        [1, 2, 3, 4, 5, 6].every((d) => white[(x + d) % 64]) &&
        !white[(x + 7) % 64]
      )
        phase = (x + 3) % 64
    }
    const level = ground.length > 100 ? (median(ground) - 44) / 12 : null
    const step =
      level != null && Math.abs(level - Math.round(level)) < 0.3 ? Math.round(level) : null
    let number = null
    if (phase != null && step != null && step >= 0 && step < 12) {
      for (let n = phase; n < 192; n += 64) if (n % 12 === step) number = n
    }
    if (number != null) {
      if (last != null) number = last + ((((number - last) % 192) + 192) % 192)
      // A step back (a blend read as a number) would count as almost a whole round.
      if (last != null && number - last > 150) number = null
      else last = number
    }
    frames.push({ at: pts[i], number, banner })
  }
  let hole = { ms: 0, at: null }
  let gaps = 0
  for (let i = 1; i < frames.length; i++) {
    const ms = (frames[i].at - frames[i - 1].at) * 1000
    if (ms > 1500 / FPS) gaps++
    if (ms > hole.ms) hole = { ms, at: frames[i - 1].at }
  }
  let repeats = 0
  let longestRepeat = 0
  let streak = 0
  for (let i = 1; i < frames.length; i++) {
    const same = frames[i].number != null && frames[i].number === frames[i - 1].number
    repeats += same ? 1 : 0
    streak = same ? streak + 1 : 0
    longestRepeat = Math.max(longestRepeat, streak)
  }
  const packets = run(ffprobe, [
    '-v',
    'error',
    '-select_streams',
    'a:0',
    '-show_packets',
    '-show_data_hash',
    'md5',
    '-show_entries',
    'packet=pts_time,duration_time,data_hash',
    '-of',
    'json',
    file
  ])
  const sound = JSON.parse(packets).packets.map((p) => ({
    at: Number(p.pts_time),
    ms: Number(p.duration_time) * 1000,
    hash: p.data_hash
  }))
  let soundGapMs = 0
  for (let i = 1; i < sound.length; i++) {
    soundGapMs = Math.max(soundGapMs, (sound[i].at - sound[i - 1].at) * 1000 - sound[i - 1].ms)
  }
  // The sound's own marks, on the file's clock (async fills any hole with silence).
  const pcm = run(
    ffmpeg,
    [
      '-v',
      'error',
      '-i',
      file,
      '-map',
      '0:a:0',
      '-af',
      'aresample=async=1:first_pts=0',
      '-ac',
      '1',
      '-ar',
      '48000',
      '-f',
      's16le',
      'pipe:1'
    ],
    { binary: true }
  )
  const samples = new Int16Array(
    pcm.buffer.slice(pcm.byteOffset, pcm.byteOffset + (pcm.length & ~1))
  )
  const tones = []
  let quietSince = -1e9
  for (let ms = 0; (ms + 1) * 48 <= samples.length; ms++) {
    let peak = 0
    for (let i = ms * 48; i < (ms + 1) * 48; i++) peak = Math.max(peak, Math.abs(samples[i]))
    if (peak > 1000) {
      if (ms - quietSince > 300) tones.push(ms / 1000)
      quietSince = ms
    }
  }
  const flashes = []
  for (let i = 1; i < frames.length; i++) {
    if (frames[i].banner > 255 && frames[i - 1].banner <= 255) flashes.push(frames[i].at)
  }
  const marks = flashes.map((flash) => {
    const tone = tones.reduce(
      (b, t) => (b == null || Math.abs(t - flash) < Math.abs(b - flash) ? t : b),
      null
    )
    return tone != null && Math.abs(tone - flash) < 0.95
      ? { flash, tone, soundLateMs: r1((tone - flash) * 1000) }
      : { flash, tone: null, soundLateMs: null }
  })
  const span = frames.length ? frames.at(-1).at - frames[0].at : 0
  return {
    frames,
    sound,
    summary: {
      codec: `${video.codec_name} ${video.width}x${video.height} ${video.avg_frame_rate} ${video.bit_rate ?? '?'} bit/s`,
      pictures: frames.length,
      expectedPictures: Math.round(span * FPS) + 1,
      readableNumbers: frames.filter((f) => f.number != null).length,
      firstPictureS: frames[0]?.at,
      lastPictureS: frames.at(-1)?.at,
      longestHoleMs: r1(hole.ms),
      longestHoleAtS: hole.at,
      holes: gaps,
      repeatedPictures: repeats,
      longestRepeat,
      soundStartS: Number(audio?.start_time),
      soundEndS: sound.length ? sound.at(-1).at + sound.at(-1).ms / 1000 : null,
      soundGapMs: r1(soundGapMs),
      durationS: Number(probe.format.duration),
      marks,
      flashes: flashes.length,
      tones: tones.length
    }
  }
}

/** How far each picture and each sound packet moved between two files. */
function moved(before, after) {
  const byNumber = new Map()
  for (const f of after.frames)
    if (f.number != null && !byNumber.has(f.number)) byNumber.set(f.number, f.at)
  const seen = new Set()
  const pictures = []
  for (const f of before.frames) {
    if (f.number == null || seen.has(f.number)) continue
    seen.add(f.number)
    if (byNumber.has(f.number))
      pictures.push({ at: f.at, ms: (byNumber.get(f.number) - f.at) * 1000 })
  }
  const count = new Map()
  for (const p of [...before.sound, ...after.sound]) count.set(p.hash, (count.get(p.hash) ?? 0) + 1)
  const byHash = new Map(after.sound.map((p) => [p.hash, p.at]))
  const sounds = before.sound
    .filter((p) => count.get(p.hash) === 2 && byHash.has(p.hash))
    .map((p) => ({ at: p.at, ms: (byHash.get(p.hash) - p.at) * 1000 }))
  const { longestHoleAtS, longestHoleMs } = before.summary
  const holeAt = longestHoleMs > 100 ? longestHoleAtS : Infinity
  const side = (list, test) => {
    const ms = list.filter((x) => test(x.at)).map((x) => x.ms)
    return ms.length
      ? {
          matched: ms.length,
          medianMs: r1(median(ms)),
          minMs: r1(Math.min(...ms)),
          maxMs: r1(Math.max(...ms))
        }
      : { matched: 0 }
  }
  const result = {
    picturesBeforeHole: side(pictures, (at) => at <= holeAt),
    picturesAfterHole: side(pictures, (at) => at > holeAt),
    soundBeforeHole: side(sounds, (at) => at <= holeAt),
    soundAfterHole: side(sounds, (at) => at > holeAt),
    soundPacketsSameBytes: `${before.sound.filter((p) => byHash.has(p.hash)).length} of ${before.sound.length}`
  }
  const change = (p, s) => (p.matched && s.matched ? r1(s.medianMs - p.medianMs) : null)
  result.soundAgainstPictureChangeMs = {
    beforeHole: change(result.picturesBeforeHole, result.soundBeforeHole),
    afterHole: change(result.picturesAfterHole, result.soundAfterHole)
  }
  return result
}

const lateMs = (m) => m.summary.marks.map((k) => k.soundLateMs).filter((x) => x != null)

if (process.env.STALL_MEASURE) {
  const [a, b] = process.env.STALL_MEASURE.split(',').map((f) => measure(f))
  console.log(
    JSON.stringify({
      a: a.summary,
      late: lateMs(a),
      b: b?.summary,
      bLate: b && lateMs(b),
      moved: b && moved(a, b)
    })
  )
  process.exit(0)
}

// ---------------------------------------------------------------- the app's own repair command, by hand
function repairArgs(input, output, encoder) {
  const quality =
    encoder === 'h264_videotoolbox'
      ? ['-q:v', '65', '-allow_sw', '1']
      : encoder === 'libx264'
        ? ['-crf', '18', '-preset', 'medium', '-threads', '1']
        : []
  return [
    '-y',
    '-hide_banner',
    '-loglevel',
    'error',
    '-filter_threads',
    '1',
    '-filter_complex_threads',
    '1',
    '-i',
    input,
    '-map',
    '0',
    '-map',
    '-0:d',
    '-map_chapters',
    '0',
    '-vf',
    `minterpolate=fps=${FPS}:mi_mode=mci:mc_mode=aobmc`,
    '-c:v',
    encoder,
    ...quality,
    '-pix_fmt',
    'yuv420p',
    '-color_primaries',
    'bt709',
    '-color_trc',
    'bt709',
    '-colorspace',
    'bt709',
    '-color_range',
    'tv',
    '-c:a',
    'copy',
    '-movflags',
    '+faststart',
    output
  ]
}

// ---------------------------------------------------------------- the app
const bannerPath = join(out, 'mark.png')
const tonePath = join(out, 'mark.wav')
run(ffmpeg, [
  '-v',
  'error',
  '-y',
  '-f',
  'lavfi',
  '-i',
  'color=c=magenta:s=640x360',
  '-frames:v',
  '1',
  bannerPath
])
run(ffmpeg, [
  '-v',
  'error',
  '-y',
  '-f',
  'lavfi',
  '-i',
  'sine=frequency=1000:sample_rate=48000:duration=0.15',
  '-af',
  'volume=6',
  '-ac',
  '2',
  tonePath
])

const encoders = run(appFfmpeg, ['-hide_banner', '-encoders'])
const encoder = ['libx264', 'h264_videotoolbox', 'h264_mf', 'libopenh264'].find((e) =>
  encoders.includes(` ${e} `)
)
console.log(
  `FFmpeg for the app: ${run(appFfmpeg, ['-version']).split('\n')[0]}; the repair would use ${encoder}; minterpolate ${run(appFfmpeg, ['-hide_banner', '-filters']).includes('minterpolate') ? 'is there' : 'is MISSING'}`
)

const launch = await launchDevApp({
  env: {
    PATH: `${dirname(appFfmpeg)}:${process.env.PATH}`,
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    VIDEORC_SMOKE_STATE_DIR: out,
    VIDEORC_SMOKE_OUTPUT_DIR: out,
    VIDEORC_USER_DATA_DIR: userDataDir,
    VIDEORC_DATABASE_PATH: databasePath
  },
  timeoutMs: Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? T),
  requiredMarkers: ['backend-ready', 'preview-motion-ready'],
  onLine: (line) => {
    if (/quality|repair|panick|re-anchor|schedule/i.test(line))
      console.log(`  app: ${line.slice(0, 400)}`)
  }
})
const results = []
let failed = false
try {
  const ws = await connectBackend(launch.connections['backend-ready'], T)
  const smoke = launch.connections['preview-motion-ready']
  const pids = run('pgrep', ['-x', 'videorc-backend']).trim().split('\n')
  if (pids.length !== 1) throw new Error(`expected one engine process, found ${pids.length}`)
  const enginePid = Number(pids[0])

  const importAsset = async (path, method) => {
    const until = Date.now() + 30_000
    while (true) {
      const { capabilityId } = await requestSmokeCommand(
        smoke,
        'authorize-smoke-resource',
        { path, kind: 'input-file' },
        { timeoutMs: T }
      )
      try {
        return await request(ws, T, method, { sourceCapability: capabilityId })
      } catch (error) {
        if (!/already being imported/.test(error?.message ?? '') || Date.now() > until) throw error
        await sleep(200)
      }
    }
  }
  const banner = await importAsset(bannerPath, 'banners.importImage')
  const tone = await importAsset(tonePath, 'sounds.import')
  await request(ws, T, 'banners.update', { id: banner.id, horizontal: BANNER })
  await request(ws, T, 'banners.hide', {})

  // The app holds the quality check back while the load is above the number of cores. Clips off and
  // the finished takes alone leave a small hosted machine quiet enough.
  const hook = `await waitFor('[data-videorc-tab-trigger="studio"]', 60000); return window.__videorcSmokeSetReplayBuffer?.(false, 30) ?? null`
  const clips = await requestSmokeCommand(smoke, 'eval-js', { code: hook }, { timeoutMs: T }).catch(
    (e) => ({ result: String(e.message) })
  )
  console.log(`Clips switched off: ${JSON.stringify(clips?.result)}`)

  let checkNeverCame = false
  for (const take of TAKES) {
    console.log(`\n=== ${take.name}`)
    const row = { take: take.name }
    results.push(row)
    try {
      await sleep(3000)
      const { capabilityId } = await requestSmokeCommand(
        smoke,
        'authorize-smoke-resource',
        { kind: 'output-directory', path: out },
        { timeoutMs: T }
      )
      const started = await request(ws, T, 'session.start', {
        sources: { testPattern: true },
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
          outputDirectoryCapability: capabilityId,
          video: {
            preset: 'tutorial-1080p30',
            width: 1920,
            height: 1080,
            fps: FPS,
            bitrateKbps: 6000
          },
          rtmp: { preset: 'custom', serverUrl: '', streamKey: '' }
        }
      })
      if (started.state !== 'recording')
        throw new Error(`session.start: ${started.state} ${started.message ?? ''}`)
      const t0 = performance.now()
      const until = (ms) => sleep(Math.max(0, t0 + ms - performance.now()))
      const mark = async () => {
        await Promise.all([
          request(ws, T, 'banners.show', { id: banner.id }),
          request(ws, T, 'sounds.play', { id: tone.id })
        ])
        await sleep(400)
        await request(ws, T, 'banners.hide', {})
      }
      const middle =
        Math.floor(take.seconds / 2) * 1000 + (Math.floor(take.seconds / 2) % 2 ? 0 : 1000)
      const marks = []
      for (let at = 2000; at < take.seconds * 1000 - 1000; at += 2000) marks.push(at)
      let paused = !take.pause
      for (const at of marks) {
        if (!paused && at > middle) {
          await until(middle)
          process.kill(enginePid, 'SIGSTOP')
          const from = performance.now()
          try {
            await sleep(PAUSE_MS)
          } finally {
            process.kill(enginePid, 'SIGCONT')
          }
          row.pausedMs = Math.round(performance.now() - from)
          row.pausedAtS = r1((from - t0) / 1000)
          paused = true
          // One mark right behind the pause.
          await sleep(150)
          await mark()
          continue
        }
        await until(at)
        await mark()
      }
      await until(take.seconds * 1000)
      const stats = await request(ws, T, 'diagnostics.stats')
      const stopped = await request(ws, T, 'session.stop')
      const stoppedAt = Date.now()
      const sessionId = stopped.sessionId ?? started.sessionId
      const listHealthEvents = (id) =>
        request(ws, T, 'sessions.healthEvents.list', { sessionId: id, limit: 200 })
      let counters = {}
      try {
        counters = await readFinalBridgeCounters({ sessionId, listHealthEvents })
      } catch (error) {
        const lines = (await listHealthEvents(sessionId)).events ?? []
        row.countersUnread = `${error.message}: ${lines.find((e) => e.code === 'recording-frame-accounting')?.message ?? lines.map((e) => e.code).join(', ')}`
      }
      row.furthestBehindMs = r1(stats.encoderBridgeDeadlineLagMaxMs)
      row.leftOutMs = counters.encoderBridgeScheduleSkippedMs
      row.skippedPictures = counters.encoderBridgeOutputPreEncodeSkippedFrames
      const file = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 120_000 })
      const recorded = join(out, `${take.name}-recorded.mp4`)
      copyFileSync(file, recorded)

      // The app waits 30 s after Stop, checks the file and, when it isn't clean, repairs it.
      const pendingUntil = stoppedAt + (checkNeverCame ? 90_000 : 8 * 60_000)
      const runBudget =
        Math.max(60, take.seconds * 3) * 1000 + Math.max(180, take.seconds * 6) * 1000 + 60_000
      let runningSince = null
      const loads = []
      let job = null
      while (true) {
        try {
          const db = new DatabaseSync(databasePath, { readOnly: true })
          job =
            db.prepare('SELECT * FROM repair_jobs ORDER BY created_at DESC LIMIT 1').get() ?? null
          db.close()
        } catch (error) {
          job = { status: 'unread', reason: String(error.message) }
        }
        if (
          ['completed', 'failed', 'cancelled'].includes(job?.status) &&
          Date.parse(job.created_at) > stoppedAt - 60_000
        )
          break
        if (job?.status === 'running') runningSince ??= Date.now()
        if (runningSince ? Date.now() > runningSince + runBudget : Date.now() > pendingUntil) break
        if (!runningSince) loads.push(r1(loadavg()[0]))
        await sleep(1000)
      }
      if (!runningSince && !['completed', 'failed'].includes(job?.status)) checkNeverCame = true
      row.waitedForQuiet = {
        cores: cpus().length,
        loadAtStop: loads[0],
        loadWhenStarted: loads.at(-1),
        startedAfterStopS: runningSince ? Math.round((runningSince - stoppedAt) / 1000) : null
      }
      row.check = {
        state: job?.status ?? 'no check seen',
        reason: job?.reason ?? null,
        outcome: job?.outcome_json ? JSON.parse(job.outcome_json) : null,
        sameFile: job?.file_path === file,
        endedAfterStopS: Math.round((Date.now() - stoppedAt) / 1000)
      }
      row.words = ((await listHealthEvents(sessionId)).events ?? [])
        .filter((e) => /quality|freez|frozen|repair/i.test(e.code ?? ''))
        .map((e) => `${e.level} ${e.code}: ${e.message}`)

      const before = measure(recorded)
      row.recorded = before.summary
      row.recordedSoundLateMs = { median: median(lateMs(before)), all: lateMs(before) }
      const status = row.check.outcome?.status
      if (status === 'repaired') {
        const repaired = join(out, `${take.name}-repaired.mp4`)
        copyFileSync(file, repaired)
        const after = measure(repaired)
        row.repaired = after.summary
        row.repairedSoundLateMs = { median: median(lateMs(after)), all: lateMs(after) }
        row.moved = moved(before, after)
      } else if (take.pause && take.seconds <= Number(process.env.STALL_BY_HAND_MAX_S ?? 20)) {
        // The app kept its file. The same command by hand, without the app's time limit.
        const byHand = join(out, `${take.name}-repaired-by-hand.mp4`)
        const at = Date.now()
        const code = await new Promise((done) => {
          const child = spawn(appFfmpeg, repairArgs(recorded, byHand, encoder), {
            stdio: 'inherit'
          })
          const late = setTimeout(() => child.kill('SIGKILL'), 20 * 60_000)
          child.on('close', (c, s) => {
            clearTimeout(late)
            done(c ?? s)
          })
        })
        row.byHand = {
          code,
          tookS: Math.round((Date.now() - at) / 1000),
          appLimitS: Math.max(180, take.seconds * 6)
        }
        if (code === 0 && existsSync(byHand)) {
          const after = measure(byHand)
          row.byHand.file = after.summary
          row.byHand.soundLateMs = { median: median(lateMs(after)), all: lateMs(after) }
          row.byHand.moved = moved(before, after)
        }
      }
    } catch (error) {
      failed = true
      row.error = String(error?.stack ?? error)
      await request(ws, T, 'session.stop').catch(() => {})
    }
    console.log(JSON.stringify(row, null, 1))
    writeFileSync(join(out, 'stall-results.json'), JSON.stringify(results, null, 1))
  }
} finally {
  await launch.stop()
}
process.exit(failed ? 1 : 0)
