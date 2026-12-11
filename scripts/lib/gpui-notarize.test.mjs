import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { test } from 'node:test'

import {
  cleanupOnInterrupt,
  gatekeeper,
  gatekeeperArgs,
  notarizeFile,
  notarizeGpuiMac,
  parseCodesignDetails,
  parseNotaryEnvFile,
  parseNotaryResult,
  requireDeveloperIdSignature,
  resolveNotaryCredentials,
  scrub,
  spawnRunAsync,
  summaryOf,
  withNotaryProfile
} from './gpui-notarize.mjs'

const DEVELOPER_ID = 'Developer ID Application: Example Person (C2PA37RB58)'
const SIGNED = `Executable=/x/Videorc.app/Contents/MacOS/Videorc
Identifier=com.videorc.desktop
CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+7 location=embedded
Authority=${DEVELOPER_ID}
Authority=Developer ID Certification Authority
Authority=Apple Root CA
Timestamp=7 Dec 2026 at 02:00:00
TeamIdentifier=C2PA37RB58`
const ADHOC = `Executable=/x/Videorc.app/Contents/MacOS/Videorc
CodeDirectory v=20400 size=1 flags=0x20002(adhoc,linker-signed) hashes=1+0 location=embedded
Signature=adhoc
TeamIdentifier=not set`
const SECRET = 'abcd-efgh-ijkl-mnop'
const APPLE_ID = 'person@example.com'
const CREDS = resolveNotaryCredentials({
  env: { APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD: SECRET },
  envFile: null
})
// What notarizeFile gets once withNotaryProfile has made the throwaway profile.
const PROFILE = {
  args: ['--keychain-profile', 'videorc-notary-test', '--keychain', '/scratch/notary.keychain-db'],
  secrets: CREDS.secrets
}

function fakeApp() {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-notarize-test-'))
  const app = join(dir, 'Videorc.app')
  mkdirSync(join(app, 'Contents'), { recursive: true })
  writeFileSync(join(app, 'Contents', 'Info.plist'), '<plist/>')
  return { dir, app }
}

/** A runner that answers from a table and records every call. */
function fakeRunner({
  stapled = new Set(),
  notary = () => 'Accepted',
  signature = SIGNED,
  spctl = null
} = {}) {
  const calls = []
  const inputs = []
  let submissions = 0
  const run = (command, args, options = {}) => {
    calls.push([command, ...args])
    if (options.input !== undefined) inputs.push([args[1], options.input])
    const ok = (stdout = '', stderr = '') => ({ status: 0, stdout, stderr })
    if (command.endsWith('security')) return ok()
    if (args[0] === 'notarytool' && args[1] === 'store-credentials') return ok('Credentials saved')
    if (command.endsWith('codesign') && args[0] === '-dvv') return ok('', signature)
    if (command.endsWith('codesign')) return ok()
    if (args[0] === 'stapler' && args[1] === 'validate') {
      return stapled.has(args[2])
        ? ok('The validate action worked!')
        : { status: 65, stdout: '', stderr: 'no ticket' }
    }
    if (args[0] === 'stapler' && args[1] === 'staple') {
      stapled.add(args[2])
      return ok('The staple and validate action worked!')
    }
    if (args[0] === 'notarytool' && args[1] === 'submit') {
      submissions += 1
      const status = notary(args[2])
      return {
        status: status === 'Accepted' ? 0 : 1,
        stdout: JSON.stringify({ id: `id-${submissions}`, status, message: `for ${APPLE_ID}` }),
        stderr: ''
      }
    }
    if (args[0] === 'notarytool' && args[1] === 'log')
      return ok(`{"log":"${args[2]} by ${APPLE_ID}"}`)
    if (command.endsWith('spctl')) {
      const path = args.at(-1)
      if (spctl) return spctl(path)
      return stapled.has(path)
        ? ok('', `${path}: accepted\nsource=Notarized Developer ID\norigin=${DEVELOPER_ID}`)
        : { status: 3, stdout: '', stderr: `${path}: rejected\nsource=Unnotarized Developer ID` }
    }
    throw new Error(`unexpected command ${command} ${args.join(' ')}`)
  }
  return { run, calls, inputs }
}

test('the env file gives only the three APPLE_* keys, quoted or not', () => {
  const values = parseNotaryEnvFile(
    [
      'export APPLE_ID="person@example.com"',
      "APPLE_APP_SPECIFIC_PASSWORD='abcd-efgh-ijkl-mnop'",
      'APPLE_TEAM_ID=C2PA37RB58',
      'VIDEORC_RELEASE_UPLOAD_S3_SECRET_ACCESS_KEY=never-read',
      '# APPLE_ID=commented'
    ].join('\n')
  )
  assert.deepEqual(values, {
    APPLE_ID,
    APPLE_APP_SPECIFIC_PASSWORD: SECRET,
    APPLE_TEAM_ID: 'C2PA37RB58'
  })
})

test('credentials: a keychain profile wins, then the environment, then the env file', () => {
  const profile = resolveNotaryCredentials({
    keychainProfile: 'videorc-notary',
    env: { APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD: SECRET }
  })
  assert.deepEqual(profile.args, ['--keychain-profile', 'videorc-notary'])
  assert.deepEqual(profile.secrets, [])

  const fromEnv = resolveNotaryCredentials({
    env: { APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD: SECRET },
    envFile: '/never/read',
    readFile: () => assert.fail('the env file is read only when the environment lacks the keys')
  })
  assert.equal(fromEnv.source, 'environment')
  assert.equal(fromEnv.teamId, 'C2PA37RB58')

  const fromFile = resolveNotaryCredentials({
    env: {},
    envFile: '/home/.videorc-release.env',
    readFile: () =>
      `APPLE_ID=${APPLE_ID}\nAPPLE_APP_SPECIFIC_PASSWORD=${SECRET}\nAPPLE_TEAM_ID=TEAM123`
  })
  assert.equal(fromFile.source, '/home/.videorc-release.env')
  assert.equal(fromFile.teamId, 'TEAM123')
  assert.ok(fromFile.secrets.includes(SECRET))

  assert.throws(
    () => resolveNotaryCredentials({ env: {}, envFile: null }),
    /no notarisation credentials/
  )
})

test('scrub removes every secret from what is printed', () => {
  assert.equal(
    scrub(`--password ${SECRET} --apple-id ${APPLE_ID}`, CREDS.secrets),
    '--password <redacted> --apple-id <redacted>'
  )
})

test('a Developer ID signature of the team passes; ad hoc, unsigned and other teams do not', () => {
  assert.equal(
    requireDeveloperIdSignature(parseCodesignDetails(SIGNED), { what: 'app' }),
    DEVELOPER_ID
  )
  assert.throws(
    () => requireDeveloperIdSignature(parseCodesignDetails(ADHOC), { what: 'app' }),
    /signed ad hoc/
  )
  assert.throws(
    () =>
      requireDeveloperIdSignature(
        parseCodesignDetails(SIGNED.replace(/TeamIdentifier=.*/, 'TeamIdentifier=OTHER')),
        {
          what: 'app'
        }
      ),
    /team OTHER/
  )
  assert.throws(
    () =>
      requireDeveloperIdSignature(
        parseCodesignDetails('Authority=Apple Development: x\nTeamIdentifier=C2PA37RB58'),
        {
          what: 'app'
        }
      ),
    /no Developer ID Application/
  )
})

test("notarytool's JSON is read; anything else is null", () => {
  assert.deepEqual(parseNotaryResult('{"id":"abc","status":"Accepted","message":"ok"}'), {
    id: 'abc',
    status: 'Accepted',
    message: 'ok'
  })
  assert.equal(parseNotaryResult('Error: HTTP status code: 401'), null)
})

test('Gatekeeper asks about an app as code and a DMG as a signed disk image', () => {
  assert.deepEqual(gatekeeperArgs('/x/Videorc.app'), ['-a', '-vvv', '-t', 'exec', '/x/Videorc.app'])
  assert.deepEqual(gatekeeperArgs('/x/Videorc.dmg').slice(2, 6), [
    '-t',
    'open',
    '--context',
    'context:primary-signature'
  ])
})

test('an Invalid answer throws with its id and still fetches the log; no secret in either', async () => {
  const { run, calls } = fakeRunner({ notary: () => 'Invalid' })
  let error
  try {
    await notarizeFile({ file: '/x/app.zip', credentials: PROFILE, run })
  } catch (caught) {
    error = caught
  }
  assert.match(error.message, /not accepted: status Invalid, id id-1/)
  assert.equal(error.notary.id, 'id-1')
  assert.ok(calls.some((call) => call[1] === 'notarytool' && call[2] === 'log'))
  assert.ok(!error.message.includes(APPLE_ID) && !error.notary.log.includes(APPLE_ID))
})

test('the whole run: app zipped, notarised, stapled; DMG from the stapled app, signed by the same identity, notarised, stapled', async () => {
  const { dir, app } = fakeApp()
  try {
    const dmg = join(dir, 'Videorc-1.2.3-mac-arm64.dmg')
    writeFileSync(dmg, 'dmg bytes')
    const { run, calls } = fakeRunner()
    const order = []
    const record = await notarizeGpuiMac({
      app,
      dmg: true,
      credentials: CREDS,
      run: (command, args) => {
        order.push(`${command.split('/').at(-1)} ${args.slice(0, 2).join(' ')}`)
        return run(command, args)
      },
      zipApp: (from, zip) => order.push(`zip ${from} -> ${zip}`),
      makeDmg: (from) => {
        order.push(`dmg from ${from}`)
        return dmg
      },
      scratchZip: join(dir, 'scratch.zip')
    })
    const index = (prefix) => order.findIndex((step) => step.startsWith(prefix))
    assert.ok(index('zip ') < index('xcrun notarytool submit'))
    assert.ok(index('xcrun stapler staple') < index('dmg from'), 'the DMG holds the stapled app')
    const dmgSign = calls.find((call) => call[0].endsWith('codesign') && call[1] === '--force')
    assert.deepEqual(dmgSign.slice(1), ['--force', '--sign', DEVELOPER_ID, '--timestamp', dmg])
    assert.equal(record.app.notarization.id, 'id-1')
    assert.equal(record.dmg.notarization.id, 'id-2')
    assert.equal(record.app.gatekeeper.source, 'Notarized Developer ID')
    assert.equal(record.dmg.gatekeeper.notarized, true)
    assert.match(record.dmg.sha256, /^[0-9a-f]{64}$/)
    const summary = summaryOf(record)
    assert.equal(summary.app.notarization.log, undefined)
    assert.ok(!JSON.stringify(summary).includes(APPLE_ID))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('an app that already carries a ticket is not sent again unless forced', async () => {
  const { dir, app } = fakeApp()
  try {
    const { run, calls } = fakeRunner({ stapled: new Set([app]) })
    const record = await notarizeGpuiMac({
      app,
      credentials: CREDS,
      run,
      zipApp: () => assert.fail('nothing to zip'),
      makeDmg: () => assert.fail('no DMG asked for'),
      scratchZip: join(dir, 'scratch.zip')
    })
    assert.deepEqual(record.app.notarization, { reused: true })
    assert.ok(!calls.some((call) => call[1] === 'notarytool'))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('an ad hoc app is refused before anything goes to Apple', async () => {
  const { dir, app } = fakeApp()
  try {
    const { run, calls } = fakeRunner({ signature: ADHOC })
    await assert.rejects(
      notarizeGpuiMac({
        app,
        credentials: CREDS,
        run,
        zipApp: () => assert.fail('never zipped'),
        makeDmg: () => assert.fail('never'),
        scratchZip: join(dir, 'scratch.zip')
      }),
      /signed ad hoc/
    )
    assert.ok(!calls.some((call) => call[1] === 'notarytool'))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the app-specific password never reaches a command line: it goes to notarytool on stdin, into a throwaway keychain that is always deleted', async () => {
  const { dir, app } = fakeApp()
  try {
    const dmg = join(dir, 'Videorc-1.2.3-mac-arm64.dmg')
    writeFileSync(dmg, 'dmg bytes')
    const { run, calls, inputs } = fakeRunner()
    await notarizeGpuiMac({
      app,
      dmg: true,
      credentials: CREDS,
      run,
      zipApp: () => {},
      makeDmg: () => dmg,
      scratchZip: join(dir, 'scratch.zip')
    })
    for (const call of calls)
      assert.ok(!call.includes(SECRET), `argv of ${call.slice(0, 3).join(' ')}`)
    assert.ok(!calls.some((call) => call.includes('--password')))
    assert.deepEqual(inputs, [['store-credentials', `${SECRET}\n`]])
    const keychain = calls.find((call) => call[1] === 'create-keychain').at(-1)
    assert.ok(!keychain.includes('login.keychain'))
    for (const submit of calls.filter((call) => call[2] === 'submit' || call[2] === 'log')) {
      assert.deepEqual(submit.slice(-6, -2), [
        '--keychain-profile',
        submit.at(-5),
        '--keychain',
        keychain
      ])
    }
    assert.deepEqual(calls.at(-1).slice(0, 3), ['/usr/bin/security', 'delete-keychain', keychain])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the throwaway keychain is deleted when Apple rejects the submission too', async () => {
  const { run, calls } = fakeRunner({ notary: () => 'Invalid' })
  await assert.rejects(
    withNotaryProfile(CREDS, run, (profile) =>
      notarizeFile({ file: '/x/app.zip', credentials: profile, run })
    ),
    /not accepted/
  )
  const keychain = calls.find((call) => call[1] === 'create-keychain').at(-1)
  assert.ok(calls.some((call) => call[1] === 'delete-keychain' && call[2] === keychain))
  for (const call of calls) assert.ok(!call.includes(SECRET))
})

test('a keychain profile is used as it is: no throwaway keychain', async () => {
  const profile = resolveNotaryCredentials({ keychainProfile: 'videorc-notary', env: {} })
  const { run, calls } = fakeRunner()
  const seen = await withNotaryProfile(profile, run, (ready) => ready.args)
  assert.deepEqual(seen, ['--keychain-profile', 'videorc-notary'])
  assert.equal(calls.length, 0)
})

test('Gatekeeper passes only an accepted assessment whose source is Notarized Developer ID', () => {
  const answer = (status, text) => () => ({ status, stdout: '', stderr: text })
  assert.equal(
    gatekeeper(
      '/x/Videorc.app',
      answer(0, '/x/Videorc.app: accepted\nsource=Notarized Developer ID')
    ).notarized,
    true
  )
  const rejected = gatekeeper(
    '/x/Videorc.app',
    answer(3, '/x/Videorc.app: rejected\nsource=Notarized Developer ID')
  )
  assert.equal(rejected.accepted, false)
  assert.equal(rejected.notarized, false)
  assert.equal(
    gatekeeper('/x/Videorc.app', answer(0, '/x/Videorc.app: accepted\nsource=Developer ID'))
      .notarized,
    false
  )
})

/** A stand-in for `process`: signals are emitted by hand, `kill` is recorded. */
function fakeProcess() {
  const proc = new EventEmitter()
  proc.pid = 4242
  proc.kills = []
  proc.kill = (pid, signal) => proc.kills.push([pid, signal])
  return proc
}

test('a signal during the wait deletes the throwaway keychain and its folder before the signal is raised again', async () => {
  const proc = fakeProcess()
  const { run, calls } = fakeRunner()
  let folder
  let release
  const waiting = new Promise((resolve) => (release = resolve))
  const run2 = withNotaryProfile(
    CREDS,
    run,
    async (profile) => {
      folder = dirname(profile.args.at(-1))
      assert.ok(existsSync(folder))
      proc.emit('SIGTERM')
      await waiting
    },
    { proc }
  )
  await new Promise((resolve) => setImmediate(resolve))
  const keychain = calls.find((call) => call[1] === 'create-keychain').at(-1)
  assert.equal(
    calls.filter((call) => call[1] === 'delete-keychain' && call[2] === keychain).length,
    1
  )
  assert.equal(existsSync(folder), false)
  assert.deepEqual(proc.kills, [[4242, 'SIGTERM']])
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) assert.equal(proc.listenerCount(signal), 0)
  release()
  await run2
  // The finally after it does not delete the keychain a second time.
  assert.equal(calls.filter((call) => call[1] === 'delete-keychain').length, 1)
})

test('after a normal end no signal handler is left behind', async () => {
  const proc = fakeProcess()
  const { run } = fakeRunner()
  await withNotaryProfile(CREDS, run, async () => 'done', { proc })
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) assert.equal(proc.listenerCount(signal), 0)
  assert.deepEqual(proc.kills, [])
})

test('an interrupt stops our own running notarytool child (spawnRunAsync) and runs every clean-up', async () => {
  const proc = fakeProcess()
  const cleaned = []
  const unregister = cleanupOnInterrupt(() => cleaned.push('scratch'), proc)
  const started = Date.now()
  const child = spawnRunAsync(process.execPath, ['-e', 'setTimeout(() => {}, 30_000)'])
  await new Promise((resolve) => setTimeout(resolve, 100))
  proc.emit('SIGHUP')
  const result = await child
  assert.ok(Date.now() - started < 10_000, 'the child was stopped, not waited for')
  assert.match(result.stderr, /stopped by SIGTERM/)
  assert.deepEqual(cleaned, ['scratch'])
  assert.deepEqual(proc.kills, [[4242, 'SIGHUP']])
  unregister()
})

test('spawnRunAsync passes stdin and reports a missing program cleanly', async () => {
  const echoed = await spawnRunAsync(
    process.execPath,
    ['-e', 'process.stdin.pipe(process.stdout)'],
    {
      input: 'on stdin\n'
    }
  )
  assert.deepEqual([echoed.status, echoed.stdout], [0, 'on stdin\n'])
  const missing = await spawnRunAsync('/nonexistent/notarytool', [])
  assert.equal(missing.status, 127)
})

test('the keychain folder is removed even when deleting the keychain throws', async () => {
  const proc = fakeProcess()
  const { run } = fakeRunner()
  const throwingRun = (command, args, options) => {
    if (args[0] === 'delete-keychain') throw new Error('security went away')
    return run(command, args, options)
  }
  let folder
  await assert.rejects(
    withNotaryProfile(
      CREDS,
      throwingRun,
      async (profile) => {
        folder = dirname(profile.args.at(-1))
        assert.ok(existsSync(folder))
      },
      { proc }
    ),
    /security went away/
  )
  assert.equal(existsSync(folder), false)
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) assert.equal(proc.listenerCount(signal), 0)
})
