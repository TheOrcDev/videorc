import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  REQUIRED_CAMERA_PROFILE_ENV_VARS,
  REQUIRED_RELEASE_ENV_VARS,
  RETIRED_CAMERA_PROFILE_ENV_VARS,
  evaluateMacosReleasePreflight,
  formatMacosReleasePreflightReport
} from './macos-release-preflight.mjs'

function completeEnv(overrides = {}) {
  return {
    APPLE_ID: 'creator@example.test',
    APPLE_APP_SPECIFIC_PASSWORD: 'secret-apple-password',
    VIDEORC_MACOS_PROFILE_APP: 'base64-app-profile-never-printed',
    ...overrides
  }
}

const completeTools = {
  codesign: true,
  spctl: true,
  notarytool: true,
  stapler: true
}

const completePaths = {
  macEntitlements: true,
  macInheritEntitlements: true,
  releaseOutputDir: true
}

// The primary signing path: electron-builder auto-detects the keychain
// "Developer ID Application" identity. dist:release bakes APPLE_TEAM_ID, so the
// ambient env never needs the certificate or team id.
const keychainSigning = { keychainIdentity: true }

describe('evaluateMacosReleasePreflight', () => {
  it('passes with keychain signing and only the notarization env vars present', () => {
    const result = evaluateMacosReleasePreflight({
      env: completeEnv(),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning
    })

    assert.equal(result.ok, true)
    assert.deepEqual(
      result.checks.filter((check) => !check.ok),
      []
    )
  })

  it('does not require APPLE_TEAM_ID in the ambient env (dist:release bakes it)', () => {
    const result = evaluateMacosReleasePreflight({
      env: completeEnv(),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning
    })

    assert.equal(result.ok, true)
    assert.doesNotMatch(formatMacosReleasePreflightReport(result), /APPLE_TEAM_ID/)
  })

  it('fails with named missing prerequisites without printing secret values', () => {
    const result = evaluateMacosReleasePreflight({
      env: completeEnv({
        APPLE_ID: '',
        CSC_LINK: 'never-print-this-certificate',
        CSC_KEY_PASSWORD: 'never-print-this-password'
      }),
      tools: {
        ...completeTools,
        notarytool: false
      },
      paths: {
        ...completePaths,
        releaseOutputDir: false
      },
      signing: { keychainIdentity: false }
    })
    const report = formatMacosReleasePreflightReport(result)

    assert.equal(result.ok, false)
    assert.match(report, /macos-release-preflight: FAIL/)
    assert.match(report, /env: APPLE_ID \(missing\)/)
    assert.match(report, /tool: xcrun notarytool \(missing\)/)
    assert.match(report, /path: apps\/desktop\/release \(missing or not writable\)/)
    assert.doesNotMatch(report, /never-print-this-certificate/)
    assert.doesNotMatch(report, /never-print-this-password/)
  })

  it('requires every notarization environment variable', () => {
    for (const name of REQUIRED_RELEASE_ENV_VARS) {
      const result = evaluateMacosReleasePreflight({
        env: completeEnv({ [name]: '   ' }),
        tools: completeTools,
        paths: completePaths,
        signing: keychainSigning
      })

      assert.equal(result.ok, false, `${name} should be required`)
      assert.match(
        formatMacosReleasePreflightReport(result),
        new RegExp(`env: ${name} \\(missing\\)`)
      )
    }
  })

  it('requires the one Videorc Camera app profile and names it (plan 214)', () => {
    assert.deepEqual(REQUIRED_CAMERA_PROFILE_ENV_VARS, ['VIDEORC_MACOS_PROFILE_APP'])
    assert.deepEqual(RETIRED_CAMERA_PROFILE_ENV_VARS, ['VIDEORC_MACOS_PROFILE_CAMERA'])
    const result = evaluateMacosReleasePreflight({
      env: completeEnv({ VIDEORC_MACOS_PROFILE_APP: '' }),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning
    })
    const report = formatMacosReleasePreflightReport(result)
    assert.equal(result.ok, false)
    assert.match(
      report,
      /env: VIDEORC_MACOS_PROFILE_APP \(missing: the Videorc Camera app provisioning profile \(plan 214/
    )
    assert.doesNotMatch(report, /never-printed/)
    assert.doesNotMatch(report, /VIDEORC_MACOS_PROFILE_CAMERA/)
  })

  it('fails on the retired camera profile variable without printing its value (P0a)', () => {
    const result = evaluateMacosReleasePreflight({
      env: completeEnv({ VIDEORC_MACOS_PROFILE_CAMERA: 'stale-never-printed' }),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning
    })
    const report = formatMacosReleasePreflightReport(result)
    assert.equal(result.ok, false)
    assert.match(report, /env: VIDEORC_MACOS_PROFILE_CAMERA \(set but no longer used/)
    assert.doesNotMatch(report, /stale-never-printed/)
  })

  it('requires the inherit entitlements plist beside the app plist', () => {
    const result = evaluateMacosReleasePreflight({
      env: completeEnv(),
      tools: completeTools,
      paths: { ...completePaths, macInheritEntitlements: false },
      signing: keychainSigning
    })
    assert.equal(result.ok, false)
    assert.match(
      formatMacosReleasePreflightReport(result),
      /path: apps\/desktop\/build-resources\/entitlements\.mac\.inherit\.plist \(missing or not writable\)/
    )
  })

  it('fails on non-macOS hosts', () => {
    const result = evaluateMacosReleasePreflight({
      platform: 'linux',
      env: completeEnv(),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning
    })

    assert.equal(result.ok, false)
    assert.match(formatMacosReleasePreflightReport(result), /platform: macOS host \(got linux\)/)
  })

  it('includes the live GPUI feed bridge-version gate when provided (plan 262 B2)', () => {
    const passed = evaluateMacosReleasePreflight({
      env: completeEnv(),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning,
      bridgeVersionCheck: {
        ok: true,
        bridgeVersion: '0.39.0',
        liveGpuiVersion: '0.38.4',
        problems: []
      }
    })
    assert.equal(passed.ok, true)
    assert.match(
      formatMacosReleasePreflightReport(passed),
      /\[ok\] bridge-version: bridge version above live GPUI feed \(0\.39\.0 > live 0\.38\.4\)/
    )

    const darkFeed = evaluateMacosReleasePreflight({
      env: completeEnv(),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning,
      bridgeVersionCheck: {
        ok: true,
        bridgeVersion: '0.39.0',
        liveGpuiVersion: null,
        feedDark: true,
        note: 'no live GPUI version at https://www.videorc.com/api/updates/gpui/latest-mac.yml (HTTP 404): allowing bridge version 0.39.0',
        problems: []
      }
    })
    assert.equal(darkFeed.ok, true)
    assert.match(formatMacosReleasePreflightReport(darkFeed), /HTTP 404/)

    const refused = evaluateMacosReleasePreflight({
      env: completeEnv(),
      tools: completeTools,
      paths: completePaths,
      signing: keychainSigning,
      bridgeVersionCheck: {
        ok: false,
        bridgeVersion: '0.38.4',
        liveGpuiVersion: '0.38.4',
        problems: ['the bridge build 0.38.4 is at or below the live GPUI feed version 0.38.4']
      }
    })
    assert.equal(refused.ok, false)
    assert.match(
      formatMacosReleasePreflightReport(refused),
      /\[missing\] bridge-version: bridge version above live GPUI feed \(the bridge build 0\.38\.4 is at or below the live GPUI feed version 0\.38\.4\)/
    )
  })

  it('wires B2 into upload preflight (all paths) and gates release preflight on the 0.39.0 floor', () => {
    const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
    const uploadPreflight = readFileSync(
      join(repoRoot, 'scripts', 'preflight-macos-release-upload.mjs'),
      'utf8'
    )
    assert.match(uploadPreflight, /evaluateMacosBridgeFeedPreflight/)
    const releasePreflight = readFileSync(
      join(repoRoot, 'scripts', 'preflight-macos-release.mjs'),
      'utf8'
    )
    assert.match(releasePreflight, /isAtOrAboveBridgeFloor/)
  })
})

describe('evaluateMacosReleasePreflight signing', () => {
  const base = {
    env: completeEnv(),
    tools: completeTools,
    paths: completePaths
  }

  it('accepts a keychain Developer ID identity with no CSC certificate', () => {
    const result = evaluateMacosReleasePreflight({ ...base, signing: { keychainIdentity: true } })

    assert.equal(result.ok, true)
    assert.match(
      formatMacosReleasePreflightReport(result),
      /signing: Developer ID Application \(keychain identity\)/
    )
  })

  it('accepts a CSC_LINK certificate when no keychain identity is present', () => {
    const result = evaluateMacosReleasePreflight({
      ...base,
      env: completeEnv({ CSC_LINK: 'cert', CSC_KEY_PASSWORD: 'pw' }),
      signing: { keychainIdentity: false }
    })

    assert.equal(result.ok, true)
    assert.match(
      formatMacosReleasePreflightReport(result),
      /signing: Developer ID Application \(CSC_LINK certificate\)/
    )
  })

  it('requires the CSC key password alongside CSC_LINK', () => {
    const result = evaluateMacosReleasePreflight({
      ...base,
      env: completeEnv({ CSC_LINK: 'cert' }),
      signing: { keychainIdentity: false }
    })

    assert.equal(result.ok, false)
  })

  it('fails when neither a keychain identity nor a CSC certificate is available', () => {
    const result = evaluateMacosReleasePreflight({ ...base, signing: { keychainIdentity: false } })

    assert.equal(result.ok, false)
    assert.match(
      formatMacosReleasePreflightReport(result),
      /signing: Developer ID Application \(no keychain identity and no CSC_LINK certificate\)/
    )
  })
})
