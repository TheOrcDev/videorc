#!/usr/bin/env node
// Plan 281 S1: Notes plays its text, in the real GPUI app, while it records.
//
//   VIDEORC_APP=gpui pnpm smoke:notes-prompter
//
// On an isolated profile, with a script of its own and the backend's test
// pattern: no real camera, microphone, screen or notes. It checks that the
// text moves at its pace and is redrawn once a device pixel; that the main
// window isn't redrawn for it; that paused costs no redraw at all; that a new
// size, width and pace keep the reader's place; that a pace can be typed while
// the text moves, with the play view's keys off meanwhile; that it ends; and that the
// recording made meanwhile is whole.
//
// VIDEORC_NOTES_PROMPTER_SCALE is the display's scale when it isn't 1.

import { mkdirSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { paceFailures, placeFailures, redrawFailures } from './lib/notes-prompter.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const PARAGRAPH =
  'This is a test script. I read every word of it at an even pace, and the text moves by itself while I do.'
const TEXT = Array.from({ length: 12 }, () => PARAGRAPH).join('\n\n')
const SIZES = { sm: 'S', lg: 'L', xl: 'XL' }
const scale = Number(process.env.VIDEORC_NOTES_PROMPTER_SCALE ?? 1)

async function main() {
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-notes-prompter-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  const app = await launchDevApp({
    timeoutMs: 120000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
      VIDEORC_USER_DATA_DIR: join(outputDirectory, 'profile')
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}, timeoutMs = 20000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  const play = (action) => command('notes-window-play', action ? { action } : {})
  const failures = []
  const report = {}
  const check = (name, found, facts) => {
    report[name] = { failures: found, ...facts }
    console.log(`${found.length ? 'FAIL' : 'PASS'} ${name} ${JSON.stringify(facts)}`)
    for (const failure of found) {
      console.log(`  - ${failure}`)
      failures.push(`${name}: ${failure}`)
    }
  }
  /** Two readings, `seconds` apart, and what the main window drew between. */
  const watch = async (ms) => {
    const shell = (await command('main-window-state')).shellRenders
    const before = await play()
    const started = performance.now()
    await sleep(ms)
    const after = await play()
    const seconds = (performance.now() - started) / 1000
    const main = (await command('main-window-state')).shellRenders - shell
    return { before, after, seconds, main }
  }
  try {
    await command('enable-synthetic-source', { settleMs: 500 })
    await command('notes-window-open')
    const opened = Date.now() + 5000
    // Off screen on a Mac at first; on Linux once the desktop can hide it.
    let notes = await command('notes-window-state')
    while ((!notes.open || notes.revealed === false) && Date.now() < opened) {
      await sleep(50)
      notes = await command('notes-window-state')
    }
    await command('notes-window-save-document', { text: TEXT, fontScale: 'lg' })
    const quiet = await watch(3000).catch(() => null)
    const recording = await command('studio-record', { timeoutMs: 20000 }, 30000)
    await sleep(1500)

    const first = await play('play')
    if (first.asksFirst) await play('anyway')
    const count = await play()
    check('counts in', count.state === 'counting' ? [] : [`it is ${count.state}`], {
      state: count.state
    })
    await sleep(3400)

    const run = await watch(6000)
    // A step moves the text already painted. The window is drawn again for the
    // time left, and when a line has gone by.
    const paints = run.after.paints - run.before.paints
    check(
      'draws the window only when it has to',
      paints > run.seconds * 3 + 3 ? [`${paints} paints in ${run.seconds.toFixed(1)} s`] : [],
      { paints }
    )
    check('plays', [...redrawFailures({ ...run, scale }), ...paceFailures(run)], {
      px: +(run.before.remainingPx - run.after.remainingPx).toFixed(1),
      redraws: run.after.draws - run.before.draws,
      seconds: +run.seconds.toFixed(2)
    })
    // A recording's own clock redraws the main window about once a second.
    check(
      'leaves the main window alone',
      run.main > run.seconds * 3 + 3 ? [`${run.main} main window redraws`] : [],
      { mainRedraws: run.main, quietMainRedraws: quiet?.main ?? null }
    )

    await play('toggle')
    await sleep(300)
    const still = await watch(4000)
    check(
      'paused costs nothing',
      [
        ...(still.after.draws === still.before.draws ? [] : ['it redrew while paused']),
        ...(still.after.timerRuns ? ['its timer runs while paused'] : []),
        ...(still.after.place === still.before.place ? [] : ['it moved while paused'])
      ],
      { redraws: still.after.draws - still.before.draws }
    )

    for (const size of ['xl', 'sm', 'lg']) {
      const before = await play()
      await command('ui-click', { window: 'notes', label: SIZES[size] })
      await sleep(250)
      const after = await play()
      check(`size ${size}`, placeFailures({ text: TEXT, before, after, what: size }), {
        from: before.place,
        to: after.place
      })
    }
    const width = async () => (await command('notes-window-state')).contentBounds?.width
    const [wide, was] = [await play(), await width()]
    await command('notes-window-set-bounds', { width: 420, height: 460 }).catch((error) =>
      console.log(`notes-window-set-bounds: ${error.message}`)
    )
    await sleep(400)
    const is = await width()
    if (is === was) {
      console.log(`SKIP a new width: this desktop kept the window ${was} px wide`)
    } else {
      const after = await play()
      check('a new width', placeFailures({ text: TEXT, before: wide, after, what: 'width' }), {
        width: `${was} to ${is}`,
        from: wide.place,
        to: after.place
      })
    }

    const slow = await play()
    await play('toggle')
    for (let index = 0; index < 10; index += 1) await play('faster')
    await sleep(400)
    const fast = await watch(3000)
    check(
      'a new pace',
      [
        ...(fast.after.wordsPerMinute === slow.wordsPerMinute + 50
          ? []
          : [`${fast.after.wordsPerMinute} words a minute`]),
        ...paceFailures(fast)
      ],
      { wordsPerMinute: fast.after.wordsPerMinute }
    )

    // Typed, while the text moves. The arrow and the minus are the field's.
    const field = { window: 'notes', label: 'Words a minute' }
    const press = (key) => command('ui-key', { window: 'notes', key })
    const typePace = async (text) => {
      await command('ui-click', field)
      await command('ui-type', { window: 'notes', text })
      await sleep(150)
    }
    const typed = {}
    const beforeTyping = await play()
    await typePace('-')
    await press('Home')
    typed.keysOff = await play()
    await press('Escape')
    typed.escaped = await play()
    await typePace('90')
    await press('Enter')
    await sleep(400)
    const slower = await watch(3000)
    typed.clamped = {}
    for (const text of ['999', '7', 'fast']) {
      await typePace(text)
      await press('Enter')
      typed.clamped[text] = (await play()).wordsPerMinute
    }
    await press('Space')
    typed.space = await play()
    check(
      'a typed pace',
      [
        ...(typed.keysOff.wordsPerMinute === beforeTyping.wordsPerMinute &&
        typed.keysOff.place >= beforeTyping.place &&
        typed.keysOff.state === 'playing'
          ? []
          : ['a key in the field reached the play view']),
        ...(typed.escaped.wordsPerMinute === beforeTyping.wordsPerMinute &&
        typed.escaped.state === 'playing'
          ? []
          : ['Escape did not put the pace back']),
        ...(slower.after.wordsPerMinute === 90 ? [] : [`${slower.after.wordsPerMinute}, not 90`]),
        ...paceFailures(slower),
        ...(typed.clamped['999'] === 300 ? [] : [`999 gave ${typed.clamped['999']}`]),
        ...(typed.clamped['7'] === 60 ? [] : [`7 gave ${typed.clamped['7']}`]),
        ...(typed.clamped.fast === 60 ? [] : [`a word gave ${typed.clamped.fast}`]),
        ...(typed.space.state === 'paused' ? [] : ['Space did not pause after Return'])
      ],
      { wordsPerMinute: slower.after.wordsPerMinute, ...typed.clamped }
    )

    const stopping = await command('studio-stop', { timeoutMs: 30000 }, 40000)
    const file = await resolveFinalRecordingPath({
      started: recording.state?.status ?? {},
      stopped: stopping.state?.status ?? {},
      timeoutMs: 60000
    })
    const { metrics, verdict } = await analyzeRecording(file, {
      intendedFps: 30,
      expectAudio: false
    })
    check('the recording is whole', verdict.failures, {
      frames: metrics.observedFrames,
      unique: metrics.uniqueFrameCount
    })

    await play('edit')
    await command('notes-window-save-document', { text: 'One line.' })
    await play('play')
    await sleep(6500)
    const ended = await play()
    check('ends', ended.state === 'ended' && !ended.timerRuns ? [] : [JSON.stringify(ended)], {
      state: ended.state
    })
  } finally {
    await app.stop()
  }
  writeFileSync(join(outputDirectory, 'notes-prompter.json'), JSON.stringify(report, null, 2))
  console.log(failures.length ? `FAIL: ${failures.length}` : 'PASS smoke:notes-prompter')
  if (failures.length) process.exitCode = 1
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => {
    console.error(error?.stack ?? String(error))
    process.exitCode = 1
  })
}
