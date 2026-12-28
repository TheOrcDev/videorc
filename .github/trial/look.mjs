// Trial, never merged: the new backgrounds in the native app on a hosted Mac. Test sources only.
// look.mjs <evidence folder>. Every part runs even when another one failed; any failure ends red.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from 'node:fs'
import { loadavg, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from '../../scripts/lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from '../../scripts/lib/final-recording-path.mjs'
import { smokeMicrophoneEnv, smokeMicrophoneId } from '../../scripts/lib/live-background-smoke.mjs'
import { requestSmokeCommand } from '../../scripts/lib/smoke-command-client.mjs'
import { FIXTURE_CAMERA_ID } from '../../scripts/lib/smoke-fixture-devices.mjs'
import { createUiDriver } from '../../scripts/lib/ui-driver.mjs'
import { connectBackend, request } from '../../scripts/smoke-recording-session.mjs'

const keep = resolve(process.argv[2])
const work = mkdtempSync(join(tmpdir(), 'look-'))
const state = join(work, 'state')
const profile = join(work, 'profile')
const database = join(profile, 'videorc.sqlite3')
for (const dir of [keep, state, profile]) mkdirSync(dir, { recursive: true })
const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const mic = smokeMicrophoneId(process.platform)
const results = []
const clean = (text) =>
  String(text?.message ?? text)
    .split(work)
    .join('[work]')
    .replace(/(token|capability|secret)\S*/gi, '$1')
    .slice(0, 500)
const part = async (name, run) => {
  const from = Date.now()
  try {
    const note = await run()
    results.push({ name, ok: true, note })
    console.log(`OK   ${name} (${Math.round((Date.now() - from) / 1000)} s) ${note ?? ''}`)
    return true
  } catch (error) {
    results.push({ name, ok: false, note: clean(error) })
    console.log(`FAIL ${name}: ${clean(error)}`)
    return false
  }
}
const run = (args, binary = false) => {
  const made = spawnSync(ffmpeg, ['-v', 'error', '-nostdin', '-y', ...args], {
    maxBuffer: 1 << 28,
    encoding: binary ? 'buffer' : 'utf8'
  })
  assert.equal(made.status, 0, `ffmpeg: ${String(made.stderr).slice(0, 300)}`)
  return made.stdout
}
const probe = (file) => {
  const made = spawnSync(
    join(ffmpeg, '..', 'ffprobe'),
    [
      '-v',
      'error',
      '-select_streams',
      'v:0',
      '-show_entries',
      'stream=codec_name,width,height,avg_frame_rate,nb_frames:format=duration',
      '-of',
      'json',
      file
    ],
    { encoding: 'utf8' }
  )
  assert.equal(made.status, 0, 'ffprobe')
  const { streams, format } = JSON.parse(made.stdout)
  return { ...streams[0], duration: Number(format.duration) }
}
const small = (file, at) =>
  run(
    [
      '-ss',
      String(at),
      '-i',
      file,
      '-frames:v',
      '1',
      '-vf',
      'scale=96:54,format=gray',
      '-f',
      'rawvideo',
      '-'
    ],
    true
  )
const picture = (file, at, name) => {
  const to = join(keep, `${name}.jpg`)
  run([
    '-ss',
    String(at),
    '-i',
    file,
    '-frames:v',
    '1',
    '-vf',
    "scale='min(1920,iw)':-2",
    '-q:v',
    '3',
    to
  ])
  assert(existsSync(to) && statSync(to).size > 2000, `no picture ${name}`)
}
// Stills, a small clip, and whether something moved at all.
const evidence = (file, name, { clip = false, more = [], margin = 'left' } = {}) => {
  const facts = probe(file)
  const last = Math.max(0, facts.duration - 0.4)
  for (const [tag, at] of [
    ['0.2s', 0.2],
    ['1s', 1],
    ['middle', facts.duration / 2],
    ['last', last],
    ...more.map((at) => [`${at}s`, at])
  ])
    picture(file, at, `${name}-${tag}`)
  if (clip)
    run([
      '-i',
      file,
      '-vf',
      'scale=640:-2',
      '-an',
      '-c:v',
      'libx264',
      '-crf',
      '30',
      '-pix_fmt',
      'yuv420p',
      join(keep, `${name}.mp4`)
    ])
  const [a, b] = [small(file, 1), small(file, facts.duration / 2)]
  assert.equal(a.length, 96 * 54, 'a picture is missing')
  const values = [...a]
  assert(Math.max(...values) - Math.min(...values) > 8, `${name}: one flat colour`)
  // Everything around the test pattern, without the corner a camera sits in.
  let moved = 0
  for (let y = 0; y < 54; y += 1)
    for (let x = 0; x < 96; x += 1)
      if (
        margin === 'whole'
          ? x < 10 || x > 85 || y < 5 || y > 48
          : x < 14 || y < 7 || (x > 82 && y < 28)
      )
        moved = Math.max(moved, Math.abs(a[y * 96 + x] - b[y * 96 + x]))
  assert(moved >= 2, `${name}: the background stands still (${moved})`)
  return { ...facts, moved }
}

const LAYOUT = {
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
}
const background = (id, look, extra = {}) => ({
  assetId: `live-${id}-${look}`,
  managedAssetPath: `videorc-asset://background/live-${id}-${look}.webp`,
  fit: 'fill',
  scale: 100,
  offsetX: 0,
  offsetY: 0,
  blurPx: 0,
  dimPercent: 0,
  saturationPercent: 100,
  vignettePercent: 0,
  visibilityPercent: 35,
  live: { id, look, motion: 'normal' },
  ...extra
})
// What 0.40.3 itself stored for these three looks.
const horizon = (look, dimPercent) => {
  const { managedAssetPath: _path, ...stored } = background('horizon', look, { dimPercent })
  return stored
}
const OLD = [
  ['Old Silver Line', 'silver-line', 10, 'live-smoke-wisps'],
  ['Old Orbit', 'orbit', 20, 'live-veils-cold-veil'],
  ['Old Coal Edge', 'coal-edge', 30, 'live-veils-ember']
]

const open = async () => {
  const launch = await launchDevApp({
    timeoutMs: 180000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_PREVIEW_MOTION: '1',
      VIDEORC_SMOKE_DISABLE_NATIVE_MICROPHONE: '0',
      ...smokeMicrophoneEnv(process.platform),
      VIDEORC_SMOKE_STATE_DIR: state,
      VIDEORC_SMOKE_OUTPUT_DIR: state,
      VIDEORC_USER_DATA_DIR: profile,
      VIDEORC_DATABASE_PATH: database
    }
  })
  const smoke = launch.connections['preview-motion-ready']
  const ws = await connectBackend(launch.connections['backend-ready'], 60000)
  const app = {
    stop: async () => {
      ws.close()
      await launch.stop()
    },
    ui: createUiDriver(smoke, { app: 'gpui' }),
    cmd: (name, params = {}, timeoutMs = 60000) =>
      requestSmokeCommand(smoke, name, params, { timeoutMs }),
    rq: (method, params = {}, timeoutMs = 60000) => request(ws, timeoutMs, method, params)
  }
  await until('the Studio with its scene', async () => {
    const [studio, scenes] = [await app.cmd('studio-state'), await app.cmd('studio-scenes-state')]
    return (
      studio?.bootstrapped === true &&
      studio?.connection?.state === 'connected' &&
      scenes?.loaded === true &&
      !scenes?.readOnly
    )
  })
  await app.cmd('studio-replay-buffer', { armed: false })
  await until('Clips off', async () => (await app.rq('replay.status'))?.state === 'off')
  await app.cmd('enable-synthetic-source', { settleMs: 0 })
  await app.cmd('select-camera-device', { off: true, settleMs: 0 })
  await app.cmd('select-layout-preset', { preset: 'screen-only', settleMs: 0 })
  return app
}
async function until(what, check, ms = 60000) {
  const end = Date.now() + ms
  for (;;) {
    const got = await check()
    if (got) return got
    assert(Date.now() < end, `timed out: ${what}`)
    await sleep(200)
  }
}
const live = async (app) => (await app.rq('compositor.status'))?.liveBackground ?? null
const drawn = (status, id) => {
  assert(status, `${id}: the engine reports no moving background`)
  assert.equal(status.id, id)
  assert(
    ['shader', 'half'].includes(status.rendering),
    `${id}: drawn as ${status.rendering} (${status.reason ?? 'no reason'})`
  )
}
// The app's own way: its scene gets the background, the engine must have it, the Preview shows it.
const put = async (app, wanted) => {
  await app.cmd('studio-scene-background', { background: wanted })
  await until(
    `the engine's scene with ${wanted.assetId}`,
    async () => (await app.rq('scene.get'))?.background?.assetId === wanted.assetId,
    15000
  )
}
const preview = async (app, name) => {
  const made = await app.ui.capture(`preview-${name}`, { window: 'preview' })
  assert(
    existsSync(made.file) && statSync(made.file).size > 5000,
    `no picture of the Preview for ${name}`
  )
  const values = [
    ...run(
      ['-i', made.file, '-frames:v', '1', '-vf', 'scale=64:36,format=gray', '-f', 'rawvideo', '-'],
      true
    )
  ]
  assert(Math.max(...values) - Math.min(...values) > 8, `the Preview is empty for ${name}`)
  run(['-i', made.file, '-frames:v', '1', '-q:v', '3', join(keep, `${name}-preview.jpg`)])
}
const session = async (app, { width, height, camera, output, extra = {} }) => {
  const scene = await app.rq('scene.get')
  const folder = await app.cmd('authorize-smoke-resource', {
    path: state,
    kind: 'output-directory'
  })
  return app.rq('session.start', {
    sources: {
      testPattern: true,
      microphoneId: mic,
      ...(camera ? { cameraId: FIXTURE_CAMERA_ID } : {})
    },
    layout: { ...LAYOUT, layoutPreset: camera ? 'screen-camera' : 'screen-only' },
    output: {
      recordEnabled: true,
      streamEnabled: false,
      outputDirectoryCapability: folder.capabilityId,
      video: {
        preset: 'custom',
        width,
        height,
        fps: 30,
        bitrateKbps: height > 1080 ? 24000 : 9000
      },
      rtmp: { preset: 'custom', serverUrl: '', streamKey: '' },
      ...output
    },
    captions: { burnTarget: 'off', position: 'bottom', textSize: 'm' },
    ...extra,
    scene: {
      ...scene,
      outputs: scene.outputs.map((entry) => ({ ...entry, width, height, fps: 30 }))
    }
  })
}
const take = async (
  app,
  name,
  id,
  seconds,
  { four = false, camera = false, clip = false, more = [] } = {}
) => {
  const [width, height] = four ? [3840, 2160] : [1920, 1080]
  const started = await session(app, { width, height, camera })
  let stopped
  const seen = []
  try {
    assert.equal(started.state, 'recording', `the session is ${started.state}`)
    await sleep(3000)
    seen.push(await until('the first status', () => live(app), 10000))
    await sleep(Math.max(500, seconds * 1000 - 3000))
    seen.push(await live(app))
  } finally {
    stopped = await app.rq('session.stop')
  }
  const file = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 120000 })
  const facts = evidence(file, name, { clip, more, margin: camera ? 'left' : 'whole' })
  writeFileSync(
    join(keep, `${name}.json`),
    JSON.stringify({ early: seen[0], end: seen[1], file: facts }, null, 1)
  )
  for (const status of seen) drawn(status, id)
  assert.deepEqual([facts.width, facts.height], [width, height])
  return `${seen[0].rendering} to ${seen[1].rendering}, p95 ${seen[1].p95Ms ?? '?'} ms, ${facts.duration.toFixed(1)} s, moved ${facts.moved}`
}

// Does this virtual Mac repeat whole pictures without any moving background too? Old and new looks in turn.
if (process.env.LOOK_PART === 'control') {
  const app = await open()
  await app.cmd('preview-window-open')
  await sleep(20000)
  const count = (file) => {
    const all = run(['-i', file, '-vf', 'scale=96:54,format=gray', '-f', 'rawvideo', '-'], true)
    const size = 96 * 54
    let [repeated, longest, now] = [0, 0, 0]
    const total = Math.floor(all.length / size)
    for (let i = 1; i < total; i += 1) {
      let sum = 0
      let cells = 0
      for (let y = 12; y < 42; y += 1)
        for (let x = 20; x < 76; x += 1, cells += 1)
          sum += Math.abs(all[i * size + y * 96 + x] - all[(i - 1) * size + y * 96 + x])
      now = sum / cells < 0.25 ? now + 1 : 0
      if (now) repeated += 1
      longest = Math.max(longest, now)
    }
    return { total, repeated, longest }
  }
  for (const [index, [id, look]] of [
    [],
    ['silk', 'satin'],
    ['veils', 'cold-veil'],
    ['frost', 'blue-ice'],
    [],
    ['side-rays', 'sunbeam'],
    ['veils', 'paper'],
    ['canyon', 'sandstone'],
    []
  ].entries())
    await part(`control ${index + 1}: ${id ? `${id} ${look}` : 'no background'}`, async () => {
      if (id) await put(app, background(id, look))
      else {
        await app.cmd('studio-scene-background', { background: null })
        await until(
          'no background',
          async () => !(await app.rq('scene.get'))?.background?.assetId,
          15000
        )
      }
      await sleep(3000)
      const started = await session(app, { width: 1920, height: 1080 })
      await sleep(12000)
      const status = await live(app)
      const stopped = await app.rq('session.stop')
      if (id) drawn(status, id)
      const file = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 120000 })
      const seen = count(file)
      picture(file, 6, `control-${index + 1}`)
      return `${seen.repeated} of ${seen.total} pictures repeated (${Math.round((100 * seen.repeated) / seen.total)} %), longest ${seen.longest}, p95 ${status?.p95Ms?.toFixed(1) ?? '-'} ms, load ${loadavg()[0].toFixed(1)}`
    })
  await part('the app closes', () => app.stop())
  const failed = results.filter((entry) => !entry.ok)
  console.log(`${results.length - failed.length} of ${results.length} parts fine`)
  process.exit(failed.length ? 1 : 0)
}

// --- An old library: scenes and an active background as 0.40.3 stored them. ---
let app = await open()
for (const [name] of OLD)
  await part(`save ${name}`, async () => {
    const saved = await app.cmd('studio-scene-save', { name })
    assert(saved?.id, 'not saved')
    await sleep(600)
  })
await sleep(1500)
await app.stop()
await part('write the old scenes into the library', () => {
  const db = new DatabaseSync(database)
  const read = (key) =>
    JSON.parse(
      JSON.parse(
        db.prepare('select value_json from app_settings where key = ?').get(`ui:${key}`).value_json
      )
    )
  const write = (key, value) =>
    assert.equal(
      db
        .prepare('update app_settings set value_json = ? where key = ?')
        .run(JSON.stringify(JSON.stringify(value)), `ui:${key}`).changes,
      1
    )
  const scenes = read('videorc.scenes.v2')
  for (const [name, look, dim] of OLD) {
    const scene = scenes.scenes.find((entry) => entry.name === name)
    assert(scene, `${name} is not in the library`)
    scene.background = horizon(look, dim)
  }
  write('videorc.scenes.v2', scenes)
  // Picked in 0.40.3's first setup and never tuned: active, and no look stored (#3588).
  const key = 'ui:videorc.backgroundAssets'
  const row = db.prepare('select value_json from app_settings where key = ?').get(key)
  const registry = row ? JSON.parse(JSON.parse(row.value_json)) : { version: 2 }
  registry.live = { activeId: 'horizon', settings: {} }
  db.prepare(
    'insert into app_settings (key, value_json, updated_at) values (?, ?, ?) on conflict(key) do update set value_json = excluded.value_json'
  ).run(key, JSON.stringify(JSON.stringify(registry)), new Date().toISOString())
  db.close()
  return `the stored backgrounds ${row ? 'were there' : 'were not there yet'}`
})
app = await open()
await part('an active Horizon without a look', async () => {
  let last
  await until(
    'Smoke, Wisps in the engine',
    async () => {
      last = (await app.rq('scene.get'))?.background?.assetId ?? 'none'
      return last === 'live-smoke-wisps'
    },
    15000
  ).catch((error) => {
    throw new Error(`${error.message}; the engine has ${last}`)
  })
  return last
})
await app.ui.setAppearance({ theme: 'dark' })
await app.cmd('preview-window-open')
await sleep(3000)
for (const [name, look, dim, standIn] of OLD)
  await part(`open ${name}`, async () => {
    const library = (await app.cmd('studio-scenes-state')).library
    const scene = library.find((entry) => entry.name === name)
    assert(scene, 'the scene is gone')
    const applied = await app.cmd('studio-scene-apply', { id: scene.id, timeoutMs: 20000 })
    const now = await until(
      `${standIn} in the engine`,
      async () => {
        const found = (await app.rq('scene.get'))?.background
        return found?.assetId === standIn && found
      },
      15000
    )
    assert.equal(now.dimPercent, dim, 'its Dim changed')
    assert.equal(now.visibilityPercent, 35, 'its Visibility changed')
    assert.equal(now.live?.motion, 'normal', 'its Motion changed')
    await sleep(1500)
    const tag = `old-horizon-${look}`
    await preview(app, tag)
    return `${applied?.error ? clean(applied.error) : ''} shows ${standIn}; ${await take(app, tag, now.live.id, 5)}`
  })

// --- Each new background: a whole loop where that is short, and the place where it closes. ---
const NEW = [
  ['cloudbank', 'storm-light', 94, [2, 10, 20, 30, 40, 50, 60, 70, 80, 89, 91]],
  ['canyon', 'sandstone', 15]
]
for (const [id, look, seconds, more] of NEW)
  await part(`${id} ${look}`, async () => {
    await put(app, background(id, look, { visibilityPercent: 40 }))
    await sleep(2000)
    const name = `${id}-${look}`
    let missing
    await preview(app, name).catch((error) => {
      missing = error
    })
    const note = await take(app, name, id, seconds, { clip: true, more })
    if (missing) throw missing
    return note
  })
for (const [id, look] of NEW)
  await part(`${id} ${look} in 4K`, async () => {
    await put(app, background(id, look))
    return take(app, `${id}-${look}-4k`, id, 5, { four: true })
  })
for (const [id, look] of [
  ['side-rays', 'sunbeam'],
  ['side-rays', 'moonlight'],
  ['side-rays', 'spotlight'],
  ['line-waves', 'silk'],
  ['line-waves', 'aurora'],
  ['line-waves', 'gold']
])
  await part(`${id} ${look}, changed code`, async () => {
    await put(app, background(id, look))
    return take(app, `${id}-${look}`, id, 5)
  })

// --- Paper and Rainy Window behind captions, the chat box and a banner, as a stream to a receiver on this machine. ---
const port = 19871
let banner
await part('banner', async () => {
  const file = join(state, 'banner.png')
  copyFileSync(new URL('./banner.png', import.meta.url), file)
  const allowed = await app.cmd('authorize-smoke-resource', { path: file, kind: 'input-file' })
  banner = await until('the banner', () =>
    app.rq('banners.importImage', { sourceCapability: allowed.capabilityId }).catch((error) => {
      if (/already being imported/.test(error.message)) return null
      throw error
    })
  )
  assert(banner?.id, 'no banner id')
})
await part('chat box on', async () => {
  const layout = await app.rq('overlays.layout.get')
  await app.rq('overlays.layout.set', { ...layout, chat: { ...layout.chat, showOnStream: true } })
})
for (const [index, [id, look]] of [['cloudbank', 'storm-light']].entries())
  await part(`words over ${id} ${look}`, async () => {
    await put(app, background(id, look, { visibilityPercent: 40 }))
    const [url, key, name] = [
      `rtmp://127.0.0.1:${port + index}/live`,
      'test',
      `words-${id}-${look}`
    ]
    const received = join(work, `${name}.flv`)
    const ear = spawn(
      ffmpeg,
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
        received
      ],
      { stdio: 'ignore' }
    )
    const over = new Promise((done) => ear.once('exit', done))
    const styles = []
    try {
      await sleep(1500)
      const stamp = '2026-01-01T00:00:00.000Z'
      const started = await session(app, {
        width: 1920,
        height: 1080,
        output: {
          recordEnabled: false,
          streamEnabled: true,
          rtmp: { preset: 'custom', serverUrl: url, streamKey: key }
        },
        extra: {
          captions: { burnTarget: 'stream', position: 'bottom', textSize: 'm' },
          streaming: {
            enabled: true,
            mode: 'single',
            selectedTargetId: 't1',
            enabledTargetIds: ['t1'],
            defaultOutputPreset: 'stream-safe-1080p30',
            defaultBitrateKbps: 6000,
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
                createdAt: stamp,
                updatedAt: stamp
              }
            ]
          }
        }
      })
      const from = Date.now()
      assert.equal(started.state, 'streaming', `the session is ${started.state}`)
      if (banner) await app.rq('banners.show', { id: banner.id })
      await app.rq('liveChat.start', {
        sessionId: started.sessionId,
        platforms: ['youtube'],
        destinations: [{ targetId: 't1', platform: 'youtube', read: 'ready', write: 'ready' }],
        fakes: [{ platform: 'youtube', targetId: 't1', count: 6, intervalMs: 300 }]
      })
      await sleep(3500)
      for (const styleId of ['classic', 'glass', 'lower-third', 'high-contrast']) {
        const at = (Date.now() - from) / 1000
        for (let i = 0; i < 10; i += 1) {
          await app.rq('captions.overlay.set', {
            text: 'Welcome back to the show, good to see you.',
            textSize: 'm',
            styleId,
            canvasWidth: 1920,
            canvasHeight: 1080,
            position: 'bottom'
          })
          await sleep(300)
        }
        styles.push([styleId, at + 2.2])
      }
      drawn(await live(app), id)
    } finally {
      await app.rq('session.stop').catch(() => {})
      await Promise.race([over, sleep(5000)])
      if (ear.exitCode === null) ear.kill('SIGINT')
      await Promise.race([over, sleep(3000)])
    }
    const facts = evidence(received, name, { clip: true })
    for (const [styleId, at] of styles)
      picture(received, Math.min(at, facts.duration - 0.3), `${name}-${styleId}`)
    return `${facts.duration.toFixed(1)} s received`
  })

// --- With the made-up camera. ---
await part('the made-up camera', async () => {
  await app.cmd('select-camera-device', { cameraId: FIXTURE_CAMERA_ID, settleMs: 0 })
  await sleep(1500)
  await app.cmd('select-layout-preset', { preset: 'screen-camera' })
  await sleep(1500)
})
for (const [id, look] of NEW)
  await part(`${id} ${look} with a camera`, async () => {
    await put(app, background(id, look, { visibilityPercent: 40 }))
    return take(app, `${id}-${look}-camera`, id, 5, { camera: true })
  })

// --- The picker, last: a click that can't land on this small screen must not spoil the rest. ---
await part('Images page', async () => {
  await app.ui.openTab('assets')
  await sleep(3000)
  const made = await app.ui.capture('images')
  run(['-i', made.file, '-frames:v', '1', '-q:v', '3', join(keep, 'images-page.jpg')])
  const text = JSON.stringify(await app.ui.tree())
  for (const name of ['Veils', 'Pixel Valley', 'Rainy Window', 'Canyon', 'Cloudbank', 'Frost'])
    assert(text.includes(name), `${name} is not on the page`)
  assert(!/Horizon/.test(text), 'Horizon is still on the page')
})
for (const name of ['Cloudbank'])
  await part(`Adjust style of ${name}`, async () => {
    await app.ui.click({ name: `Adjust style for ${name}` })
    await sleep(1200)
    const made = await app.ui.capture(`style-${name.replace(' ', '-')}`)
    run([
      '-i',
      made.file,
      '-frames:v',
      '1',
      '-q:v',
      '3',
      join(keep, `style-${name.replace(' ', '-').toLowerCase()}.jpg`)
    ])
    await app.ui.press('Escape')
    await sleep(500)
  })
await part('the app closes', () => app.stop())

writeFileSync(join(keep, 'results.json'), JSON.stringify(results, null, 1))
const failed = results.filter((entry) => !entry.ok)
console.log(`\n${results.length - failed.length} of ${results.length} parts fine`)
for (const entry of failed) console.log(`FAILED ${entry.name}: ${entry.note}`)
process.exit(failed.length ? 1 : 0)
