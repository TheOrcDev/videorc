import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  bridgeHandoffProblems,
  comparePlainVersions,
  plainVersion
} from './gpui-bridge-version.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const desktopPackage = path.join(root, 'apps/desktop/package.json')

// electron-updater exactly as the bridge build loads it (apps/desktop's copy),
// with the `semver` it compares with. Its version check needs no Electron.
const desktopRequire = createRequire(desktopPackage)
const { AppUpdater } = desktopRequire('electron-updater/out/AppUpdater.js')
const semver = createRequire(desktopRequire.resolve('electron-updater'))('semver')

/** Whether a bridge build at `current` would be offered `latest` from its feed. */
async function electronUpdaterOffers(current, latest) {
  const updater = {
    currentVersion: semver.parse(current),
    allowDowngrade: false,
    isUpdateSupported: () => true,
    isUserWithinRollout: () => true
  }
  return AppUpdater.prototype.isUpdateAvailable.call(updater, { version: latest })
}

describe('the bridge build hands over only to a higher GPUI release (I7)', () => {
  it('refuses a GPUI release with the bridge build’s own version', async () => {
    assert.equal(await electronUpdaterOffers('0.40.0', '0.40.0'), false)
    const problems = bridgeHandoffProblems({ bridgeVersion: '0.40.0', gpuiVersion: '0.40.0' })
    assert.equal(problems.length, 1)
    assert.match(problems[0], /not above the bridge build 0\.40\.0/)
  })

  it('refuses the trap as built: both apps read one version source at one commit', () => {
    // apps/videorc/build.rs compiles in apps/desktop/package.json's version,
    // the bridge build's own; a pair built at one commit never hands over.
    const { version } = JSON.parse(readFileSync(desktopPackage, 'utf8'))
    assert.notDeepEqual(bridgeHandoffProblems({ bridgeVersion: version, gpuiVersion: version }), [])
  })

  it('accepts one patch above, and any higher minor or major', async () => {
    for (const gpuiVersion of ['0.40.1', '0.40.10', '0.41.0', '1.0.0']) {
      assert.deepEqual(bridgeHandoffProblems({ bridgeVersion: '0.40.0', gpuiVersion }), [])
      assert.equal(await electronUpdaterOffers('0.40.0', gpuiVersion), true, gpuiVersion)
    }
  })

  it('refuses a lower GPUI release, compared per number, not as text', async () => {
    for (const [bridgeVersion, gpuiVersion] of [
      ['0.40.0', '0.39.9'],
      ['0.40.10', '0.40.9'],
      ['1.0.0', '0.99.99']
    ]) {
      assert.notDeepEqual(bridgeHandoffProblems({ bridgeVersion, gpuiVersion }), [])
      assert.equal(await electronUpdaterOffers(bridgeVersion, gpuiVersion), false, gpuiVersion)
    }
  })

  it('agrees with electron-updater on every plain pair it accepts or refuses', async () => {
    const versions = ['0.39.9', '0.40.0', '0.40.1', '0.40.9', '0.40.10', '0.41.0', '1.0.0']
    for (const bridgeVersion of versions) {
      for (const gpuiVersion of versions) {
        const accepted = bridgeHandoffProblems({ bridgeVersion, gpuiVersion }).length === 0
        assert.equal(
          accepted,
          await electronUpdaterOffers(bridgeVersion, gpuiVersion),
          `${bridgeVersion} -> ${gpuiVersion}`
        )
      }
    }
  })

  it('never lets build metadata or a prerelease carry the difference', async () => {
    // Build metadata is ignored by the comparison: still "no update".
    assert.equal(await electronUpdaterOffers('0.40.0', '0.40.0+gpui'), false)
    for (const [bridgeVersion, gpuiVersion] of [
      ['0.40.0', '0.40.0+gpui'],
      ['0.40.0', '0.40.1-beta.1'],
      // A prerelease bridge build reads its tag's channel file, not latest-*.yml.
      ['0.40.0-bridge', '0.40.1'],
      ['v0.40.0', '0.40.1'],
      ['0.40', '0.40.1'],
      ['0.040.0', '0.40.1']
    ]) {
      assert.notDeepEqual(bridgeHandoffProblems({ bridgeVersion, gpuiVersion }), [], gpuiVersion)
    }
  })

  it('reads plain versions only', () => {
    assert.deepEqual(plainVersion('0.40.10'), [0, 40, 10])
    assert.equal(plainVersion('0.40.1-beta.1'), null)
    assert.equal(plainVersion(undefined), null)
    assert.equal(comparePlainVersions([0, 40, 10], [0, 40, 9]), 1)
    assert.equal(comparePlainVersions([0, 40, 0], [0, 40, 0]), 0)
  })
})
