#!/usr/bin/env node
// Plan 263 R2 + R5: the ring light's panel, read back from AppKit, in the
// smoke run's invisible presentation (the panel built, framed and on screen
// with every flag, its layers at opacity 0: nothing lights the screen, so
// this runs unattended).
//
//   pnpm smoke:ring-light
//
// GPUI dev app, isolated profile, fixture devices only. Checks:
//
// - R2: `ring-light-set {on}` puts the panel up: presentation invisible,
//   layer opacity 0, alpha 1, level 101, Borderless | NonactivatingPanel,
//   click-through, no shadow, kept while Videorc is in the back, the four
//   collection flags, the frame equal to the lit screen's, never key, and
//   the main window's focus unchanged.
// - R5: `global-shortcuts-fire ring-light-toggle` four times inside one
//   second changes the light three times; the fourth is dropped.
// - R2: closing the main window (the debug `main-window-close` command, the
//   close button's own path) takes the light off and the panel away.
//
// Optional: VIDEORC_SMOKE_PROFILE_DIR runs on a seeded profile (devices
// Off) and VIDEORC_SMOKE_DEVGUARD names a device guard binary that takes the
// app's process group and prints BREACH when a camera or microphone turns on.
//
// macOS only (the panel is macOS's; Linux's lands with R6).

import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { appendFileSync, mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { launchDevApp } from './lib/app-launcher.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const BORDERLESS_NONACTIVATING = 1 << 7

async function main() {
  if (process.platform !== 'darwin') {
    console.log('SKIP smoke:ring-light: the native panel is macOS only (Linux: plan 263 R6).')
    return
  }
  const outputDirectory = resolve(
    process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-ring-light-${Date.now()}`)
  )
  mkdirSync(outputDirectory, { recursive: true })
  // VIDEORC_SMOKE_PROFILE_DIR: a seeded profile (devices Off) to run on.
  const profile = process.env.VIDEORC_SMOKE_PROFILE_DIR
    ? resolve(process.env.VIDEORC_SMOKE_PROFILE_DIR)
    : join(outputDirectory, 'profile')
  const app = await launchDevApp({
    timeoutMs: 120000,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
      // A seeded profile (devices Off) when the run names one.
      VIDEORC_USER_DATA_DIR: profile,
      VIDEORC_APP_DATA_DIR: profile
      // Never VIDEORC_RING_LIGHT_VISIBLE here: unattended runs light nothing.
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const command = (name, params = {}) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs: 20000 })
  const passed = []
  const check = (name, fn) => {
    fn()
    passed.push(name)
    console.log(`PASS ${name}`)
  }
  // An OS-level device guard on the app's process group when the run names
  // one: any camera or microphone turning on fails the run. Inside the try,
  // so a bad guard path still stops the app.
  let guard = null
  const breaches = []
  try {
    if (process.env.VIDEORC_SMOKE_DEVGUARD) {
      const pgid = Number(
        execFileSync('ps', ['-o', 'pgid=', '-p', String(app.process.pid)], {
          encoding: 'utf8'
        }).trim()
      )
      guard = spawn(process.env.VIDEORC_SMOKE_DEVGUARD, [String(pgid)], {
        stdio: ['ignore', 'pipe', 'pipe']
      })
      const record = (data) => {
        const text = String(data)
        appendFileSync(join(outputDirectory, 'devguard.log'), text)
        if (/BREACH/.test(text)) breaches.push(text.trim())
      }
      guard.stdout.on('data', record)
      guard.stderr.on('data', record)
      // A guard that cannot start fails the run rather than watching nothing.
      guard.on('error', (error) => breaches.push(`device guard did not start: ${error.message}`))
      console.log(`devguard on pgid ${pgid} (pid ${guard.pid})`)
    }
    const initial = await command('ring-light-state')
    check('starts off, invisible presentation', () => {
      assert.equal(initial.state, 'off')
      assert.equal(initial.presentation, 'invisible')
      assert.equal(initial.panel, null)
    })
    await command('main-window-focus').catch(() => undefined)
    const before = await command('main-window-state')
    await command('ring-light-set', { on: true })
    await sleep(1500)
    const lit = await command('ring-light-state')
    const after = await command('main-window-state')
    check('the panel as AppKit reports it', () => {
      assert.equal(lit.state, 'on')
      assert.equal(lit.lit, false, 'invisible: never drawn')
      const panel = lit.panel
      assert.ok(panel, 'a panel')
      assert.equal(panel.lightOpacity, 0)
      assert.equal(panel.alpha, 1)
      assert.equal(panel.level, 101)
      assert.equal(panel.styleMask, BORDERLESS_NONACTIVATING)
      assert.equal(panel.ignoresMouseEvents, true)
      assert.equal(panel.hasShadow, false)
      assert.equal(panel.hidesOnDeactivate, false)
      assert.deepEqual(panel.collectionBehavior, {
        canJoinAllSpaces: true,
        fullScreenAuxiliary: true,
        stationary: true,
        ignoresCycle: true
      })
      assert.deepEqual(panel.frame, panel.screenFrame, 'the whole screen')
      assert.equal(panel.isKey, false)
      assert.equal(panel.visible, true)
      assert.ok(panel.windowNumber > 0)
    })
    check('the main window kept its focus', () => {
      assert.equal(after.focused ?? after.active, before.focused ?? before.active)
    })

    await command('ring-light-set', { on: false })
    await sleep(1200)
    const fired = []
    for (let i = 0; i < 4; i += 1) {
      await command('global-shortcuts-fire', { action: 'ring-light-toggle' })
      fired.push((await command('ring-light-state')).on)
    }
    check('a fourth shortcut press inside one second changes nothing', () => {
      assert.deepEqual(fired, [true, false, true, true])
    })

    await sleep(1200)
    await command('main-window-focus').catch(() => undefined)
    // The real close path (a smoke-launched app may have no active window,
    // so Close Window from the menu closes nothing).
    await command('main-window-close')
    await sleep(800)
    const closed = await command('ring-light-state')
    check('closing the main window takes the light off and the panel away', () => {
      assert.equal(closed.state, 'off')
      assert.equal(closed.panel, null)
    })
    check('no camera or microphone turned on', () => {
      assert.deepEqual(breaches, [])
    })
  } finally {
    await app.stop()
    if (guard && guard.exitCode === null) guard.kill('SIGTERM')
  }
  console.log(`smoke:ring-light: ${passed.length} checks passed`)
}

main().catch((error) => {
  console.error(error?.stack ?? String(error))
  process.exitCode = 1
})
