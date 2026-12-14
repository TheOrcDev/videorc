// OAuth credentials a public desktop build compiles into the Rust backend
// (`option_env!` in crates/videorc-backend/src/oauth.rs). A local macOS
// keychain release reads them from ~/.videorc-release.env. GitHub Actions
// macOS, Windows, and Linux release workflows read repository secrets of the
// same names. A build without them ships with sign-in dead: Windows users
// saw "Twitch OAuth requires VIDEORC_TWITCH_CLIENT_ID." in place of Connect
// because no workflow ever passed these values, so the release preflights
// fail closed on each one.

import { isPlaceholderCredential } from './provider-readiness.mjs'

export const RELEASE_BUNDLED_OAUTH_ENV = [
  // Twitch: public client, device-code flow, id only.
  'VIDEORC_BUNDLED_TWITCH_CLIENT_ID',
  // Kick: the token exchange needs the secret even with PKCE (plan 063).
  'VIDEORC_BUNDLED_KICK_CLIENT_ID',
  'VIDEORC_BUNDLED_KICK_CLIENT_SECRET',
  // Native X Live signs every request with OAuth 1.0a (consumer pair).
  'VIDEORC_BUNDLED_X_OAUTH1_CONSUMER_KEY',
  'VIDEORC_BUNDLED_X_OAUTH1_CONSUMER_SECRET',
  // YouTube (Google approved youtube.force-ssl on 2026-09-30): the Desktop
  // client's token exchange needs the secret even with PKCE (#182).
  'VIDEORC_BUNDLED_YOUTUBE_CLIENT_ID',
  'VIDEORC_BUNDLED_YOUTUBE_CLIENT_SECRET'
]

// VIDEORC_BUNDLED_X_CLIENT_ID is deliberately absent: X OAuth 2.0 uses the
// public client id written into oauth.rs, and an unset GitHub secret expands
// to "" rather than nothing.

/** One preflight check per required credential. Never includes a value. */
export function releaseBundledOauthChecks(env = process.env) {
  return RELEASE_BUNDLED_OAUTH_ENV.map((name) => {
    const value = typeof env[name] === 'string' ? env[name].trim() : ''
    const placeholder = isPlaceholderCredential(value)
    return {
      id: `bundled-oauth-${name}`,
      label: `${name} baked into the backend`,
      ok: value.length > 0 && !placeholder,
      detail: placeholder
        ? 'template text, not a real credential'
        : 'missing: set the repository secret of the same name, or ~/.videorc-release.env for a local macOS keychain release'
    }
  })
}

/**
 * Verifies every required release OAuth credential is present in `env` (not
 * empty or template text) and compiled into `videorc-backend` (`option_env!` in
 * `oauth.rs` / `x_live.rs`). Reports presence and byte length only; never
 * prints or returns any credential value.
 */
export function inspectBundledOauthBinary({
  binary,
  binaryLabel = 'videorc-backend',
  env = process.env
}) {
  const buffer =
    binary === null || binary === undefined
      ? null
      : Buffer.isBuffer(binary)
        ? binary
        : binary instanceof Uint8Array
          ? Buffer.from(binary)
          : Buffer.from(String(binary), 'utf8')
  const problems = []
  const summary = {}
  let reportedMissingBinary = false

  for (const name of RELEASE_BUNDLED_OAUTH_ENV) {
    const value = typeof env[name] === 'string' ? env[name].trim() : ''
    const envLength = Buffer.byteLength(value, 'utf8')
    const placeholder = isPlaceholderCredential(value)
    if (value.length === 0) {
      summary[name] = { envPresent: false, envLength: 0, compiledIn: false }
      problems.push(
        `${name} is missing from the release environment (required to verify ${binaryLabel} carries bundled sign-in credentials).`
      )
      continue
    }
    if (placeholder) {
      summary[name] = {
        envPresent: false,
        envLength,
        placeholder: true,
        compiledIn: false
      }
      problems.push(`${name} in the release environment is template text, not a real credential.`)
      continue
    }
    if (!buffer) {
      summary[name] = { envPresent: true, envLength, compiledIn: false }
      if (!reportedMissingBinary) {
        problems.push(
          `${binaryLabel} could not be read to verify compiled-in bundled sign-in credentials.`
        )
        reportedMissingBinary = true
      }
      continue
    }
    const compiledIn = buffer.includes(Buffer.from(value, 'utf8'))
    summary[name] = { envPresent: true, envLength, compiledIn }
    if (!compiledIn) {
      problems.push(`${binaryLabel} does not contain compiled-in ${name} (${envLength} bytes).`)
    }
  }

  return { ok: problems.length === 0, problems, summary }
}

export function bundledOauthBinaryProblems(args) {
  return inspectBundledOauthBinary(args).problems
}

const BUNDLED_OAUTH_ENV_SET = new Set([...RELEASE_BUNDLED_OAUTH_ENV, 'VIDEORC_BUNDLED_X_CLIENT_ID'])

/**
 * Returns a copy of `env` without any bundled OAuth credential variables so
 * helper child processes (AppImage extraction runtime, ffmpeg probes, signing
 * tools) never inherit release OAuth secrets.
 */
export function stripBundledOauthEnv(env = process.env) {
  const sanitized = {}
  for (const [key, value] of Object.entries(env)) {
    if (!BUNDLED_OAUTH_ENV_SET.has(key)) {
      sanitized[key] = value
    }
  }
  return sanitized
}
