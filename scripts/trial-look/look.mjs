// TRIAL BRANCH ONLY: every new background in the running native app on a hosted Linux machine.
// Test pattern as the screen, camera off, an isolated profile. look.mjs <out>
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'

import { launchDevApp } from '../lib/app-launcher.mjs'
import { requestSmokeCommand } from '../lib/smoke-command-client.mjs'
import { createUiDriver } from '../lib/ui-driver.mjs'
import { connectBackend, request } from '../smoke-recording-session.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const out = resolve(process.argv[2])
const work = resolve(process.env.LOOK_WORK)
mkdirSync(out, { recursive: true })
const ff = (args) => execFileSync('/usr/bin/ffmpeg', ['-y', '-nostdin', '-v', 'error', ...args])
const load = (name) => JSON.parse(readFileSync(join(here, `${name}.json`), 'utf8'))
const failures = []
const results = []
const say = (...parts) => console.log(new Date().toISOString().slice(11, 19), ...parts)
const step = async (name, run) => {
  try {
    const value = await run()
    say('OK', name)
    return value
  } catch (error) {
    const text = String(error?.message ?? error)
      .replace(/https?:\S+|wss?:\S+/g, '<link>')
      .slice(0, 500)
    failures.push(`${name}: ${text}`)
    say('FAIL', name, text)
    return null
  }
}
const until = async (what, check, ms = 60000) => {
  const end = Date.now() + ms
  let last
  while (Date.now() < end) {
    last = await check()
    if (last) return last
    await sleep(250)
  }
  throw new Error(`timed out: ${what}`)
}
const filesNamed = (dir, name) =>
  readdirSync(dir, { recursive: true })
    .filter((file) => file.endsWith(name))
    .map((file) => join(dir, file))
const videos = (dir) =>
  readdirSync(dir, { recursive: true })
    .filter((file) => /\.(mp4|mkv|mov)$/.test(file))
    .map((file) => join(dir, file))

/** The app on `profile`, drawing at `level`. */
async function open(profile, level) {
  const state = join(work, profile)
  mkdirSync(state, { recursive: true })
  const lines = []
  const app = await launchDevApp({
    timeoutMs: 180000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: state,
      VIDEORC_SMOKE_OUTPUT_DIR: state,
      VIDEORC_USER_DATA_DIR: join(state, 'profile'),
      VIDEORC_DATABASE_PATH: join(state, 'profile', 'videorc.sqlite3'),
      VIDEORC_TRIAL_LOOK_LEVEL: level
    },
    // Only the drawing's own lines are kept: nothing with a link or a token.
    onLine: (line) => {
      if (
        /live background|adapter|Selected GPU|panicked/i.test(line) &&
        !/token|https?:|wss?:/i.test(line)
      )
        lines.push(line)
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const cmd = (name, params = {}, timeoutMs = 60000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  const ws = await connectBackend(app.connections['backend-ready'], 60000)
  const rpc = (method, params = {}) => request(ws, 60000, method, params)
  const ui = createUiDriver(smoke, { app: 'gpui' })
  const engine = async () => (await rpc('compositor.status'))?.liveBackground ?? null
  await until(
    'the Studio with its scenes',
    async () => {
      const studio = await cmd('studio-state')
      const scenes = await cmd('studio-scenes-state')
      return (
        studio?.bootstrapped === true &&
        studio?.connection?.state === 'connected' &&
        scenes?.loaded === true
      )
    },
    120000
  )
  await cmd('studio-replay-buffer', { armed: false })
  await cmd('enable-synthetic-source', { settleMs: 0 })
  await cmd('select-camera-device', { off: true, settleMs: 0 })
  const close = async () => {
    ws.close()
    await app.stop()
    const kept = join(out, `engine-${profile}-${level}.log`)
    writeFileSync(kept, lines.join('\n') + '\n')
  }
  return { state, cmd, rpc, ui, engine, close }
}

const shot = (name) => {
  const png = join(work, 'shot.png')
  const run = spawnSync('grim', [png], { encoding: 'utf8' })
  if (run.status !== 0) throw new Error(`grim: ${run.stderr.slice(0, 200)}`)
  ff(['-i', png, '-q:v', '3', join(out, `${name}.jpg`)])
}

/** Pictures of one file at the given seconds, and a small clip. */
function keep(file, name, seconds, clip) {
  const probe = JSON.parse(
    execFileSync(
      '/usr/bin/ffprobe',
      [
        '-v',
        'error',
        '-select_streams',
        'v:0',
        '-count_packets',
        '-show_entries',
        'stream=codec_name,width,height,nb_read_packets,avg_frame_rate:format=duration',
        '-of',
        'json',
        file
      ],
      { encoding: 'utf8' }
    )
  )
  const length = Number(probe.format.duration)
  const at = [...new Set([...seconds, length - 0.4].filter((second) => second < length - 0.2))]
  for (const second of at) {
    ff([
      '-ss',
      second.toFixed(2),
      '-i',
      file,
      '-frames:v',
      '1',
      '-q:v',
      '3',
      join(out, `${name}-${second.toFixed(1).padStart(4, '0')}s.jpg`)
    ])
  }
  if (clip)
    ff([
      '-i',
      file,
      '-an',
      '-vf',
      'scale=640:-2',
      '-c:v',
      'libx264',
      '-crf',
      '30',
      '-pix_fmt',
      'yuv420p',
      '-movflags',
      '+faststart',
      join(out, `${name}.mp4`)
    ])
  return { length, ...probe.streams[0] }
}

/** One take through the app's own Record button path. */
async function take(app, name, wanted, seconds, pictures, clip) {
  const before = new Set(videos(app.state))
  await app.cmd('studio-record', { timeoutMs: 60000 }, 90000)
  await sleep(2500)
  const early = await app.engine()
  await sleep(Math.max(0, seconds * 500 - 2500))
  shot(`app-${name}`)
  await sleep(Math.max(0, seconds * 500 - 1000))
  const late = await app.engine()
  await app.cmd('studio-stop', { timeoutMs: 60000 }, 90000)
  // The .mkv is the app's working file; the finished one takes its place.
  const file = await until(
    'the finished recording',
    () => videos(app.state).find((video) => !before.has(video) && !video.endsWith('.mkv')),
    90000
  )
  await sleep(1500)
  const video = keep(file, name, pictures, clip)
  results.push({ name, early, late, video })
  say('TAKE', name, JSON.stringify({ early, late, video }))
  for (const [when, status] of [
    ['early', early],
    ['late', late]
  ]) {
    if (status?.id !== wanted)
      throw new Error(`${when}: the engine draws ${status?.id}, not ${wanted}`)
    if (!['shader', 'half'].includes(status.rendering))
      throw new Error(`${when}: ${status.rendering} (${status.reason})`)
  }
}

const LONG = [
  'canyon',
  'frost',
  'pixel-valley',
  'rainy-window',
  'veils-cold-veil',
  'veils-ember',
  'veils-paper'
]
const idOf = (scene) => scene.insert.scenes[0].background.live.id
const put = async (app, scene) => {
  await app.cmd('studio-scene-insert', scene.insert)
  await app.cmd('studio-scene-apply', { ...scene.apply, timeoutMs: 30000 }, 60000)
  await until(
    `${scene.case} on the Preview`,
    async () => (await app.engine())?.id === idOf(scene),
    40000
  )
}

// 1 every new background, whole loops, at full size
const full = await step('app start', () => open('full', 'full'))
if (full) {
  await step('first picture', async () => {
    await sleep(3000)
    shot('app-start')
  })
  for (const name of LONG) {
    const scene = load(name)
    await step(name, async () => {
      await put(full, scene)
      const pictures =
        scene.seconds > 30 ? [0.2, 1, 2, 10, 20, 30, 40] : [0.2, 1, scene.seconds / 2]
      await take(full, name, idOf(scene), scene.seconds, pictures, true)
    })
  }
  await step('images page', async () => {
    await full.ui.openTab('assets')
    await sleep(4000)
    shot('app-images')
    await full.ui.click({ name: 'Adjust style for Pixel Valley' })
    await sleep(2000)
    shot('app-style-pixel-valley')
  })
  await full.close()
}

// 2 the smallest size the guard may choose
const half = await step('app start, half size', () => open('half', 'half'))
if (half) {
  for (const name of LONG) {
    const scene = load(name)
    await step(`${name} at half size`, async () => {
      await put(half, scene)
      await take(half, `half-${name}`, idOf(scene), 5, [0.2, 2], false)
    })
  }
  await half.close()
}

const library = async (app) => {
  const scenes = await app.cmd('studio-scenes-state')
  return (scenes.library ?? []).map((scene) => [scene.id, scene.name, scene.background ?? null])
}

// 3 the library after a real restart: every scene saved in part 1 is there again
await step('scenes are there after a restart', async () => {
  const again = await open('full', 'full')
  try {
    await sleep(3000)
    shot('app-after-restart')
    const kept = await library(again)
    writeFileSync(join(out, 'restart-scenes.json'), JSON.stringify(kept, null, 1))
    say(
      'RESTART',
      JSON.stringify(kept.map(([, name, background]) => [name, background?.assetId ?? null]))
    )
    for (const name of LONG) {
      const wanted = load(name).insert.scenes[0]
      const found = kept.find(([id]) => id === wanted.id)
      if (found?.[2]?.assetId !== wanted.background.assetId)
        throw new Error(`${wanted.name} is not as saved: ${JSON.stringify(found)}`)
    }
  } finally {
    await again.close()
  }
})

// 4 scenes a 0.40.3 user saved with Horizon, in a user's order: the library is in
// the database before this app starts. Never written while an app runs.
await step('old Horizon scenes', async () => {
  const old = load('old-horizon')
  const first = await open('old', 'full')
  await sleep(5000)
  await first.close()
  // Nothing of this first start may still wait to be written at the next one.
  const waiting = filesNamed(join(work, 'old'), 'ui-settings-journal.json')
    .map((file) => readFileSync(file, 'utf8'))
    .join('')
  if (waiting.includes('videorc.scenes'))
    throw new Error('the first start left its own library waiting')
  const [[name, text]] = Object.entries(old.put)
  const db = new DatabaseSync(join(work, 'old', 'profile', 'videorc.sqlite3'))
  const done = db
    .prepare(
      "insert into app_settings (key, value_json, updated_at) values (?, ?, '2026-12-20T12:00:00Z') on conflict(key) do update set value_json = excluded.value_json"
    )
    .run(`ui:${name}`, JSON.stringify(text))
  db.close()
  say('WROTE', done.changes, 'library into the closed profile')
  const second = await open('old', 'full')
  try {
    await sleep(3000)
    shot('app-old-horizon-start')
    const kept = await library(second)
    writeFileSync(join(out, 'old-horizon-scenes.json'), JSON.stringify(kept, null, 1))
    say(
      'HORIZON LIBRARY',
      JSON.stringify(kept.map(([, title, background]) => [title, background?.assetId ?? null]))
    )
    for (const id of old.applyEach) {
      await second.cmd('studio-scene-apply', { id, timeoutMs: 30000 }, 60000)
      await sleep(2500)
      const working = (await second.cmd('studio-scenes-state')).workingBackground
      const expected = old.expectBackground[id]
      say('HORIZON', id, JSON.stringify({ working, expected }))
      for (const field of ['assetId', 'dimPercent', 'visibilityPercent']) {
        if (working?.[field] !== expected[field])
          throw new Error(`${id}: ${field} is ${working?.[field]}, not ${expected[field]}`)
      }
      if (working.live?.motion !== expected.live.motion)
        throw new Error(`${id}: motion ${working.live?.motion}`)
      await take(second, id, expected.live.id, 5, [0.2, 2], false)
    }
  } finally {
    await second.close()
  }
})

// 5 captions, chat box, over Paper
await step('words over Paper', async () => {
  const words = load('words-over-paper')
  const app = await open('words', 'full')
  let ear
  try {
    await put(app, words)
    const layout = await app.rpc(words.chatBox.get)
    const merged = { ...layout }
    for (const [key, value] of Object.entries(words.chatBox.merge))
      merged[key] = { ...layout[key], ...value }
    await app.rpc(words.chatBox.set, merged)
    const scene = await app.rpc('scene.get')
    const folder = await app.cmd('authorize-smoke-resource', {
      path: app.state,
      kind: 'output-directory'
    })
    const [url, key, at, W, H] = [
      'rtmp://127.0.0.1:19871/live',
      'test',
      '2026-01-01T00:00:00.000Z',
      1920,
      1080
    ]
    const heard = join(work, 'words.flv')
    ear = spawn(
      '/usr/bin/ffmpeg',
      [
        '-y',
        '-nostdin',
        '-v',
        'error',
        '-listen',
        '1',
        '-i',
        `${url}/${key}`,
        '-c',
        'copy',
        '-f',
        'flv',
        heard
      ],
      { stdio: 'ignore' }
    )
    await sleep(1500)
    const started = await app.rpc('session.start', {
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
        recordEnabled: false,
        streamEnabled: true,
        outputDirectoryCapability: folder.capabilityId,
        video: { preset: 'custom', width: W, height: H, fps: 30, bitrateKbps: 8000 },
        rtmp: { preset: 'custom', serverUrl: url, streamKey: key }
      },
      streaming: {
        enabled: true,
        mode: 'single',
        targets: [
          {
            id: 't1',
            platform: 'custom',
            label: 'Test',
            enabled: true,
            serverUrl: url,
            urlMode: 'server-and-key',
            streamKey: key,
            streamKeyPresent: true,
            authMode: 'manual-rtmp',
            outputPreset: 'stream-safe-1080p30',
            outputBitrateKbps: 6000,
            createdAt: at,
            updatedAt: at
          }
        ],
        selectedTargetId: 't1',
        defaultOutputPreset: 'stream-safe-1080p30',
        defaultBitrateKbps: 6000,
        enabledTargetIds: ['t1']
      },
      captions: { burnTarget: 'stream', position: 'bottom', textSize: 'm' },
      scene: {
        ...scene,
        outputs: scene.outputs.map((output) => ({ ...output, width: W, height: H, fps: 30 }))
      }
    })
    await app.rpc('liveChat.start', {
      sessionId: started.sessionId,
      platforms: ['youtube'],
      destinations: [{ targetId: 't1', platform: 'youtube', read: 'ready', write: 'ready' }],
      fake: {
        platform: 'youtube',
        targetId: 't1',
        count: 6,
        intervalMs: 300,
        includeDuplicate: false
      }
    })
    await sleep(4000)
    for (const { method, params } of words.captionOverlay) {
      for (let i = 0; i < 8; i += 1) {
        await app.rpc(method, params)
        await sleep(400)
      }
    }
    const engine = await app.engine()
    await app.rpc('session.stop')
    await sleep(2500)
    ear.kill('SIGINT')
    await sleep(1000)
    const video = keep(heard, 'words-over-paper', [1, 5, 8, 11, 14, 17], true)
    results.push({ name: 'words-over-paper', late: engine, video })
    say('TAKE words-over-paper', JSON.stringify({ engine, video }))
    if (engine?.id !== 'veils') throw new Error(`the engine draws ${engine?.id}`)
  } finally {
    ear?.kill('SIGKILL')
    await app.close()
  }
})

writeFileSync(join(out, 'results.json'), JSON.stringify({ failures, results }, null, 1))
for (const name of LONG) {
  if (!existsSync(join(out, `${name}.mp4`))) failures.push(`${name}: no clip`)
}
say(failures.length ? `FAILED ${failures.length}: ${failures.join(' | ')}` : 'ALL FINE')
process.exit(failures.length ? 1 : 0)
