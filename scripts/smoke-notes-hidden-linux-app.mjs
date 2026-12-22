#!/usr/bin/env node
// Notes stays out of a Linux screen recording where the desktop lets Videorc
// hide it: KDE Plasma 6.6 and later (nothing in its place), Hyprland 0.52 and
// later (a black box).
//
//   pnpm smoke:notes-hidden-linux
//
// Run it inside a KDE or Hyprland session made for it, never the desktop you
// work on: it records the whole screen through the real portal, and asks the
// desktop to read its config again. The app is a debug build on an isolated
// profile, with a test note in a marker colour and no camera or microphone.
// Somebody (or the lab) answers the desktop's share dialog once per launch.
// Something has to move on the screen all the time, such as a video.
//
// Every frame of every recording is read. Notes is open before the recording,
// opened and closed during it, kept through two config reloads, minimized and
// restored (on Hyprland: sent to a special workspace and back) and moved
// about (on Hyprland: its workspace left and entered too). A second launch
// leaves Notes unhidden on purpose, does the same and has to find it, also at
// both ends of each recording it stays open in; on Hyprland the black box has
// to be there then.
//
// Then the word in the window: it says "hidden" only while the desktop does,
// and nothing of it stays on the desktop afterwards.
//
// VIDEORC_NOTES_HIDDEN_EXPECT=exposed is for a desktop that can't: Notes has
// to say so, and show. VIDEORC_NOTES_HIDDEN_RECORDER=<command> records with
// something other than the app (it gets `--out <file> --seconds <n>` and asks
// the same portal), to test a desktop's hiding apart from the app's capture.

import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { connect } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import {
  MAX_IGNORED_RATIO,
  MAX_IGNORED_ROWS,
  hiddenFailures,
  markedWithoutNotes,
  mostBlack,
  readHiddenFrames,
  wholeRows
} from './lib/notes-hidden-linux.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const SAMPLE = { width: 640, height: 360 }
const APP_ID = 'dev.theorcdev.videorc'
const hyprland = process.env.HYPRLAND_INSTANCE_SIGNATURE
const recorder = process.env.VIDEORC_NOTES_HIDDEN_RECORDER
const expectExposed = process.env.VIDEORC_NOTES_HIDDEN_EXPECT === 'exposed'

function hypr(request) {
  const path = join(process.env.XDG_RUNTIME_DIR, 'hypr', hyprland, '.socket.sock')
  return new Promise((done, failed) => {
    let answer = ''
    connect(path, function () {
      this.write(request)
    })
      .on('data', (chunk) => (answer += chunk))
      .on('end', () => done(answer.trim()))
      .on('error', failed)
  })
}

function kwin(path, method, ...args) {
  const run = spawnSync(
    'gdbus',
    ['call', '--session', '-d', 'org.kde.KWin', '-o', path, '-m', method, ...args],
    { encoding: 'utf8', timeout: 5000 }
  )
  if (run.status !== 0) throw new Error(`KWin ${method}: ${run.stderr}`)
  return run.stdout.trim()
}

/** Runs `body` once in KWin, on the Notes window `w`, and keeps it for `ms`. */
async function onKwinNotes(body, ms = 0) {
  const name = `notes-hidden-check-${Date.now()}`
  const file = join(process.env.XDG_RUNTIME_DIR, `${name}.js`)
  writeFileSync(
    file,
    `workspace.windowList().forEach(function (w) { if (w.resourceClass == "${APP_ID}" && w.captionNormal == "Notes") { ${body} } });`
  )
  const id = kwin('/Scripting', 'org.kde.kwin.Scripting.loadScript', file, name).match(/\d+/)[0]
  kwin(`/Scripting/Script${id}`, 'org.kde.kwin.Script.run')
  await sleep(ms)
  kwin('/Scripting', 'org.kde.kwin.Scripting.unloadScript', name)
  rmSync(file, { force: true })
}

const hyprNotes = async () =>
  JSON.parse(await hypr('j/clients')).find((c) => c.class === APP_ID && c.title === 'Notes')
let lua = null
/** Hyprland's dispatcher call, in the words of its config. */
const dispatch = async (inLua, classic) => {
  lua ??= (await hypr('eval return true')) === 'ok'
  const answer = await hypr(lua ? `eval hl.dispatch(${inLua})` : `dispatch ${classic}`)
  if (answer !== 'ok') throw new Error(`Hyprland: ${answer}`)
}

const desktop = hyprland
  ? {
      name: 'hyprland',
      blackBox: true,
      reload: () => hypr('reload'),
      hide: async () => {
        const { address } = await hyprNotes()
        await dispatch(
          `hl.dsp.window.move({ workspace = "special:away", window = "address:${address}", follow = false })`,
          `movetoworkspacesilent special:away,address:${address}`
        )
      },
      show: async () => {
        const { address } = await hyprNotes()
        const home = JSON.parse(await hypr('j/activeworkspace')).id
        await dispatch(
          `hl.dsp.window.move({ workspace = "${home}", window = "address:${address}", follow = false })`,
          `movetoworkspacesilent ${home},address:${address}`
        )
      },
      lose: async () => {
        const { address } = await hyprNotes()
        lua ??= (await hypr('eval return true')) === 'ok'
        if (lua)
          await hypr(
            `eval hl.dispatch(hl.dsp.window.set_prop({ prop = "no_screen_share", value = "0", window = "address:${address}" }))`
          )
        // 0.52 writes it in one word; the other name does nothing.
        else
          for (const name of ['no_screen_share', 'noscreenshare'])
            await hypr(`dispatch setprop address:${address} ${name} 0`)
      },
      // Hyprland can't list its rules: a stranger's Notes shows whether one is left.
      left: null,
      move: async () => {
        const { address } = await hyprNotes()
        for (let step = 0; step < 60; step += 1) {
          const x = step % 20 < 10 ? 32 : -32
          await dispatch(
            `hl.dsp.window.move({ x = ${x}, y = 0, relative = true, window = "address:${address}" })`,
            `movewindowpixel ${x} 0,address:${address}`
          )
          await sleep(16)
        }
      },
      leaveAndReturn: async () => {
        const home = JSON.parse(await hypr('j/activeworkspace')).id
        for (const workspace of [home + 1, home, home + 1, home]) {
          await dispatch(`hl.dsp.focus({ workspace = "${workspace}" })`, `workspace ${workspace}`)
          await sleep(700)
        }
      }
    }
  : {
      name: 'kde',
      blackBox: false,
      reload: async () => kwin('/KWin', 'org.kde.KWin.reconfigure'),
      hide: () => onKwinNotes('w.minimized = true;'),
      show: () => onKwinNotes('w.minimized = false;'),
      lose: () => onKwinNotes('w.excludeFromCapture = false;'),
      left: async (pid) =>
        Array.from({ length: 40 }, (_, at) => `videorc-hide-${pid}-${at + 1}`).filter((name) =>
          kwin('/Scripting', 'org.kde.kwin.Scripting.isScriptLoaded', name).includes('true')
        ),
      move: () =>
        onKwinNotes(
          `var step = 0, timer = new QTimer();
           timer.interval = 16;
           timer.timeout.connect(function () {
             var g = w.frameGeometry, x = step % 20 < 10 ? 32 : -32;
             step += 1;
             if (step <= 60) w.frameGeometry = { x: g.x + x, y: g.y, width: g.width, height: g.height };
           });
           timer.start();`,
          1200
        )
    }

function pixels(file, ffmpeg) {
  const { width, height } = SAMPLE
  const run = spawnSync(
    ffmpeg,
    ['-v', 'error', '-i', file, '-vf', `scale=${width}:${height}`, '-fps_mode', 'passthrough']
      // prettier-ignore
      .concat(['-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']),
    { maxBuffer: 1024 * 1024 * 1024 }
  )
  if (run.status !== 0) throw new Error(`ffmpeg could not read ${file}: ${run.stderr}`)
  return run.stdout
}

/** Longer than every step, with the portal's answer before it. */
const OUTSIDE_SECONDS = 6

async function recordOutside(during, file) {
  const running = spawn(
    'sh',
    ['-c', `exec ${recorder} --out "$0" --seconds ${OUTSIDE_SECONDS}`, file],
    { stdio: 'inherit' }
  )
  const ended = new Promise((done) => running.on('exit', done))
  await sleep(1800)
  const facts = (await during()) ?? {}
  const code = await ended
  if (code !== 0) throw new Error(`the recorder failed (${code})`)
  return { facts, file }
}

async function launch(outputDirectory, label, env = {}) {
  const stateDir = join(outputDirectory, label)
  mkdirSync(stateDir, { recursive: true })
  const app = await launchDevApp({
    timeoutMs: 60000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: stateDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      VIDEORC_NOTES_SMOKE_MARKER: '1',
      ...env
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}, timeoutMs = 20000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  return { app, command }
}

async function liveCapture(command) {
  await command('select-screen-device', { sourceId: 'screen:portal:monitor', settleMs: 0 })
  const until = Date.now() + 30000
  let capture = null
  while (Date.now() < until) {
    capture = (await command('ring-light-state')).capture
    if (capture?.state === 'live') break
    await sleep(200)
  }
  if (capture?.state !== 'live') throw new Error(`no live capture: ${JSON.stringify(capture)}`)
}

async function main() {
  if (process.platform !== 'linux' || (!hyprland && !/KDE/.test(process.env.XDG_CURRENT_DESKTOP))) {
    console.log('SKIP smoke:notes-hidden-linux: it needs a KDE Plasma or Hyprland session')
    return
  }
  const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-notes-hidden-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  const report = {}
  let failed = false
  const say = (name, failures, facts) => {
    report[name] = { failures, ...facts }
    failed ||= failures.length > 0
    console.log(
      `${failures.length ? 'FAIL' : 'PASS'} ${desktop.name} ${name} ${JSON.stringify(facts)}`
    )
    for (const failure of failures) console.log(`  - ${failure}`)
  }

  for (const control of [false, true]) {
    const { app, command } = await launch(
      outputDirectory,
      control ? 'control' : 'hidden',
      control ? { VIDEORC_NOTES_NO_EXCLUSION: '1' } : {}
    )
    const state = () => command('notes-window-state')
    /** Opens Notes and waits for its word. How long that took. */
    const open = async () => {
      const started = Date.now()
      await command('notes-window-open')
      let now = await state()
      while ((!now.open || now.checking) && Date.now() - started < 5000) {
        await sleep(20)
        now = await state()
      }
      return { ms: Date.now() - started, ...now }
    }
    const recordInApp = async (during) => {
      const started = await command('studio-record', { timeoutMs: 20000 }, 30000)
      await sleep(700)
      const facts = (await during()) ?? {}
      await sleep(700)
      const stopped = await command('studio-stop', { timeoutMs: 30000 }, 40000)
      const file = await resolveFinalRecordingPath({
        started: started.state?.status ?? {},
        stopped: stopped.state?.status ?? {},
        timeoutMs: 60000
      })
      return { facts, file }
    }
    let ignore = null
    let black = 1
    const record = async (
      name,
      during,
      { mustShow = control || expectExposed, box, baseline, slides, stays, gone } = {}
    ) => {
      // A control's Notes fades in first.
      if (stays) await sleep(600)
      const { facts, file } = recorder
        ? await recordOutside(during, join(outputDirectory, `${control}-${name}.webm`))
        : await recordInApp(during)
      if (!file || !existsSync(file)) throw new Error(`no recording: ${file}`)
      const bytes = pixels(file, ffmpeg)
      if (baseline) {
        ignore = markedWithoutNotes(bytes, SAMPLE)
        black = mostBlack(bytes, SAMPLE)
        const share = (left) => left.reduce((sum, value) => sum + value, 0) / left.length
        const { frames, moving } = readHiddenFrames(bytes, SAMPLE)
        const [pixels, rows] = [share(ignore), share(wholeRows(ignore, SAMPLE))]
        say(
          name,
          [
            ...hiddenFailures({ frames, moving, withNotes: 0, worst: 0 }),
            ...(pixels > MAX_IGNORED_RATIO ? ['too much is red without Notes'] : []),
            ...(rows > MAX_IGNORED_ROWS ? ['red without Notes is in too many rows'] : [])
          ],
          { frames, pixels, rows, black }
        )
        rmSync(file, { force: true })
        return
      }
      const seen = readHiddenFrames(bytes, {
        ...SAMPLE,
        black,
        ignore: slides ? wholeRows(ignore, SAMPLE) : ignore
      })
      const there = mustShow ? 'notes' : desktop.blackBox ? 'box' : null
      say(name, hiddenFailures({ ...seen, mustShow, blackBox: box, stays: stays && there, gone }), {
        ...seen,
        ...facts,
        ...(process.env.VIDEORC_NOTES_HIDDEN_KEEP === '1' ? { file } : {})
      })
      if (process.env.VIDEORC_NOTES_HIDDEN_KEEP !== '1') rmSync(file, { force: true })
    }
    try {
      if (!recorder) await liveCapture(command)
      await record('Notes closed', async () => {}, { baseline: true })
      const first = await open()
      const word = { protected: first.protected, blackBox: first.blackBox, ms: first.ms }
      const wanted = !control && !expectExposed
      say(
        control ? 'control: says it shows' : 'says how it is',
        first.protected === wanted && first.blackBox === (wanted && desktop.blackBox)
          ? []
          : ['the window says otherwise'],
        word
      )
      const prefix = control ? 'control: ' : ''
      await record(`${prefix}open before`, async () => {}, { stays: true })
      await command('notes-window-close')
      await sleep(600)
      await record(
        `${prefix}opened and closed during`,
        async () => {
          const { ms } = await open()
          await sleep(900)
          await command('notes-window-close')
          await sleep(600)
          return { openMs: ms }
        },
        { box: desktop.blackBox }
      )
      await open()
      if (!control && !expectExposed) {
        // The last one's clean-up must not take the next one's hiding with it.
        await record('closed and opened again at once', async () => {
          for (let turn = 0; turn < 12; turn += 1) {
            await command('notes-window-open')
            while (!(await state()).open) await sleep(5)
            await command('notes-window-close')
          }
          await open()
          await sleep(700)
        })
        say('then: hidden', (await state()).protected ? [] : ['it is not'], {})
      }
      const reloads = async () => {
        for (let turn = 0; turn < 2; turn += 1) {
          await desktop.reload()
          await sleep(700)
        }
      }
      await record(`${prefix}two config reloads`, reloads, { stays: true })
      if (expectExposed) continue
      if (!control)
        say('after the reloads', (await state()).protected ? [] : ['it no longer says hidden'], {})
      const minimized = async () => {
        await desktop.hide()
        await sleep(700)
        await desktop.show()
        await sleep(700)
      }
      await record(`${prefix}minimized and restored`, minimized, { stays: true })

      await record(`${prefix}moved about`, () => desktop.move(), { stays: true })
      if (desktop.leaveAndReturn)
        await record(`${prefix}its workspace left and entered`, desktop.leaveAndReturn, {
          slides: true,
          stays: true
        })
      if (control) continue
      if (desktop.blackBox) {
        await command('notes-window-close')
        await sleep(600)
        await record('Notes closed again', async () => {}, { gone: true })
        await open()
      }

      // The desktop shows it again: the red note, at once.
      const lost = Date.now()
      await desktop.lose()
      while ((await state()).protected && Date.now() - lost < 5000) await sleep(10)
      const ms = Date.now() - lost
      say('lost: the red note is back', ms < 2500 ? [] : ['it still says hidden'], { ms })
      await command('notes-window-close')
      await sleep(500)
      const { pid } = app.process
      if (desktop.left) say('closed: nothing left', await desktop.left(pid), { pid })
      const again = await open()
      say('opened again: hidden again', again.protected ? [] : ['it is not'], { ms: again.ms })
      if (process.env.VIDEORC_NOTES_HIDDEN_STRANGER) {
        // Another process's window with our app id and title, opened while
        // ours is hidden.
        const stranger = spawn('sh', ['-c', `exec ${process.env.VIDEORC_NOTES_HIDDEN_STRANGER}`])
        await sleep(1500)
        await command('notes-window-close')
        await record("a stranger's Notes is left alone", async () => {}, { mustShow: true })
        stranger.kill()
        await open()
      } else if (!desktop.left) {
        console.log('SKIP closed: nothing left (it needs VIDEORC_NOTES_HIDDEN_STRANGER)')
      }
      // A crash with Notes open.
      if (desktop.name === 'kde') {
        const there = (await desktop.left(pid)).length
        process.kill(pid, 'SIGKILL')
        await sleep(800)
        const left = await desktop.left(pid)
        say('crashed: nothing left', there === 1 ? left : ['no script was there before'], { there })
      }
    } finally {
      await app.stop()
    }
  }
  const file = join(outputDirectory, 'notes-hidden.json')
  writeFileSync(file, JSON.stringify(report, null, 2))
  console.log(`report ${file}`)
  if (failed) process.exitCode = 1
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => {
    console.error(error?.stack ?? String(error))
    process.exitCode = 1
  })
}
