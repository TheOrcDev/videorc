// Notarise and staple the GPUI Videorc.app and its DMG (plan 260 S5.1a, the
// release guide's step 4 and 5: `.claude/skills/videorc-release/gpui.md`).
//
// The steps are the ones the S5.1a-SIGN proof ran by hand (evidence/s5-sign,
// `resign-main.sh` and `notarize.mjs`) and Electron's `staple-dmg.mjs` runs for
// its DMG:
//
//   1. the app is already signed with a Developer ID (`sign:gpui:macos:local
//      --identity ...`); an ad hoc or unsigned app is refused before anything is
//      sent to Apple;
//   2. `ditto -c -k --sequesterRsrc --keepParent` the app into a scratch zip,
//      `notarytool submit --wait`, then `notarytool log` whatever the answer;
//   3. `stapler staple` + `stapler validate` the app (an app already stapled is
//      left as it is);
//   4. with a DMG: `dmg:gpui:macos` from the STAPLED app, `codesign` the DMG with
//      the identity that signed the app, notarise, staple and validate it;
//   5. Gatekeeper (`spctl`) on the app and the DMG.
//
// Credentials are the release Mac's own: a notarytool keychain profile
// (`--keychain-profile`, or VIDEORC_NOTARY_KEYCHAIN_PROFILE), else APPLE_ID +
// APPLE_APP_SPECIFIC_PASSWORD (+ APPLE_TEAM_ID) from the environment, else those
// three keys from ~/.videorc-release.env. Nothing else in that file is read.
//
// The app-specific password never goes on a command line, where `ps` would show
// it for the whole `submit --wait`: the fallback stores it, through notarytool's
// own stdin prompt, in a throwaway keychain FILE in a private scratch folder
// (never the login keychain, never the search list), passes notarytool
// `--keychain-profile <name> --keychain <file>`, and deletes that keychain when
// done, whatever happened. No credential is ever printed: every line that leaves
// notarytool is scrubbed.
//
// Everything that runs a command takes a `run` function, so the order of the
// steps and the refusals are tested without Apple or a keychain.
import { spawn, spawnSync } from 'node:child_process'
import { createHash, randomBytes } from 'node:crypto'
import { createReadStream, existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join } from 'node:path'

export const DEFAULT_TEAM_ID = 'C2PA37RB58'
export const NOTARY_TIMEOUT = '2h'
export const INTERRUPT_SIGNALS = ['SIGINT', 'SIGTERM', 'SIGHUP']

// Children started by spawnRunAsync that are still running (only ours).
const liveChildren = new Set()
// Synchronous clean-ups an interrupt runs before the signal takes the process.
const interruptCleanups = new Set()
let interruptHooks = null

function detachInterruptHooks() {
  if (!interruptHooks) return
  for (const [signal, handler] of interruptHooks.handlers) interruptHooks.proc.off(signal, handler)
  interruptHooks = null
}

function interrupted(signal) {
  const { proc } = interruptHooks
  // Our own children only (their pids), never a process group.
  for (const child of liveChildren) {
    try {
      child.kill('SIGTERM')
    } catch {
      // already gone
    }
  }
  for (const cleanup of [...interruptCleanups].reverse()) {
    try {
      cleanup()
    } catch {
      // keep cleaning the rest
    }
  }
  interruptCleanups.clear()
  detachInterruptHooks()
  // The signal's own default action, now that nothing secret is left behind.
  proc.kill(proc.pid, signal)
}

/**
 * Runs `cleanup` (synchronous) if SIGINT, SIGTERM or SIGHUP arrives before the
 * returned function is called: a `finally` never runs when a signal ends Node.
 * Running children of spawnRunAsync are stopped first, then the signal is
 * raised again. `proc` is injectable for tests.
 * @returns {() => void} unregisters the clean-up
 */
export function cleanupOnInterrupt(cleanup, proc = process) {
  interruptCleanups.add(cleanup)
  if (!interruptHooks) {
    const handlers = INTERRUPT_SIGNALS.map((signal) => [signal, () => interrupted(signal)])
    for (const [signal, handler] of handlers) proc.on(signal, handler)
    interruptHooks = { proc, handlers }
  }
  return () => {
    interruptCleanups.delete(cleanup)
    if (interruptCleanups.size === 0) detachInterruptHooks()
  }
}
const CREDENTIAL_KEYS = ['APPLE_ID', 'APPLE_APP_SPECIFIC_PASSWORD', 'APPLE_TEAM_ID']

/** The three APPLE_* keys from an env file's text (`KEY=value`, `export KEY="value"`). */
export function parseNotaryEnvFile(text) {
  const values = {}
  for (const line of String(text).split('\n')) {
    const match = line.match(/^\s*(?:export\s+)?([A-Z_]+)=(.*)$/)
    if (!match || !CREDENTIAL_KEYS.includes(match[1])) continue
    let value = match[2].trim()
    if (/^(['"]).*\1$/.test(value)) value = value.slice(1, -1)
    if (value) values[match[1]] = value
  }
  return values
}

/**
 * How notarytool authenticates: `{ kind: 'keychain-profile', profile, args, secrets }`,
 * ready to use, or `{ kind: 'apple-id', appleId, password, teamId, secrets }`,
 * which `withNotaryProfile` turns into a throwaway keychain profile. `secrets`
 * are the strings `scrub` removes from anything printed or written.
 */
export function resolveNotaryCredentials({
  keychainProfile,
  env = process.env,
  envFile = join(homedir(), '.videorc-release.env'),
  readFile = (path) => (existsSync(path) ? readFileSync(path, 'utf8') : null)
} = {}) {
  const profile = keychainProfile ?? env.VIDEORC_NOTARY_KEYCHAIN_PROFILE?.trim()
  if (profile) {
    return { kind: 'keychain-profile', profile, args: ['--keychain-profile', profile], secrets: [] }
  }
  let source = 'environment'
  let values = Object.fromEntries(
    CREDENTIAL_KEYS.filter((key) => env[key]?.trim()).map((key) => [key, env[key].trim()])
  )
  if (!values.APPLE_ID || !values.APPLE_APP_SPECIFIC_PASSWORD) {
    const text = envFile ? readFile(envFile) : null
    if (text) {
      values = { ...parseNotaryEnvFile(text), ...values }
      source = envFile
    }
  }
  if (!values.APPLE_ID || !values.APPLE_APP_SPECIFIC_PASSWORD) {
    throw new Error(
      'no notarisation credentials: pass --keychain-profile <name>, or set APPLE_ID and APPLE_APP_SPECIFIC_PASSWORD (the release skill keeps them in ~/.videorc-release.env)'
    )
  }
  const teamId = values.APPLE_TEAM_ID ?? DEFAULT_TEAM_ID
  return {
    kind: 'apple-id',
    source,
    teamId,
    appleId: values.APPLE_ID,
    password: values.APPLE_APP_SPECIFIC_PASSWORD,
    secrets: [values.APPLE_APP_SPECIFIC_PASSWORD, values.APPLE_ID]
  }
}

/**
 * Runs `fn(profile)` with credentials notarytool reads from a keychain:
 * `profile = { args, secrets }`. A keychain profile is used as it is. An Apple ID
 * and app-specific password go into a throwaway keychain file: created in a
 * private (0700) scratch folder with a random password, its idle lock removed so
 * a two-hour wait never finds it locked, filled by `notarytool store-credentials
 * --keychain` with the password on stdin (never in argv), and deleted afterwards
 * however `fn` ends. Its own random password is the only thing on a command line.
 */
export async function withNotaryProfile(credentials, run, fn, { proc = process } = {}) {
  if (credentials.kind === 'keychain-profile') {
    return fn({ args: credentials.args, secrets: credentials.secrets })
  }
  const dir = mkdtempSync(join(tmpdir(), 'videorc-notary-keychain-'))
  const keychain = join(dir, 'notary.keychain-db')
  const profile = `videorc-notary-${randomBytes(4).toString('hex')}`
  const keychainPassword = randomBytes(24).toString('base64url')
  const secrets = [...credentials.secrets, keychainPassword]
  const must = (what, result) => {
    if (result.status !== 0) {
      throw new Error(`${what} failed: ${scrub(result.stderr || result.stdout, secrets).trim()}`)
    }
  }
  let created = false
  let cleaned = false
  // Synchronous on purpose: it also runs from a signal handler.
  const cleanup = () => {
    if (cleaned) return
    cleaned = true
    try {
      if (created) run('/usr/bin/security', ['delete-keychain', keychain])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
  const unregister = cleanupOnInterrupt(cleanup, proc)
  try {
    must(
      'creating the throwaway notarisation keychain',
      run('/usr/bin/security', ['create-keychain', '-p', keychainPassword, keychain])
    )
    created = true
    must('removing its idle lock', run('/usr/bin/security', ['set-keychain-settings', keychain]))
    must(
      'storing the notarisation credentials in it',
      run(
        '/usr/bin/xcrun',
        [
          'notarytool',
          'store-credentials',
          profile,
          '--apple-id',
          credentials.appleId,
          '--team-id',
          credentials.teamId,
          '--no-validate',
          '--keychain',
          keychain
        ],
        { input: `${credentials.password}\n` }
      )
    )
    return await fn({ args: ['--keychain-profile', profile, '--keychain', keychain], secrets })
  } finally {
    unregister()
    cleanup()
  }
}

/** `text` with every secret replaced. */
export function scrub(text, secrets) {
  let out = String(text ?? '')
  for (const secret of secrets) {
    if (secret) out = out.split(secret).join('<redacted>')
  }
  return out
}

/** What `codesign -dvv` says about a signature: authorities, team, ad hoc or not. */
export function parseCodesignDetails(text) {
  const lines = String(text).split('\n')
  const authorities = lines
    .filter((line) => line.startsWith('Authority='))
    .map((line) => line.slice('Authority='.length).trim())
  const team = lines
    .find((line) => line.startsWith('TeamIdentifier='))
    ?.split('=')[1]
    ?.trim()
  return {
    adhoc: /Signature=adhoc/.test(text) || /flags=0x[0-9a-f]*\(adhoc/.test(text),
    authorities,
    developerId: authorities.find((name) => name.startsWith('Developer ID Application:')) ?? null,
    teamId: team && team !== 'not set' ? team : null
  }
}

/**
 * The app must carry a Developer ID signature from `teamId` before it goes to
 * Apple: an ad hoc or other-team app is refused here, not after a round trip.
 * @returns {string} the signing identity's full name, which signs the DMG too
 */
export function requireDeveloperIdSignature(details, { teamId = DEFAULT_TEAM_ID, what } = {}) {
  if (details.adhoc)
    throw new Error(`${what} is signed ad hoc: sign it with the Developer ID first`)
  if (!details.developerId) {
    throw new Error(
      `${what} has no Developer ID Application signature (authorities: ${details.authorities.join(', ') || 'none'})`
    )
  }
  if (details.teamId !== teamId) {
    throw new Error(`${what} is signed by team ${details.teamId ?? 'unknown'}, not ${teamId}`)
  }
  return details.developerId
}

/** notarytool's JSON answer: `{ id, status, message }`; null when it is not JSON. */
export function parseNotaryResult(stdout) {
  try {
    const parsed = JSON.parse(String(stdout).trim())
    return parsed && typeof parsed === 'object'
      ? { id: parsed.id ?? null, status: parsed.status ?? null, message: parsed.message ?? null }
      : null
  } catch {
    return null
  }
}

/** The real command runner: never a shell, output captured. */
export function spawnRun(command, args, { input } = {}) {
  const result = spawnSync(command, args, {
    encoding: 'utf8',
    input,
    maxBuffer: 64 * 1024 * 1024
  })
  return {
    status: result.status ?? (result.error ? 127 : 1),
    stdout: result.stdout ?? '',
    stderr: result.stderr ?? (result.error ? String(result.error.message) : '')
  }
}

/**
 * The same, without blocking: Node stays free to handle a signal during a
 * two-hour `notarytool submit --wait`, and the child is tracked so an interrupt
 * stops it (cleanupOnInterrupt).
 */
export function spawnRunAsync(command, args, { input } = {}) {
  return new Promise((resolve) => {
    const child = spawn(command, args, { stdio: ['pipe', 'pipe', 'pipe'] })
    liveChildren.add(child)
    let stdout = ''
    let stderr = ''
    child.stdout.setEncoding('utf8').on('data', (chunk) => (stdout += chunk))
    child.stderr.setEncoding('utf8').on('data', (chunk) => (stderr += chunk))
    child.on('error', (error) => {
      liveChildren.delete(child)
      resolve({ status: 127, stdout, stderr: stderr || error.message })
    })
    child.on('close', (code, signal) => {
      liveChildren.delete(child)
      resolve({
        status: code ?? 1,
        stdout,
        stderr: signal ? `${stderr}\nstopped by ${signal}` : stderr
      })
    })
    child.stdin.on('error', () => {})
    child.stdin.end(input ?? '')
  })
}

/**
 * Sends one file to Apple and waits. Always asks for the log when Apple gave an
 * id, so a rejection says why. Throws unless the answer is `Accepted`.
 * @returns {{ id: string, status: string, log: string }}
 */
export async function notarizeFile({ file, credentials, run, runLong = run, log = () => {} }) {
  const notarytool = async (args) => {
    const result = await runLong('/usr/bin/xcrun', [
      'notarytool',
      ...args,
      ...credentials.args,
      '--output-format',
      'json'
    ])
    return {
      status: result.status,
      stdout: scrub(result.stdout, credentials.secrets),
      stderr: scrub(result.stderr, credentials.secrets)
    }
  }
  log(`submitting ${file} to Apple (waits for the answer, up to ${NOTARY_TIMEOUT})`)
  const submit = await notarytool(['submit', file, '--wait', '--timeout', NOTARY_TIMEOUT])
  const parsed = parseNotaryResult(submit.stdout)
  let logText = ''
  if (parsed?.id) {
    const fetched = await notarytool(['log', parsed.id])
    logText = fetched.stdout || fetched.stderr
  }
  log(`answer: id ${parsed?.id ?? '?'}, status ${parsed?.status ?? '?'} (exit ${submit.status})`)
  if (submit.status !== 0 || parsed?.status !== 'Accepted') {
    const detail = (submit.stderr || submit.stdout).trim().slice(0, 2000)
    const error = new Error(
      `notarisation of ${file} was not accepted: status ${parsed?.status ?? 'unknown'}${parsed?.id ? `, id ${parsed.id}` : ''}${detail ? `: ${detail}` : ''}`
    )
    error.notary = { id: parsed?.id ?? null, status: parsed?.status ?? null, log: logText }
    throw error
  }
  return { id: parsed.id, status: parsed.status, log: logText }
}

/** True when the file already carries a valid ticket. */
export function isStapled(path, run) {
  return run('/usr/bin/xcrun', ['stapler', 'validate', path]).status === 0
}

/** Staples and validates; throws with stapler's own words when either fails. */
export function staple(path, run, log = () => {}) {
  for (const verb of ['staple', 'validate']) {
    const result = run('/usr/bin/xcrun', ['stapler', verb, path])
    if (result.status !== 0) {
      throw new Error(
        `stapler ${verb} ${path} failed: ${(result.stderr || result.stdout).trim().slice(-800)}`
      )
    }
  }
  log(`stapled and validated ${path}`)
}

/** `spctl` for an app (execute) or a DMG (open, primary signature). */
export function gatekeeperArgs(path) {
  return path.endsWith('.dmg')
    ? ['-a', '-vvv', '-t', 'open', '--context', 'context:primary-signature', path]
    : ['-a', '-vvv', '-t', 'exec', path]
}

/** Gatekeeper's verdict; `source=Notarized Developer ID` is the only pass. */
export function gatekeeper(path, run) {
  const result = run('/usr/sbin/spctl', gatekeeperArgs(path))
  const text = `${result.stdout}\n${result.stderr}`
  const source = /source=([^\n]+)/.exec(text)?.[1]?.trim() ?? null
  const accepted = result.status === 0 && /: accepted/.test(text)
  return {
    accepted,
    source,
    notarized: accepted && source === 'Notarized Developer ID',
    output: text.trim()
  }
}

export function sha256File(path) {
  return new Promise((resolve, reject) => {
    const hash = createHash('sha256')
    createReadStream(path)
      .on('data', (chunk) => hash.update(chunk))
      .on('error', reject)
      .on('end', () => resolve(hash.digest('hex')))
  })
}

/**
 * The whole run. `makeDmg(app) -> dmgPath` and `zipApp(app, zip)` are injected
 * (the CLI runs `dmg-gpui-macos.mjs` and `ditto`), as is `run`.
 *
 * @returns {Promise<object>} a record of what was done: submission ids, staples, Gatekeeper
 */
export async function notarizeGpuiMac({
  app,
  dmg = false,
  identity,
  teamId = DEFAULT_TEAM_ID,
  force = false,
  credentials,
  run,
  runLong = run,
  zipApp,
  makeDmg,
  scratchZip,
  proc = process,
  log = () => {}
}) {
  if (!existsSync(join(app, 'Contents', 'Info.plist'))) {
    throw new Error(`${app} is not an app bundle (no Contents/Info.plist)`)
  }
  const details = parseCodesignDetails(
    (() => {
      const result = run('/usr/bin/codesign', ['-dvv', app])
      if (result.status !== 0) throw new Error(`${app} is not signed: ${result.stderr.trim()}`)
      return `${result.stdout}\n${result.stderr}`
    })()
  )
  const appIdentity = requireDeveloperIdSignature(details, { teamId, what: app })
  const verify = run('/usr/bin/codesign', ['--verify', '--deep', '--strict', app])
  if (verify.status !== 0) {
    throw new Error(`codesign --verify --deep --strict ${app} failed: ${verify.stderr.trim()}`)
  }
  const record = { app: { path: app, identity: appIdentity, teamId }, dmg: null }
  const alreadyStapled = !force && isStapled(app, run)
  if (alreadyStapled && !dmg) {
    log(`${app} already carries a valid ticket: not sent again (--force sends it anyway)`)
    record.app.notarization = { reused: true }
    record.app.gatekeeper = gatekeeper(app, run)
    if (!record.app.gatekeeper.notarized) {
      throw new Error(
        `Gatekeeper does not accept ${app} as notarised: ${record.app.gatekeeper.output}`
      )
    }
    return record
  }
  return withNotaryProfile(
    credentials,
    run,
    (profile) =>
      notarizeWithProfile({
        app,
        appIdentity,
        alreadyStapled,
        dmg,
        identity,
        teamId,
        profile,
        run,
        runLong,
        zipApp,
        makeDmg,
        scratchZip,
        log,
        record
      }),
    { proc }
  )
}

async function notarizeWithProfile({
  app,
  appIdentity,
  alreadyStapled,
  dmg,
  identity,
  teamId,
  profile,
  run,
  runLong,
  zipApp,
  makeDmg,
  scratchZip,
  log,
  record
}) {
  const credentials = profile
  if (alreadyStapled) {
    log(`${app} already carries a valid ticket: not sent again (--force sends it anyway)`)
    record.app.notarization = { reused: true }
  } else {
    zipApp(app, scratchZip)
    record.app.notarization = await notarizeFile({
      file: scratchZip,
      credentials,
      run,
      runLong,
      log
    })
    staple(app, run, log)
  }
  record.app.gatekeeper = gatekeeper(app, run)
  if (!record.app.gatekeeper.notarized) {
    throw new Error(
      `Gatekeeper does not accept ${app} as notarised: ${record.app.gatekeeper.output}`
    )
  }

  if (dmg) {
    const dmgPath = makeDmg(app)
    const signWith = identity ?? appIdentity
    const signed = run('/usr/bin/codesign', ['--force', '--sign', signWith, '--timestamp', dmgPath])
    if (signed.status !== 0) {
      throw new Error(`codesign ${dmgPath} failed: ${(signed.stderr || signed.stdout).trim()}`)
    }
    const dmgDetails = parseCodesignDetails(
      (() => {
        const result = run('/usr/bin/codesign', ['-dvv', dmgPath])
        return `${result.stdout}\n${result.stderr}`
      })()
    )
    requireDeveloperIdSignature(dmgDetails, { teamId, what: dmgPath })
    const notarization = await notarizeFile({ file: dmgPath, credentials, run, runLong, log })
    staple(dmgPath, run, log)
    const verdict = gatekeeper(dmgPath, run)
    if (!verdict.notarized) {
      throw new Error(`Gatekeeper does not accept ${dmgPath} as notarised: ${verdict.output}`)
    }
    record.dmg = {
      path: dmgPath,
      identity: dmgDetails.developerId,
      notarization,
      gatekeeper: verdict,
      sha256: await sha256File(dmgPath)
    }
  }
  return record
}

/** The record without Apple's full logs (they go to their own files). */
export function summaryOf(record) {
  const strip = (part) =>
    part && {
      ...part,
      notarization: part.notarization && { ...part.notarization, log: undefined },
      gatekeeper: part.gatekeeper && {
        accepted: part.gatekeeper.accepted,
        source: part.gatekeeper.source
      }
    }
  return { app: strip(record.app), dmg: strip(record.dmg) }
}
