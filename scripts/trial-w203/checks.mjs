// Trial for W203 and W205, never merged: three checks of the real app, old against new.
//   node scripts/trial-w203/checks.mjs --old <…/target/release/Videorc> --new <…/target/release/Videorc> --out DIR
// Old and new take turns (old, new, new, old), each a cold launch on a profile of its own.
//  1. busy chat, Stream Manager closed: window draws and processor time at ten messages a second.
//  2. Chat row counts on air: what the Studio's Chat row says before, while and after the Stream Manager shows.
//  3. avatar creator sheet released: the app's memory before Check, after three redone rows, and closed again.
// The app is what is built; `scripts/backend-mitm.mjs` stands between it and its engine, pushes the livestream and
// its chat, and answers for the avatar. Nothing goes live, no device is opened, no account is used.
// Accessibility stays off until check 1 is over: with it on, every draw is dearer.
import { spawn, spawnSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync
} from 'node:fs'
import { createServer } from 'node:net'
import { dirname, join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'

import { launchDevApp } from '../lib/app-launcher.mjs'
import { createMitmControl } from '../lib/backend-mitm.mjs'
import {
  cpuBetween,
  isCargoProfileBinary,
  parsePsRows,
  processTree
} from '../lib/perf-gpui-bench.mjs'
import { linuxMeasurement, linuxSnapshot } from '../lib/perf-gpui-linux.mjs'
import { windowsMeasurement, windowsSnapshot } from '../lib/perf-gpui-windows.mjs'
import { requestSmokeCommand } from '../lib/smoke-command-client.mjs'
import { createUiDriver } from '../lib/ui-driver.mjs'

const { values: a } = parseArgs({
  options: {
    old: { type: 'string' },
    new: { type: 'string' },
    out: { type: 'string' },
    seconds: { type: 'string', default: '10' },
    turns: { type: 'string', default: 'old,new,new,old' },
    // The main window in points, as `1008x681`: a hosted Windows screen has no more.
    size: { type: 'string' },
    // `frames.swift` as a program: something that moves beside the app, on a Mac that sends no frames without it.
    frames: { type: 'string' },
    // Tries the script itself: a wheel that moves nothing, as the hosted Mac had it.
    'dead-wheel': { type: 'boolean', default: false }
  }
})
const { platform } = process
const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
const PACK = join(REPO, 'apps', 'desktop', 'resources', 'buddy', 'buddy')
const out = resolve(a.out)
mkdirSync(out, { recursive: true })
for (const side of ['old', 'new'])
  if (!isCargoProfileBinary(a[side]) || !existsSync(a[side]))
    throw new Error(`--${side}: no app in a target folder: ${a[side]}`)

const SHOW = 'w203-trial'
const EVERY_MS = 100
const REDOS = 3
const chatMessage = (n) => ({
  id: `${SHOW}-${n}`,
  platform: 'twitch',
  targetId: 'tw',
  sessionId: SHOW,
  authorId: `viewer-${n % 40}`,
  authorName: `Viewer ${n % 40}`,
  messageText: `Message number ${n}, with a few more words so that it wraps.`,
  eventType: 'message',
  receivedAt: new Date(Date.UTC(2026, 11, 25, 10) + n * 1000).toISOString()
})
const creation = (finishedAt) => ({
  ok: true,
  payload: {
    creation: {
      buildId: 'b1',
      step: 'review',
      pilotsAllowed: 3,
      sheetsRemaining: 0,
      redosRemaining: 9,
      pilotsUsed: 1,
      build: { state: 'built', fresh: true, finishedAt }
    }
  }
})
const ANSWERS = {
  'cohost.settings.get': {
    patch: { persona: { id: SHOW, name: 'Trial', source: 'uploaded', avatar: { kind: 'still' } } }
  },
  'cohost.pet.creation.status': creation('1')
}

/** The built moves on disk: the app's own sheet, 3200×5120, and other bytes behind it for each redo. */
function writeSheet(profile, redo) {
  const pack = join(profile, 'buddy-assets', SHOW, 'creations', 'b1', 'pack')
  mkdirSync(pack, { recursive: true })
  copyFileSync(join(PACK, 'manifest.json'), join(pack, 'manifest.json'))
  const sheet = readFileSync(join(PACK, 'mascot.webp'))
  writeFileSync(
    join(pack, 'mascot.webp'),
    redo ? Buffer.concat([sheet, Buffer.alloc(2 * redo)]) : sheet
  )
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
  if (platform === 'win32') return windowsMeasurement(before, after, pids).cpu.byRolePct.app
  if (platform === 'linux') return linuxMeasurement(before, after, seconds, pids).cpu.byRolePct.app
  return cpuBetween(before, after, seconds, {
    ...pids,
    tree: processTree(after, [pids.appPid, pids.backendPid])
  }).byRolePct.app
}

/** What the app holds, in MB: on the Mac and on Linux the graphics memory is in it. */
function memory(pid) {
  if (platform === 'win32') {
    const run = spawnSync(
      'powershell',
      ['-NoProfile', '-Command', `(Get-Process -Id ${pid}).PrivateMemorySize64`],
      { encoding: 'utf8' }
    )
    return Math.round(Number(run.stdout.trim()) / 1048576)
  }
  if (platform === 'darwin') {
    const run = spawnSync('vmmap', ['--summary', String(pid)], { encoding: 'utf8' })
    const [, size, unit] = /^Physical footprint:\s+([\d.]+)([KMG])/m.exec(run.stdout ?? '') ?? []
    if (!size) throw new Error(`no footprint: ${String(run.stderr).slice(0, 200)}`)
    return Math.round(Number(size) * { K: 1 / 1024, M: 1, G: 1024 }[unit])
  }
  let kb = Number(/^RssAnon:\s+(\d+)/m.exec(readFileSync(`/proc/${pid}/status`, 'utf8'))[1])
  const clients = new Set()
  for (const fd of readdirSync(`/proc/${pid}/fdinfo`)) {
    let text = ''
    try {
      text = readFileSync(`/proc/${pid}/fdinfo/${fd}`, 'utf8')
    } catch {
      continue
    }
    const client = /^drm-client-id:\s+(\d+)/m.exec(text)?.[1]
    if (!client || clients.has(client)) continue
    clients.add(client)
    for (const m of text.matchAll(/^drm-memory-(?:vram|gtt):\s+(\d+) KiB/gm)) kb += Number(m[1])
  }
  return Math.round(kb / 1024)
}

/** The whole screen, for a person to look at. A refusal costs nothing. */
function picture(name) {
  const file = join(out, `${name}.png`)
  if (platform === 'win32') {
    const script = `Add-Type -AssemblyName System.Windows.Forms,System.Drawing
      $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
      $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height
      [System.Drawing.Graphics]::FromImage($m).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
      $m.Save('${file.replaceAll("'", "''")}')`
    spawnSync('powershell', ['-NoProfile', '-Command', script], { timeout: 60000 })
  } else if (platform === 'darwin') spawnSync('screencapture', ['-x', file])
  else spawnSync('grim', [file])
}

const freePort = () =>
  new Promise((go, no) => {
    const server = createServer()
    server.on('error', no)
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => go(port))
    })
  })

async function turn(which, index) {
  const dir = join(out, `${index}-${which}`)
  const profile = join(dir, 'profile')
  mkdirSync(join(dir, 'app-data'), { recursive: true })
  writeSheet(profile, 0)
  const app = resolve(a[which])
  const engine = join(
    dirname(app),
    platform === 'win32' ? 'videorc-backend.exe' : 'videorc-backend'
  )
  // As parity-proof.mjs: Windows can't start a script as a program, so there Node is the backend and loads it first.
  const relay = join(REPO, 'scripts', 'backend-mitm.mjs')
  const [program, relayEnv] =
    platform === 'win32'
      ? [process.execPath, { NODE_OPTIONS: `--import="${pathToFileURL(relay).href}"` }]
      : [relay, {}]
  const port = await freePort()
  const link = createMitmControl(port)
  const started = await launchDevApp({
    env: {
      ...relayEnv,
      VIDEORC_REAL_BACKEND: engine,
      VIDEORC_MITM_CONTROL_PORT: String(port),
      VIDEORC_MITM_INIT_OVERRIDES: JSON.stringify(ANSWERS),
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: dir,
      VIDEORC_APP_DATA_DIR: join(dir, 'app-data'),
      VIDEORC_USER_DATA_DIR: profile
    },
    spawnSpec: { command: app, args: ['--backend', program, '--workspace', REPO], cwd: REPO },
    timeoutMs: 180000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: () => {}
  })
  const row = { which, index, wheel: [], slowestScrollMs: 0 }
  let mover
  try {
    const smoke = started.connections['preview-motion-ready']
    const pids = {
      appPid: started.process.pid,
      backendPid: Number(started.connections['backend-ready'].pid)
    }
    const command = (name, params = {}) =>
      requestSmokeCommand(smoke, name, params, { timeoutMs: 30000 })
    const ui = createUiDriver(smoke, { app: 'gpui' })
    let sent = 0
    const say = async (count, pause = EVERY_MS) => {
      for (let i = 0; i < count; i += 1) {
        sent += 1
        await link.push('liveChat.message', chatMessage(sent))
        await sleep(pause)
      }
    }
    const measure = async (busy) => {
      const first = await command('main-window-state')
      const t = performance.now()
      const from = sent
      let over = false
      const chat = (async () => {
        while (busy && !over) await say(1)
      })()
      const percent = await processor(pids, Number(a.seconds) * 1000)
      const last = await command('main-window-state')
      const seconds = (performance.now() - t) / 1000
      over = true
      await chat
      return {
        drawsPerSecond: Number(((last.shellRenders - first.shellRenders) / seconds).toFixed(2)),
        app: percent,
        messagesPerSecond: Number(((sent - from) / seconds).toFixed(1)),
        page: last.page
      }
    }
    // Presses a control where a person could: a short window has it above or below, or behind the page's header or
    // its bar at the bottom, where a press would hit something else.
    const press = async (name) => {
      const what = { name, role: 'button' }
      const seen = []
      let stuck = 0
      // A page that doesn't follow the wheel may be the app's own fault: it is written down before anything helps.
      let trouble
      let tried = 'another turn of the wheel'
      const helped = () => {
        if (!trouble || trouble.helped) return
        trouble.helped = tried
        console.log(`WHEEL ${which} ${name}: what helped: ${tried}`)
      }
      for (let steps = 0; steps < 40; steps += 1) {
        const { bounds } = await ui.waitFor(what, { timeoutMs: 15000 })
        const answer = await command('ui-tree', { depth: 0 })
        const view = (answer.tree ?? answer).bounds
        const at = bounds.y + bounds.height / 2 - view.y
        const inside = (edge) => at >= edge && at <= view.height - edge
        seen.push(`${Math.round(at)}/${Math.round(view.height)}`)
        // `stuck` with the control in view: the page's end, it comes no nearer the middle.
        if (inside(130) || (stuck > 0 && inside(50))) {
          helped()
          console.log(
            `PRESS ${which} ${name} at ${seen.join(' ')}; slowest scroll ${row.slowestScrollMs} ms`
          )
          return ui.click(what)
        }
        // The page doesn't move: the window may lie behind another one and draw nothing (the tree is the last
        // drawn frame's), or something else takes the wheel. Bring it forward, then make it tall enough.
        if (stuck === 2) {
          tried = 'the window brought to the front'
          await command('main-window-focus')
        }
        if (stuck === 4) {
          tried = 'a taller window'
          const height = Math.min(4000, Math.ceil(at + 200))
          await command('resize-window', { width: Math.round(view.width), height })
          await sleep(1000)
        }
        if (stuck > 6) break
        const off = at - view.height / 2
        const before = await command('main-window-state')
        if (!a['dead-wheel']) await ui.scroll(null, { dy: Math.max(-300, Math.min(300, off)) })
        // The tree is the last drawn frame's, and a hosted Mac draws late: up to three seconds for the page to move.
        const asked = performance.now()
        let now = bounds
        while (Math.abs(now.y - bounds.y) < 1 && performance.now() - asked < 3000) {
          await sleep(100)
          now = (await ui.waitFor(what)).bounds
        }
        if (Math.abs(now.y - bounds.y) >= 1)
          row.slowestScrollMs = Math.max(row.slowestScrollMs, Math.round(performance.now() - asked))
        stuck = Math.abs(now.y - bounds.y) < 1 ? stuck + 1 : 0
        if (!stuck) helped()
        // In view already: this is only the page's end.
        else if (!trouble && !inside(50)) {
          const after = await command('main-window-state')
          trouble = { name, at: seen.at(-1), draws: after.shellRenders - before.shellRenders }
          row.wheel.push(trouble)
          console.log(
            `WHEEL ${which} ${name}: the wheel moved nothing in 3 s at ${trouble.at}, the window drew ${trouble.draws} times after it; ${JSON.stringify(after)}`
          )
          picture(`${index}-${which}-wheel-${row.wheel.length}`)
        }
      }
      throw new Error(`${name} never came into view: ${seen.join(' ')}`)
    }
    if (a.size) {
      const [width, height] = a.size.split('x').map(Number)
      await command('resize-window', { width, height })
    }
    await command('main-window-focus').catch(() => undefined)
    // The Preview shows this machine's screen, 30 pictures a second: they would hide what the chat draws.
    await command('preview-toggle-open')
    for (let tries = 40; !(await command('preview-window-state')).closed; tries -= 1) {
      if (tries <= 0) throw new Error('the Preview never closed')
      await sleep(250)
    }
    // The app arms Clips by itself at launch.
    for (let i = 0; i < 8; i += 1) {
      await command('studio-replay-buffer', { armed: false }).catch(() => undefined)
      await sleep(500)
    }

    // 1. On air, with a destination that has chat.
    await link.push('recording.status', {
      state: 'streaming',
      sessionId: SHOW,
      streamUrl: 'rtmp://127.0.0.1/live/trial',
      startedAt: new Date().toISOString(),
      durationMs: 0
    })
    await link.push('liveChat.snapshot', {
      sessionId: SHOW,
      providers: [
        {
          id: 'tw',
          platform: 'twitch',
          targetId: 'tw',
          state: 'connected',
          read: 'ready',
          write: 'ready'
        }
      ],
      messages: [],
      updatedAt: '2026-12-25T10:00:00Z'
    })
    await sleep(2000)
    if (a.frames) {
      // The on-air clock draws once a second: alone on the screen first, then with something moving beside it.
      const alone = await measure(false)
      picture(`${index}-${which}-alone`)
      mover = spawn(resolve(a.frames), ['mover'], { stdio: 'ignore' })
      await sleep(2000)
      const beside = await measure(false)
      row.frames = { alone: alone.drawsPerSecond, beside: beside.drawsPerSecond }
      console.log(`FRAMES ${which} on air, no chat, draws a second: ${JSON.stringify(row.frames)}`)
    }
    row.quiet = await measure(false)
    row.busy = await measure(true)
    console.log(`DRAWS ${which} ${JSON.stringify({ quiet: row.quiet, busy: row.busy })}`)

    // 2. The row's words. Two seconds, so its once-a-second number has turned.
    const chatRow = async () => {
      await sleep(2000)
      const label = (node) =>
        node &&
        (/^Chat, /.test(node.label ?? '')
          ? node.label
          : (node.children ?? []).map(label).find(Boolean))
      // The first question only switches accessibility on: the tree comes with a later draw.
      let answer
      for (let tries = 20; !answer; tries -= 1) {
        answer = await command('ui-tree', {}).catch((error) => {
          if (tries <= 0) throw error
        })
        if (!answer) await sleep(500)
      }
      return label(answer?.tree ?? answer) ?? 'no Chat row'
    }
    row.sent = sent
    row.neverOpened = await chatRow()
    picture(`${index}-${which}-studio`)
    await command('comments-window-open')
    await sleep(1500)
    await say(3)
    row.whileOpen = await chatRow()
    await command('comments-window-close')
    await sleep(1000)
    await say(4)
    row.afterClosing = await chatRow()
    console.log(
      `ROW ${which} sent ${row.sent}: ${[row.neverOpened, row.whileOpen, row.afterClosing].join(' | ')}`
    )
    await link.push('liveChat.cleared', {})
    await link.push('recording.status', { state: 'idle' })
    await sleep(1000)

    // 3. The creator, on Check.
    await command('open-tab', { tab: 'avatar' })
    await sleep(6000)
    row.memory = { page: memory(pids.appPid) }
    await press('Make it Alive')
    await ui.waitFor({ name: 'Looks right, Looking up' }, { timeoutMs: 15000 })
    await sleep(3000)
    row.memory.check = memory(pids.appPid)
    picture(`${index}-${which}-check`)
    for (let redo = 1; redo <= REDOS; redo += 1) {
      writeSheet(profile, redo)
      await link.set({ 'cohost.pet.creation.status': creation(String(redo + 1)) })
      await link.push('cohost.pet.build.progress', { buildId: 'b1', step: 'done' })
      await sleep(4000)
    }
    row.memory.redone = memory(pids.appPid)
    picture(`${index}-${which}-check-redone`)
    await press('Back')
    await ui.waitForGone({ name: 'Looks right, Looking up' }, { timeoutMs: 15000 })
    await sleep(5000)
    row.memory.closed = memory(pids.appPid)
    console.log(`MEMORY ${which} ${JSON.stringify(row.memory)}`)
  } catch (error) {
    // The other turns still say what they can.
    picture(`${index}-${which}-stopped`)
    row.stopped = String(error.message ?? error).slice(0, 400)
    console.log(`STOPPED ${which} ${row.stopped}`)
  } finally {
    mover?.kill()
    await started.stop()
  }
  return row
}

const turns = []
for (const [i, which] of a.turns.split(',').entries()) {
  turns.push(await turn(which, i + 1))
  console.log(`TURN ${JSON.stringify(turns.at(-1))}`)
}
const problems = []
const noFault = (what) => `the old build does not show ${what} here: this run proves nothing`
for (const row of turns) {
  const at = `turn ${row.index} (${row.which})`
  if (row.stopped) {
    problems.push(`${at}: the trial stopped: ${row.stopped}`)
    continue
  }
  const left = row.memory.closed - row.memory.page
  row.sheetsLeftMb = left
  if (row.quiet.drawsPerSecond > 5)
    problems.push(`${at}: something else draws the window, the draws prove nothing`)
  if (row.busy.messagesPerSecond < 5) problems.push(`${at}: too few messages arrived`)
  if (row.memory.check - row.memory.page < 40) problems.push(`${at}: Check drew no sheet`)
  if (row.which === 'old') {
    // A slow machine puts several messages into one draw: 4.4 a second in a lab turn, 4.9 on the hosted Mac.
    if (row.busy.drawsPerSecond < row.quiet.drawsPerSecond + 2)
      problems.push(`${at}: ${noFault('the draws')}`)
    if (row.neverOpened !== 'Chat, 0 new') problems.push(`${at}: ${noFault('the "0 new" row')}`)
    if (left < 200) problems.push(`${at}: ${noFault('the kept sheets')}`)
  } else {
    if (row.busy.drawsPerSecond > row.quiet.drawsPerSecond + 1.5)
      problems.push(`${at}: messages still draw the window`)
    const want = [`Chat, ${row.sent} new`, 'Chat, 0 new', 'Chat, 4 new']
    const got = [row.neverOpened, row.whileOpen, row.afterClosing]
    if (got.join() !== want.join()) problems.push(`${at}: the row says ${got}, not ${want}`)
    if (left > 100) problems.push(`${at}: ${left} MB stay after closing the creator`)
  }
}
const still = (which) => turns.filter((row) => row.which === which && row.wheel.length).length
console.log(
  `WHEEL turns with a page that did not follow the wheel: old ${still('old')}, new ${still('new')}`
)
if (still('new') && !still('old'))
  problems.push('only the new app has a page that does not follow the wheel')
const mean = (list) => Number((list.reduce((x, y) => x + y, 0) / list.length).toFixed(2))
for (const which of new Set(turns.map((row) => row.which))) {
  const of = turns.filter((row) => row.which === which && !row.stopped)
  if (!of.length) continue
  const m = (read) => mean(of.map(read))
  console.log(
    `${which}: quiet ${m((r) => r.quiet.drawsPerSecond)} draws/s ${m((r) => r.quiet.app)} %; busy ${m((r) => r.busy.drawsPerSecond)} draws/s ${m((r) => r.busy.app)} %; row ${of.map((r) => [r.neverOpened, r.whileOpen, r.afterClosing].join(' | '))}; memory MB page ${m((r) => r.memory.page)}, check ${m((r) => r.memory.check)}, redone ${m((r) => r.memory.redone)}, closed ${m((r) => r.memory.closed)}`
  )
}
writeFileSync(join(out, 'result.json'), JSON.stringify({ platform, problems, turns }, null, 1))
console.log(problems.length ? `FAIL ${problems.join('; ')}` : 'PASS')
process.exit(problems.length ? 1 : 0)
