// Trial for W199, never merged: does a speaking microphone still draw the whole window?
//   node scripts/trial-w199/meter.mjs --old <…/target/release/Videorc> --new <…/target/release/Videorc> --out DIR
// Old and new take turns (old, new, new, old), each a cold launch on a profile of its own. The app
// is a release build; the engine beside it is a debug build, because only a debug engine has the
// test microphone. It plays a quarter second of tone every half second. No real device is opened.
// Accessibility stays off: with it on, a level draws the window on purpose.
import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { parseArgs } from 'node:util'

import { launchDevApp } from '../lib/app-launcher.mjs'
import {
  cpuBetween,
  isCargoProfileBinary,
  parsePsRows,
  processTree
} from '../lib/perf-gpui-bench.mjs'
import { linuxMeasurement, linuxSnapshot } from '../lib/perf-gpui-linux.mjs'
import { windowsMeasurement, windowsSnapshot } from '../lib/perf-gpui-windows.mjs'
import { requestSmokeCommand } from '../lib/smoke-command-client.mjs'
import { connectBackend, request } from '../smoke-recording-session.mjs'

const { values: a } = parseArgs({
  options: {
    old: { type: 'string' },
    new: { type: 'string' },
    out: { type: 'string' },
    seconds: { type: 'string', default: '15' },
    shots: { type: 'string', default: '120' },
    turns: { type: 'string', default: 'old,new,new,old' },
    judge: { type: 'boolean', default: false },
    recording: { type: 'boolean', default: false }
  }
})
const MIC = 'microphone:coreaudio:4294967295'
const FFMPEG = process.env.VIDEORC_BUNDLED_FFMPEG_PATH || 'ffmpeg'
const { platform } = process
const out = resolve(a.out)
mkdirSync(out, { recursive: true })
for (const side of ['old', 'new']) {
  const binary = a[side]
  if (!isCargoProfileBinary(binary) || !existsSync(binary))
    throw new Error(`--${side}: no app in a target folder: ${binary}`)
}

async function processor(pids, ms) {
  const snapshot = () => {
    if (platform === 'win32') return windowsSnapshot()
    if (platform === 'linux') return linuxSnapshot([pids.appPid, pids.backendPid])
    return parsePsRows(
      spawnSync('ps', ['-A', '-o', 'pid=,ppid=,time=,rss=,comm='], { encoding: 'utf8' }).stdout
    )
  }
  const before = await snapshot()
  const t = performance.now()
  await sleep(ms)
  const after = await snapshot()
  const seconds = (performance.now() - t) / 1000
  if (platform === 'win32') return windowsMeasurement(before, after, pids).cpu.byRolePct
  if (platform === 'linux') return linuxMeasurement(before, after, seconds, pids).cpu.byRolePct
  return cpuBetween(before, after, seconds, {
    ...pids,
    tree: processTree(after, [pids.appPid, pids.backendPid])
  }).byRolePct
}

/** Pictures of the whole screen, as a person sees it. */
async function pictures(dir, count) {
  mkdirSync(dir, { recursive: true })
  const file = (i) => join(dir, `${String(i).padStart(3, '0')}.png`)
  if (platform === 'win32') {
    const script = `Add-Type -AssemblyName System.Windows.Forms,System.Drawing
      $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
      for ($i = 0; $i -lt ${count}; $i++) {
        $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height
        $g = [System.Drawing.Graphics]::FromImage($m)
        $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
        $m.Save(('${dir.replaceAll("'", "''")}\\{0:d3}.png' -f $i)); $g.Dispose(); $m.Dispose()
        Start-Sleep -Milliseconds (Get-Random -Minimum 15 -Maximum 75)
      }`
    const run = spawnSync('powershell', ['-NoProfile', '-Command', script], {
      encoding: 'utf8',
      timeout: 120000
    })
    if (run.status !== 0) throw new Error(`pictures: ${String(run.stderr).slice(0, 300)}`)
    return
  }
  for (let i = 0; i < count; i += 1) {
    const [tool, args] =
      platform === 'darwin' ? ['screencapture', ['-x', file(i)]] : ['grim', [file(i)]]
    const run = spawnSync(tool, args, { encoding: 'utf8' })
    if (run.status !== 0) throw new Error(`pictures: ${String(run.stderr).slice(0, 300)}`)
    await sleep(15 + Math.random() * 60)
  }
}

/** The pictures as pixels, and where the meter is: the widest low band that changes. */
function findMeter(dir) {
  const files = readdirSync(dir)
    .filter((name) => name.endsWith('.png'))
    .sort()
  const probe = spawnSync(FFMPEG, ['-hide_banner', '-i', join(dir, files[0])], {
    encoding: 'utf8'
  }).stderr
  const [, width, height] = /, (\d{3,5})x(\d{3,5})/.exec(probe).map(Number)
  const frames = files.map((name) => {
    const run = spawnSync(
      FFMPEG,
      ['-v', 'error', '-i', join(dir, name), '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'],
      { maxBuffer: width * height * 3 + 1024 }
    )
    if (run.stdout.length !== width * height * 3)
      throw new Error(`${name}: ${String(run.stderr).slice(0, 200)}`)
    return run.stdout
  })
  const line = width * 3
  const moved = new Uint8Array(width * height)
  for (const frame of frames)
    for (let y = 0; y < height; y += 1) {
      const start = y * line
      if (frame.compare(frames[0], start, start + line, start, start + line) === 0) continue
      for (let x = 0; x < width; x += 1)
        if (frame.readUIntBE(start + x * 3, 3) !== frames[0].readUIntBE(start + x * 3, 3))
          moved[y * width + x] = 1
    }
  // A picture that moves (the Preview) is tall; the meter is a few pixels high beside it.
  const tall = Array.from({ length: width }, (_, x) => {
    let rows = 0
    for (let y = 0; y < height; y += 1) rows += moved[y * width + x]
    return rows > 60
  })
  const span = Array.from({ length: height }, (_, y) => {
    let found = null
    for (let x = 0; x < width; x += 1)
      if (moved[y * width + x] && !tall[x]) found = found ? [found[0], x + 1] : [x, x + 1]
    return found
  })
  const bands = []
  for (let y = 0; y < height; y += 1) {
    if (!span[y]) continue
    const band = bands.at(-1)
    if (band && band.y1 === y) {
      band.y1 = y + 1
      band.x0 = Math.min(band.x0, span[y][0])
      band.x1 = Math.max(band.x1, span[y][1])
    } else bands.push({ y0: y, y1: y + 1, x0: span[y][0], x1: span[y][1] })
  }
  const meter = bands
    .filter((b) => b.y1 - b.y0 >= 5 && b.y1 - b.y0 <= 24 && b.x1 - b.x0 >= 120)
    .sort((p, q) => q.x1 - q.x0 - (p.x1 - p.x0))[0]
  return { width, height, frames, bands: bands.slice(0, 12), meter }
}

/** The colours each pixel of `box` was seen to show, and how many different meters there were. */
function looks({ width, frames }, box) {
  const pixels = Array.from({ length: (box.x1 - box.x0) * (box.y1 - box.y0) }, () => new Set())
  const whole = new Set()
  for (const frame of frames) {
    const rows = []
    let i = 0
    for (let y = box.y0; y < box.y1; y += 1) {
      rows.push(frame.subarray((y * width + box.x0) * 3, (y * width + box.x1) * 3))
      for (let x = box.x0; x < box.x1; x += 1, i += 1)
        pixels[i].add(frame.readUIntBE((y * width + x) * 3, 3))
    }
    whole.add(Buffer.concat(rows).toString('base64'))
  }
  return { pixels, different: whole.size }
}

async function turn(which, index) {
  const dir = join(out, `${index}-${which}`)
  mkdirSync(join(dir, 'app-data'), { recursive: true })
  const app = await launchDevApp({
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_GPUI_APP_BINARY: resolve(a[which]),
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_ENABLE_SMOKE_RPC: '1',
      VIDEORC_SMOKE_STATE_DIR: dir,
      VIDEORC_APP_DATA_DIR: join(dir, 'app-data'),
      VIDEORC_USER_DATA_DIR: join(dir, 'profile'),
      VIDEORC_CAPTION_CONTRACT_TEST: '1',
      VIDEORC_ROOM_MICROPHONE_FIXTURE_HZ: '1000'
    },
    timeoutMs: 180000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: () => {}
  })
  const row = { which, index }
  try {
    const smoke = app.connections['preview-motion-ready']
    const backend = app.connections['backend-ready']
    const ws = await connectBackend(backend, 30000)
    let levels = 0
    let loudest = -120
    ws.addEventListener('message', (m) => {
      const message = JSON.parse(m.data)
      if (message.event !== 'audio.levels') return
      levels += 1
      loudest = Math.max(loudest, message.payload?.microphone?.peakDb ?? -120)
    })
    const rpc = (method, params = {}) => request(ws, 30000, method, params)
    const command = (name, params = {}) =>
      requestSmokeCommand(smoke, name, params, { timeoutMs: 30000 })
    const pids = { appPid: app.process.pid, backendPid: Number(backend.pid) }
    const measure = async () => {
      const first = await command('main-window-state')
      const t = performance.now()
      levels = 0
      loudest = -120
      const cpu = await processor(pids, Number(a.seconds) * 1000)
      const last = await command('main-window-state')
      const seconds = (performance.now() - t) / 1000
      return {
        drawsPerSecond: Number(((last.shellRenders - first.shellRenders) / seconds).toFixed(2)),
        app: cpu.app,
        engine: cpu.backend,
        levelsPerSecond: Math.round(levels / seconds),
        loudestDb: Math.round(loudest),
        page: last.page,
        visible: last.visible
      }
    }
    await command('main-window-focus').catch(() => undefined)
    // The app arms Clips by itself at launch.
    for (let i = 0; i < 10; i += 1) {
      await command('studio-replay-buffer', { armed: false }).catch(() => undefined)
      await sleep(700)
    }
    if (a.recording) {
      // Windows paints the live Preview inside the app's window: it would draw 30 times a second
      // whatever the meter does. And there the test microphone is heard only in a recording.
      if (!(await command('preview-window-state')).closed) await command('preview-toggle-open')
      await sleep(2500)
      row.previewClosed = (await command('preview-window-state')).closed
      if (!row.previewClosed) throw new Error('the Preview did not close')
    }
    row.quiet = await measure()
    const listed = Object.values(await rpc('devices.list'))
      .filter(Array.isArray)
      .flat()
    if (!listed.some((d) => d?.id === MIC))
      throw new Error('the engine has no test microphone (a release engine?)')
    await command('studio-capture-configure', {
      config: { sources: { microphoneId: MIC, screenId: null, windowId: null } }
    })
    // Windows picks the first screen by itself: a layout without one keeps the Preview still.
    await command('select-layout-preset', { preset: 'camera-only' }).catch(() => undefined)
    await sleep(3000)
    if (a.recording) {
      await command('studio-record', { timeoutMs: 25000 })
      await sleep(5000)
    }
    row.speaking = await measure()
    // The numbers count without them, but the run doesn't pass.
    await pictures(join(dir, 'pictures'), Number(a.shots)).catch((error) => {
      row.pictures = String(error.message).slice(0, 300)
    })
    row.speakingAgain = await measure()
    if (a.recording) await command('studio-stop', { timeoutMs: 25000 })
    ws.close()
  } finally {
    await app.stop()
  }
  return row
}

/** Reads the turns' pictures again: all meters in one box, as the window opens in the same place. */
function judge(turns, problems) {
  const refused = turns.find((row) => row.pictures)
  if (refused) return problems.push(`no pictures: ${refused.pictures}`)
  const seen = turns.map((row) => findMeter(join(out, `${row.index}-${row.which}`, 'pictures')))
  turns.forEach((row, i) =>
    Object.assign(row, { meter: seen[i].meter ?? null, bands: seen[i].bands })
  )
  if (seen.some(({ meter }) => !meter)) return problems.push('a meter did not move in the pictures')
  const boxes = seen.map(({ meter }) => meter)
  const box = {
    x0: Math.min(...boxes.map((b) => b.x0)),
    x1: Math.max(...boxes.map((b) => b.x1)),
    y0: Math.min(...boxes.map((b) => b.y0)),
    y1: Math.max(...boxes.map((b) => b.y1))
  }
  // Which segments change depends on the loudest and quietest moment a run saw; where they are does not.
  if (box.y1 - box.y0 > 24 || boxes.some((b) => b.y0 !== box.y0 || b.y1 !== box.y1))
    return problems.push(`the meters are not in the same place: ${JSON.stringify(boxes)}`)
  const all = seen.map((one) => looks(one, box))
  turns.forEach((row, i) => {
    row.differentMeters = all[i].different
    // For a person: twelve pictures of the meter below each other, four times larger.
    spawnSync(FFMPEG, [
      '-y',
      '-v',
      'error',
      '-framerate',
      '1',
      '-i',
      join(out, `${row.index}-${row.which}`, 'pictures', '%03d.png'),
      '-frames:v',
      '1',
      '-vf',
      `crop=${box.x1 - box.x0}:${box.y1 - box.y0}:${box.x0}:${box.y0}:exact=1,scale=iw*4:ih*4:flags=neighbor,tile=1x12:padding=8`,
      join(out, `${row.index}-${row.which}-meter.png`)
    ])
  })
  if (turns.some((row) => row.differentMeters < 4))
    problems.push('a meter hardly moved in the pictures')
  const side = (which) => all.filter((_, i) => turns[i].which === which)
  const palette = (which) =>
    new Set(side(which).flatMap(({ pixels }) => pixels.flatMap((set) => [...set])))
  const strange = [...palette('new')].filter((colour) => !palette('old').has(colour))
  const unseen = side('old')[0].pixels.filter((_, i) => {
    const old = new Set(side('old').flatMap(({ pixels }) => [...pixels[i]]))
    return side('new').some(({ pixels }) => [...pixels[i]].some((colour) => !old.has(colour)))
  }).length
  console.log(
    `PIXELS ${all[0].pixels.length} in the meter; colours old ${palette('old').size}, new ${palette('new').size}, only in new ${strange.length}; pixels with a look the old run did not catch ${unseen}`
  )
  for (const colour of strange) {
    const at = new Set()
    side('new').forEach(({ pixels }) =>
      pixels.forEach(
        (set, i) =>
          set.has(colour) && at.add(`${i % (box.x1 - box.x0)},${Math.floor(i / (box.x1 - box.x0))}`)
      )
    )
    console.log(
      `ONLY IN NEW #${colour.toString(16).padStart(6, '0')} at ${[...at].slice(0, 12).join(' ')}`
    )
  }
  if (strange.length)
    problems.push(`the new meter shows ${strange.length} colours the old one never had`)
}

const turns = []
if (a.judge) turns.push(...JSON.parse(readFileSync(join(out, 'result.json'), 'utf8')).turns)
else
  for (const [index, which] of a.turns.split(',').entries()) {
    turns.push(await turn(which, index + 1))
    console.log(`TURN ${JSON.stringify(turns.at(-1))}`)
  }
const of = (which) => turns.filter((row) => row.which === which)
const speaking = (which) => of(which).flatMap((row) => [row.speaking, row.speakingAgain])
const problems = []
if (speaking('old').some((s) => s.drawsPerSecond < (a.recording ? 5 : 2)))
  problems.push('the old build does not show the fault here: this run proves nothing')
if (speaking('new').some((s) => s.drawsPerSecond > (a.recording ? 2 : 1)))
  problems.push('the new build still draws the window while somebody speaks')
if (turns.some((row) => row.speaking.loudestDb < -20))
  problems.push('the test microphone was not heard')
judge(turns, problems)
const mean = (list) => Number((list.reduce((x, y) => x + y, 0) / list.length).toFixed(2))
for (const which of ['old', 'new'])
  console.log(
    `${which}: speaking ${mean(speaking(which).map((s) => s.drawsPerSecond))} draws/s, app ${mean(speaking(which).map((s) => s.app))} % of a core; quiet ${mean(of(which).map((row) => row.quiet.drawsPerSecond))} draws/s, app ${mean(of(which).map((row) => row.quiet.app))} %; different meters ${of(which).map((row) => row.differentMeters)}`
  )
writeFileSync(join(out, 'result.json'), JSON.stringify({ platform, problems, turns }, null, 1))
console.log(problems.length ? `FAIL ${problems.join('; ')}` : 'PASS')
process.exit(problems.length ? 1 : 0)
