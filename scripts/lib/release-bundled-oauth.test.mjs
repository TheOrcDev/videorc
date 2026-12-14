import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'

import {
  RELEASE_BUNDLED_OAUTH_ENV,
  bundledOauthBinaryProblems,
  inspectBundledOauthBinary,
  releaseBundledOauthChecks,
  stripBundledOauthEnv
} from './release-bundled-oauth.mjs'

const completeBundledOauthEnv = Object.fromEntries(
  RELEASE_BUNDLED_OAUTH_ENV.map((name) => [name, `${name.toLowerCase()}-real-value`])
)

const workflow = (name) =>
  readFileSync(new URL(`../../.github/workflows/${name}`, import.meta.url), 'utf8')

describe('release bundled OAuth credentials', () => {
  it('passes when every required credential is set', () => {
    const checks = releaseBundledOauthChecks(completeBundledOauthEnv)
    assert.equal(checks.length, RELEASE_BUNDLED_OAUTH_ENV.length)
    assert.ok(checks.every((check) => check.ok))
  })

  it('fails each missing, blank or template credential on its own, without its value', () => {
    const env = {
      ...completeBundledOauthEnv,
      VIDEORC_BUNDLED_TWITCH_CLIENT_ID: undefined,
      VIDEORC_BUNDLED_KICK_CLIENT_SECRET: '   ',
      VIDEORC_BUNDLED_X_OAUTH1_CONSUMER_KEY: 'paste-your-client-id-here',
      // An unset GitHub secret expands to "": YouTube sign-in would ship dead.
      VIDEORC_BUNDLED_YOUTUBE_CLIENT_SECRET: ''
    }
    const failed = releaseBundledOauthChecks(env).filter((check) => !check.ok)
    assert.deepEqual(
      failed.map((check) => check.id),
      [
        'bundled-oauth-VIDEORC_BUNDLED_TWITCH_CLIENT_ID',
        'bundled-oauth-VIDEORC_BUNDLED_KICK_CLIENT_SECRET',
        'bundled-oauth-VIDEORC_BUNDLED_X_OAUTH1_CONSUMER_KEY',
        'bundled-oauth-VIDEORC_BUNDLED_YOUTUBE_CLIENT_SECRET'
      ]
    )
    assert.match(failed[2].detail, /template text/)
    for (const check of failed) {
      assert.doesNotMatch(`${check.label} ${check.detail}`, /paste-your|real-value/)
    }
  })

  // The Windows/Linux alpha builds and the hosted macOS release compile the
  // backend in GitHub Actions. The values only reach `cargo build` if the
  // workflow maps each secret into the step that builds, and into the step
  // that runs the preflight or artifact validate.
  it('maps every credential from a repository secret into the building workflows', () => {
    const windows = workflow('release-windows-alpha.yml')
    const linux = workflow('release-linux-alpha.yml')
    const macos = workflow('release-macos.yml')
    const gpuiTestAppImage = workflow('gpui-linux-appimage.yml')
    for (const name of RELEASE_BUNDLED_OAUTH_ENV) {
      const mapping = `${name}: \${{ secrets.${name} }}`
      assert.equal(windows.split(mapping).length - 1, 1, `Windows build step maps ${name}`)
      // Linux: preflight, GPUI build, Electron build, and artifact validation.
      assert.equal(
        linux.split(mapping).length - 1,
        4,
        `Linux preflight + GPUI build + Electron build + validate map ${name}`
      )
      // macOS: once for the signed build, once for release:validate:macos.
      assert.equal(macos.split(mapping).length - 1, 2, `macOS build + validate map ${name}`)
      // gpui-linux-appimage.yml stays a credential-free test/layout build.
      assert.equal(
        gpuiTestAppImage.split(mapping).length - 1,
        0,
        `gpui-linux-appimage.yml must not map ${name}`
      )
    }
    assert.match(gpuiTestAppImage, /Test\/layout build only[\s\S]*release-linux-alpha\.yml/)
    for (const text of [windows, linux, macos, gpuiTestAppImage]) {
      assert.doesNotMatch(text, /VIDEORC_BUNDLED_X_CLIENT_ID/)
    }
  })

  it('verifies compiled-in OAuth credentials in videorc-backend without printing values', () => {
    const binaryWithAll = Buffer.from(
      ['prefix', ...Object.values(completeBundledOauthEnv), 'suffix'].join('\0'),
      'utf8'
    )
    const okResult = inspectBundledOauthBinary({
      binary: binaryWithAll,
      binaryLabel: 'videorc-backend',
      env: completeBundledOauthEnv
    })
    assert.equal(okResult.ok, true)
    assert.deepEqual(okResult.problems, [])
    for (const name of RELEASE_BUNDLED_OAUTH_ENV) {
      assert.deepEqual(okResult.summary[name], {
        envPresent: true,
        envLength: Buffer.byteLength(completeBundledOauthEnv[name], 'utf8'),
        compiledIn: true
      })
    }
    assert.doesNotMatch(JSON.stringify(okResult), /real-value/)

    // Missing one value from the binary fails closed with byte length, never the value.
    const binaryMissingKick = Buffer.from(
      Object.entries(completeBundledOauthEnv)
        .filter(([name]) => name !== 'VIDEORC_BUNDLED_KICK_CLIENT_SECRET')
        .map(([, value]) => value)
        .join('\0'),
      'utf8'
    )
    const missingFromBinary = inspectBundledOauthBinary({
      binary: binaryMissingKick,
      binaryLabel: 'Contents/MacOS/videorc-backend',
      env: completeBundledOauthEnv
    })
    assert.equal(missingFromBinary.ok, false)
    assert.equal(missingFromBinary.problems.length, 1)
    assert.match(
      missingFromBinary.problems[0],
      /Contents\/MacOS\/videorc-backend does not contain compiled-in VIDEORC_BUNDLED_KICK_CLIENT_SECRET \(\d+ bytes\)/
    )
    assert.equal(missingFromBinary.summary.VIDEORC_BUNDLED_KICK_CLIENT_SECRET.compiledIn, false)
    assert.doesNotMatch(JSON.stringify(missingFromBinary), /real-value/)

    // Missing env var, placeholder env var, and unreadable binary all fail closed.
    const badEnv = {
      ...completeBundledOauthEnv,
      VIDEORC_BUNDLED_TWITCH_CLIENT_ID: '',
      VIDEORC_BUNDLED_YOUTUBE_CLIENT_ID: 'paste-your-client-id-here'
    }
    const envProblems = bundledOauthBinaryProblems({
      binary: binaryWithAll,
      binaryLabel: 'videorc-backend',
      env: badEnv
    })
    assert.equal(envProblems.length, 2)
    assert.match(envProblems[0], /VIDEORC_BUNDLED_TWITCH_CLIENT_ID is missing/)
    assert.match(envProblems[1], /VIDEORC_BUNDLED_YOUTUBE_CLIENT_ID.*template text/)
    assert.doesNotMatch(envProblems.join('\n'), /paste-your|real-value/)

    const noBinary = inspectBundledOauthBinary({
      binary: null,
      binaryLabel: 'videorc-backend',
      env: completeBundledOauthEnv
    })
    assert.equal(noBinary.ok, false)
    assert.equal(noBinary.problems.length, 1)
    assert.match(noBinary.problems[0], /could not be read/)
  })

  it('strips bundled OAuth env vars before spawning helper child processes', () => {
    const cleaned = stripBundledOauthEnv({
      PATH: '/usr/bin',
      HOME: '/home/tester',
      VIDEORC_BUNDLED_X_CLIENT_ID: 'x-client',
      ...completeBundledOauthEnv
    })
    assert.deepEqual(cleaned, { PATH: '/usr/bin', HOME: '/home/tester' })
    for (const script of [
      '../check-gpui-packaged-app.mjs',
      '../check-gpui-packaged-app-linux.mjs',
      '../validate-linux-release-artifact.mjs'
    ]) {
      const source = readFileSync(new URL(script, import.meta.url), 'utf8')
      assert.match(source, /stripBundledOauthEnv\(/, `${script} must strip OAuth env from children`)
    }
  })
})
