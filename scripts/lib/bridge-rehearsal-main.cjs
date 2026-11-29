'use strict'
// The main process of the bridge rehearsal's app (scripts/rehearse-bridge-update.mjs).
// It runs inside a scratch copy of Electron whose executable is not called
// "electron", so `app.isPackaged` is true, with the real updater.ts bundled next
// to it as updater.cjs. No window, no backend: it starts the updater the way the
// app does, waits for the check to settle, writes what it saw to verdict.json
// and quits (or, with REHEARSAL_HOLD=1, stays up until it is quit, writing
// verdict.json then). With no backend it reports the scenario's banner list itself
// (REHEARSAL_BANNERS), as the app's main does once the backend sends it: the
// bridge holds its hand-over until it knows (plan 260 D17, R3).
const { app, autoUpdater: nativeUpdater } = require('electron')
const fs = require('node:fs')
const path = require('node:path')

const out = process.env.REHEARSAL_OUT
const lines = []
let nativeChecks = 0
nativeUpdater.on('checking-for-update', () => nativeChecks++)
const note = (level, message) => {
  const line = `${new Date().toISOString()} ${level} ${message}`
  lines.push(line)
  fs.appendFileSync(path.join(out, 'updater.log'), `${line}\n`)
}

// A check that is over: an update ready, none to get, or a failure.
const SETTLED = new Set(['downloaded', 'not-available', 'error', 'unsupported'])

// The window-less app must stay up until the check settles.
app.on('window-all-closed', () => {})

app.whenReady().then(async () => {
  const { initAutoUpdater, setBridgeBanners, updaterDiagnostics } = require('./updater.cjs')
  setBridgeBanners(JSON.parse(process.env.REHEARSAL_BANNERS || '[]'))
  initAutoUpdater({ log: note })
  const deadline = Date.now() + Number(process.env.REHEARSAL_WAIT_MS || 120000)
  let settledAt = null
  while (Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250))
    const phase = updaterDiagnostics().status.phase
    if (SETTLED.has(phase)) {
      settledAt ??= Date.now()
      // Allow time to detect an unexpected native check before quit.
      if (Date.now() - settledAt > 4000) break
    } else {
      settledAt = null
    }
  }
  if (process.env.REHEARSAL_LATE_BANNERS) {
    setBridgeBanners(JSON.parse(process.env.REHEARSAL_LATE_BANNERS))
  }
  const nativeChecksBeforeQuit = nativeChecks
  app.once('quit', () => {
    const diagnostics = updaterDiagnostics()
    fs.writeFileSync(
      path.join(out, 'verdict.json'),
      `${JSON.stringify(
        {
          isPackaged: app.isPackaged,
          version: app.getVersion(),
          resourcesPath: process.resourcesPath,
          status: diagnostics.status,
          settled: settledAt !== null,
          nativeChecksBeforeQuit,
          nativeChecks,
          events: diagnostics.recentEvents
        },
        null,
        2
      )}\n`
    )
  })
  // A crossover run quits the app itself, the way a user does (a quit hands a
  // downloaded update to the installer); a rehearsal quits at once.
  if (process.env.REHEARSAL_HOLD === '1') return
  app.quit()
})
