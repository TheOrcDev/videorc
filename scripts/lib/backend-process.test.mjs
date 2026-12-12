import assert from 'node:assert/strict'
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'

import { backendEnv, PROFILE_OVERRIDE_KEYS, profileEnv, startBackend } from './backend-process.mjs'

const scratch = mkdtempSync(join(tmpdir(), 'videorc-backend-process-test-'))
after(() => rmSync(scratch, { recursive: true, force: true }))

/** A stand-in backend: a shell script that records its pid, then does `body`. */
function fakeBackend(name, body) {
  const path = join(scratch, name)
  const pidFile = `${path}.pid`
  writeFileSync(path, `#!/bin/sh\necho $$ > '${pidFile}'\n${body}\n`)
  chmodSync(path, 0o755)
  return { path, pidFile }
}

const alive = (pid) => {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

async function waitDead(pid, ms = 5000) {
  const deadline = Date.now() + ms
  while (alive(pid) && Date.now() < deadline) await new Promise((r) => setTimeout(r, 50))
  return !alive(pid)
}

const pidOf = (pidFile) => Number(readFileSync(pidFile, 'utf8').trim())
const env = { PATH: process.env.PATH }

// The stand-in backends are /bin/sh scripts (shebang, chmod) and the stop path is
// POSIX signals; startBackend's only user, the crossover harness, runs on macOS
// alone. On Windows these would spawn nothing runnable and leave the file hanging.
const POSIX_STAND_INS = {
  skip:
    process.platform === 'win32' &&
    'POSIX only: /bin/sh stand-in backends and POSIX signals (the crossover harness runs on macOS)'
}

test('profileEnv pins every profile override, the secrets file included, inside the profile', () => {
  const vars = profileEnv('/p')
  for (const key of PROFILE_OVERRIDE_KEYS) assert.ok(key in vars, key)
  assert.equal(vars.VIDEORC_SECRETS_PATH, '/p/app-data/videorc-secrets.json')
  assert.equal(vars.VIDEORC_SECRET_STORE, 'json-file')
  for (const key of [
    'VIDEORC_APP_DATA_DIR',
    'VIDEORC_DATABASE_PATH',
    'VIDEORC_USER_DATA_DIR',
    'VIDEORC_RECORDINGS_DIR'
  ]) {
    assert.ok(vars[key].startsWith('/p/'), key)
  }
})

test('an isolated env replaces inherited overrides; nothing points outside the profile', () => {
  const base = {
    PATH: '/bin',
    VIDEORC_SECRETS_PATH: '/Users/someone/real-secrets.json',
    VIDEORC_DATABASE_PATH: '/Users/someone/real.sqlite3',
    VIDEORC_SECRET_STORE: 'dpapi'
  }
  const out = backendEnv({ base, profileMode: 'isolated', profileDir: '/run/profile' })
  for (const key of PROFILE_OVERRIDE_KEYS) {
    assert.ok(!out[key].includes('/Users/someone'), key)
  }
  assert.equal(out.VIDEORC_SECRETS_PATH, '/run/profile/app-data/videorc-secrets.json')
  assert.equal(out.VIDEORC_SECRET_STORE, 'json-file')
  assert.equal(out.PATH, '/bin')
  assert.equal(out.VIDEORC_USAGE_STATS, '0')
  // The caller's own object is untouched.
  assert.equal(base.VIDEORC_SECRETS_PATH, '/Users/someone/real-secrets.json')
})

test('an account env removes every inherited override from the merged env', () => {
  const base = Object.fromEntries(PROFILE_OVERRIDE_KEYS.map((key) => [key, '/elsewhere']))
  const out = backendEnv({
    base: { ...base, HOME: '/Users/clean' },
    profileMode: 'account',
    extra: { VIDEORC_API_BASE_URL: 'http://127.0.0.1:1' }
  })
  for (const key of PROFILE_OVERRIDE_KEYS) assert.equal(key in out, false, key)
  assert.equal(out.HOME, '/Users/clean')
  assert.equal(out.VIDEORC_API_BASE_URL, 'http://127.0.0.1:1')
  assert.equal(out.VIDEORC_LIVE_STATUS, '0')
})

test('an unknown profile mode, or an isolated one without a folder, is refused', () => {
  assert.throws(() => backendEnv({ base: {}, profileMode: 'shared' }), /unknown profile mode/)
  assert.throws(() => backendEnv({ base: {}, profileMode: 'isolated' }), /needs its folder/)
})

test('startBackend needs the whole environment', async () => {
  await assert.rejects(startBackend({ binary: '/bin/true' }), /whole environment/)
})

test('a backend that exits before READY rejects with its exit code', POSIX_STAND_INS, async () => {
  const fake = fakeBackend('exits', "echo 'boom' >&2\nexit 3")
  await assert.rejects(startBackend({ binary: fake.path, env }), /exited \(3\) before READY:\nboom/)
})

test(
  'no READY line in time: the child is stopped before the promise rejects',
  POSIX_STAND_INS,
  async () => {
    const fake = fakeBackend('silent', 'exec sleep 30')
    await assert.rejects(
      // Long enough for a busy Mac to start the shell (it writes its pid first).
      startBackend({ binary: fake.path, env, timeoutMs: 3000 }),
      /printed no READY line in 3000 ms/
    )
    assert.equal(await waitDead(pidOf(fake.pidFile)), true)
  }
)

test(
  'a READY line that is not JSON: rejected, and the child is stopped',
  POSIX_STAND_INS,
  async () => {
    const fake = fakeBackend('bad-ready', "echo 'READY {not json'\nexec sleep 30")
    await assert.rejects(startBackend({ binary: fake.path, env }), /READY line that is not JSON/)
    assert.equal(await waitDead(pidOf(fake.pidFile)), true)
  }
)

test(
  'a socket that does not open: rejected, and the child is stopped',
  POSIX_STAND_INS,
  async () => {
    // A port that was just free: nothing listens on it.
    const port = await new Promise((resolve) => {
      const server = createServer().listen(0, '127.0.0.1', () => {
        const { port: free } = server.address()
        server.close(() => resolve(free))
      })
    })
    const ready = JSON.stringify({ host: '127.0.0.1', port, token: 't', adminToken: 'a' })
    const fake = fakeBackend('no-socket', `echo 'READY ${ready}'\nexec sleep 30`)
    await assert.rejects(
      startBackend({ binary: fake.path, env, connectTimeoutMs: 3000 }),
      /could not connect|did not open/
    )
    assert.equal(await waitDead(pidOf(fake.pidFile)), true)
  }
)

test(
  'an abort while waiting for READY rejects with its reason and stops the child',
  POSIX_STAND_INS,
  async () => {
    const fake = fakeBackend('aborted', 'exec sleep 30')
    const abort = new AbortController()
    const started = startBackend({ binary: fake.path, env, signal: abort.signal })
    while (!existsSync(fake.pidFile)) await new Promise((r) => setTimeout(r, 20))
    abort.abort(new Error('interrupted by SIGINT'))
    await assert.rejects(started, /interrupted by SIGINT/)
    assert.equal(await waitDead(pidOf(fake.pidFile)), true)
  }
)

test('an already aborted signal starts nothing', async () => {
  const fake = fakeBackend('never', 'exec sleep 30')
  const abort = new AbortController()
  abort.abort(new Error('interrupted'))
  await assert.rejects(
    startBackend({ binary: fake.path, env, signal: abort.signal }),
    /interrupted/
  )
  assert.equal(existsSync(fake.pidFile), false)
})

test(
  'a binary that does not exist or cannot run rejects cleanly (ENOENT, EACCES)',
  POSIX_STAND_INS,
  async () => {
    await assert.rejects(
      startBackend({ binary: join(scratch, 'missing-backend'), env }),
      /could not start .*ENOENT/
    )
    const notExecutable = join(scratch, 'not-executable')
    writeFileSync(notExecutable, '#!/bin/sh\nexit 0\n')
    chmodSync(notExecutable, 0o644)
    await assert.rejects(startBackend({ binary: notExecutable, env }), /could not start .*EACCES/)
  }
)
