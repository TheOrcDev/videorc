#!/usr/bin/env node
// Plan 263 R3: the ring light never shows in Videorc's own capture.
//
//   VIDEORC_RING_LIGHT_ATTENDED=1 pnpm smoke:ring-light-capture
//
// ATTENDED ONLY (plan 263 STOP): this draws the light on a real screen, in
// the ring light's marker colour, and captures that screen through
// ScreenCaptureKit. Run it only with the owner's go in that session; it
// refuses without VIDEORC_RING_LIGHT_ATTENDED=1. The light is on for a few
// seconds per pass, then off.
//
// Two passes on the GPUI dev app (debug build, isolated profile, fixture
// devices only):
//
// 1. The real filter: the panel's window number reaches the capture filter;
//    `ring-light-state` must report the exclusion confirmed (the matched ids
//    from the backend's status, never the request), and a short recording
//    of the lit screen must hold no marker pixels.
// 2. The negative control (`VIDEORC_RING_LIGHT_NO_EXCLUSION=1`): the panel
//    stays out of the filter, the state must say it shows in the capture,
//    and the same recording must hold the marker. Without that the check
//    proves nothing, and the run fails (plan 263 STOP).
//
// Recording, livestream, Clips and the Preview all read the one capture
// source the filter is applied to; this smoke judges the recording.
// macOS only; it SKIPs, naming the reason, without the dev app's Screen
// Recording grant.

import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { judgePass, markerRatio } from './lib/ring-light-capture.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const RECORD_MS = 4000

function frameBytes(file, ffmpeg) {
  const run = spawnSync(
    ffmpeg,
    [
      '-v',
      'error',
      '-i',
      file,
      '-vf',
      'fps=2,scale=480:-2',
      '-f',
      'rawvideo',
      '-pix_fmt',
      'rgb24',
      '-'
    ],
    { maxBuffer: 512 * 1024 * 1024 }
  )
  if (run.status !== 0) throw new Error(`ffmpeg could not read ${file}: ${run.stderr}`)
  return run.stdout
}

async function pass({ negative, outputDirectory, ffmpeg }) {
  const label = negative ? 'negative' : 'filtered'
  const stateDir = join(outputDirectory, label)
  mkdirSync(stateDir, { recursive: true })
  const app = await launchDevApp({
    timeoutMs: 120000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: stateDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile'),
      // Attended: the light is drawn (plan 263, smoke presentation).
      VIDEORC_RING_LIGHT_VISIBLE: '1',
      ...(negative ? { VIDEORC_RING_LIGHT_NO_EXCLUSION: '1' } : {})
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}, timeoutMs = 20000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  try {
    const before = await command('ring-light-state')
    const target = before.target?.screen
    if (!target) throw new Error(`no screen to light: ${JSON.stringify(before.target)}`)
    // Light it, so its screen's capture source id is known, then capture
    // that screen.
    let state = await command('ring-light-set', {
      on: true,
      marker: true,
      width: 0.1,
      edges: ['top', 'left', 'right', 'bottom']
    })
    const source = state.captureSourceId
    if (!source) throw new Error('the lit screen has no capture source id')
    await command('select-screen-device', { sourceId: source, settleMs: 0 })
    let capture = null
    const until = Date.now() + 15000
    while (Date.now() < until) {
      state = await command('ring-light-state')
      capture = state.capture
      if (capture?.state === 'permission-needed')
        return {
          skip: 'the dev app has no Screen Recording grant (System Settings, Privacy & Security, Screen & System Audio Recording)'
        }
      if (capture?.state === 'live' && capture?.sourceId === source && state.state === 'on') break
      await sleep(250)
    }
    if (capture?.state !== 'live')
      throw new Error(`no live capture of ${source}: ${JSON.stringify(capture)}`)
    await sleep(1200)
    state = await command('ring-light-state')
    const recording = await command('studio-record', { timeoutMs: 20000 }, 30000)
    const started = recording.state?.status ?? {}
    await sleep(RECORD_MS)
    const stopping = await command('studio-stop', { timeoutMs: 30000 }, 40000)
    const stopped = stopping.state?.status ?? {}
    await command('ring-light-set', { on: false, marker: false }).catch(() => undefined)
    const file = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 60000 })
    if (!file || !existsSync(file)) throw new Error(`no recording: ${file}`)
    const ratio = markerRatio(frameBytes(file, ffmpeg))
    const verdict = judgePass({
      negative,
      exclusion: state.exclusion,
      showsInCapture: state.showsInCapture,
      ratio
    })
    return { label, file, ratio, exclusion: state.exclusion, capture, ...verdict }
  } finally {
    await command('ring-light-set', { on: false }).catch(() => undefined)
    await app.stop()
  }
}

async function main() {
  if (process.platform !== 'darwin') {
    console.log('SKIP smoke:ring-light-capture: macOS only (ScreenCaptureKit).')
    return
  }
  if (process.env.VIDEORC_RING_LIGHT_ATTENDED !== '1') {
    console.error(
      "smoke:ring-light-capture draws the ring light on a real screen and captures it: attended only, with the owner's go in this session. Set VIDEORC_RING_LIGHT_ATTENDED=1 to run it."
    )
    process.exitCode = 1
    return
  }
  const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
      join(tmpdir(), `videorc-ring-light-capture-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  const results = []
  for (const negative of [false, true]) {
    const result = await pass({ negative, outputDirectory, ffmpeg })
    if (result.skip) {
      console.log(`SKIP smoke:ring-light-capture: ${result.skip}.`)
      return
    }
    results.push(result)
    console.log(
      `${result.pass ? 'PASS' : 'FAIL'} ${result.label}: exclusion ${result.exclusion}, marker ratio ${result.ratio}`
    )
    for (const failure of result.failures) console.log(`  - ${failure}`)
  }
  writeFileSync(join(outputDirectory, 'ring-light-capture.json'), JSON.stringify(results, null, 2))
  console.log(`report ${join(outputDirectory, 'ring-light-capture.json')}`)
  if (results.some((result) => !result.pass)) process.exitCode = 1
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => {
    console.error(error?.stack ?? String(error))
    process.exitCode = 1
  })
}
