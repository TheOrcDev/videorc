import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import { bridgeConstants, judge, scenarioBanners, SCENARIOS } from './bridge-rehearsal.mjs'

const ZIP = 'Videorc-9.9.9-mac-arm64.zip'
const GPUI_ID = 'dev.example.gpui'
const bridgeRun = {
  gpuiRequests: ['latest-mac.yml', ZIP],
  electronRequests: [],
  zipName: ZIP,
  download: { matchesFeed: true, bundleId: GPUI_ID },
  gpuiBundleId: GPUI_ID,
  nativeChecksBeforeQuit: 0,
  nativeChecks: 1,
  isPackaged: true
}
const plainRun = {
  gpuiRequests: [],
  electronRequests: ['latest-mac.yml'],
  zipName: ZIP,
  download: null,
  gpuiBundleId: GPUI_ID,
  nativeChecksBeforeQuit: 0,
  nativeChecks: 0,
  isPackaged: true
}

test('the marker and the variable are read from the module that owns them', () => {
  const source = readFileSync(
    new URL('../../apps/desktop/src/main/updater-bridge.ts', import.meta.url),
    'utf8'
  )
  const constants = bridgeConstants(source)
  assert.match(constants.markerFile, /^[a-z-]+$/)
  assert.match(constants.bridgeEnv, /^VIDEORC_[A-Z_]+$/)
  assert.equal(constants.feedEnv, 'VIDEORC_UPDATE_FEED_URL')
  assert.throws(() => bridgeConstants('export const OTHER = 1'), /no longer exports/)
})

test('a bridge run passes only when it asked the GPUI feed, never Electron’s, and kept the GPUI app', () => {
  for (const name of ['marker', 'rehearsal']) {
    assert.deepEqual(judge(name, bridgeRun), [], name)
  }
  assert.match(
    judge('marker', { ...bridgeRun, electronRequests: ['latest-mac.yml'] }).join(),
    /asked Electron's feed/
  )
  assert.match(
    judge('marker', { ...bridgeRun, gpuiRequests: [] }).join(),
    /never asked the GPUI feed/
  )
  assert.match(
    judge('marker', { ...bridgeRun, gpuiRequests: ['latest-mac.yml'] }).join(),
    /never downloaded/
  )
  assert.match(judge('marker', { ...bridgeRun, download: null }).join(), /no downloaded archive/)
  assert.match(
    judge('marker', { ...bridgeRun, download: { matchesFeed: false, bundleId: GPUI_ID } }).join(),
    /not the bytes/
  )
  assert.match(
    judge('marker', {
      ...bridgeRun,
      download: { matchesFeed: true, bundleId: 'dev.other' }
    }).join(),
    /holds dev.other/
  )
})

test('every other run passes only when it never touched the GPUI feed', () => {
  for (const name of ['plain', 'variable-alone']) {
    assert.deepEqual(judge(name, plainRun), [], name)
  }
  assert.match(
    judge('plain', { ...plainRun, gpuiRequests: ['latest-mac.yml'] }).join(),
    /asked the GPUI feed/
  )
  assert.match(
    judge('plain', { ...plainRun, electronRequests: [] }).join(),
    /never asked Electron’s own feed/
  )
  assert.match(
    judge('variable-alone', {
      ...plainRun,
      download: { matchesFeed: true, bundleId: GPUI_ID }
    }).join(),
    /downloaded an update/
  )
})

test('Squirrel checks only at quit and only when the bridge is free', () => {
  const lateHold = { ...bridgeRun, nativeChecks: 0 }
  assert.deepEqual(judge('late-html-banner', lateHold), [])
  assert.match(judge('late-html-banner', bridgeRun).join(), /expected 0 Squirrel check/)
  assert.match(judge('marker', { ...bridgeRun, nativeChecksBeforeQuit: 1 }).join(), /before quit/)
  assert.match(judge('marker', lateHold).join(), /expected 1 Squirrel check/)
})

test('a rehearsal app that was not a packaged build proves nothing', () => {
  assert.match(judge('plain', { ...plainRun, isPackaged: false }).join(), /not a packaged build/)
})

test('the scenarios cover the bridge and the three ways a build is not one', () => {
  assert.deepEqual(
    Object.entries(SCENARIOS).map(([name, scenario]) => [name, scenario.bridge]),
    [
      ['marker', true],
      ['rehearsal', true],
      ['plain', false],
      ['variable-alone', false],
      ['html-banner', false],
      ['late-html-banner', true]
    ]
  )
  // Every scenario's app reports a banner list (the hold waits for one); only
  // html-banner's has an HTML banner, and it is a marked build.
  assert.deepEqual(scenarioBanners('marker'), [])
  assert.deepEqual(scenarioBanners('html-banner'), [{ kind: 'html' }])
  assert.equal(SCENARIOS['html-banner'].marker, true)
  assert.throws(() => scenarioBanners('nope'), /unknown scenario/)
  assert.throws(() => judge('nope', plainRun), /unknown scenario/)
})
