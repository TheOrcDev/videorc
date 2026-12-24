import test from 'node:test'
import assert from 'node:assert/strict'
import net from 'node:net'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { existsSync, mkdtempSync, readdirSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import {
  acquirePortLock,
  acquireHostSmokeLock,
  withBuildSlot,
  parseDarwinMemory,
  parseLinuxMemory,
  parseAvailableMemory,
  waitForHostMemory,
  liveStreamPids,
  waitWhileVideorcLive,
  readSentinelWaiters,
  joinSlotQueue,
  liveSlotTickets,
  mayTryNow,
  leaveSlotQueue,
  sentinelPidAlive,
  waitForSentinelAdmission,
  installedAppOnAirMarkerPath,
  onAirMarkerPid,
  readOnAirMarkerPids
} from './host-lock.mjs'
import { prepareSmokeLaunch } from './app-launcher.mjs'

// Host admission is off on Windows by design (#937): acquirePortLock, the host lock and the
// build slots admit everything there, so the TCP mutual-exclusion cases have nothing to test.
// The Windows contract is pinned below; docs/windows-dev-loop.md names what stays unverified.
const WINDOWS_ADMISSION_OFF =
  process.platform === 'win32' &&
  'host admission is off on Windows by design: acquirePortLock, acquireHostSmokeLock and withBuildSlot admit every caller'
// The timeout only ends a deadlock. These tests start several Node processes,
// and on a busy runner one of them passed the old 10 s (2026-12-20).
const portTest = (name, fn) => test(name, { skip: WINDOWS_ADMISSION_OFF, timeout: 30000 }, fn)
async function freePort() {
  const server = net.createServer()
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const port = server.address().port
  await new Promise((done) => server.close(done))
  if ((port >= 47868 && port <= 47872) || port > 65533) return freePort()
  return port
}
function child(code, env = {}) {
  return spawn(
    process.execPath,
    [
      '--input-type=module',
      '-e',
      `import { acquirePortLock, acquireHostSmokeLock, withBuildSlot } from ${JSON.stringify(new URL('./host-lock.mjs', import.meta.url).href)}; ${code}`
    ],
    {
      env: {
        ...process.env,
        VIDEORC_SMOKE_HOST_LOCK_HOLDER: '',
        VIDEORC_SMOKE_BUILD_SLOT_HOLDER: '',
        ...env
      },
      stdio: ['ignore', 'pipe', 'pipe', 'ipc']
    }
  )
}
async function message(proc) {
  return (await once(proc, 'message'))[0]
}
async function stop(proc) {
  if (proc.exitCode !== null || proc.signalCode !== null) return
  const exited = once(proc, 'exit')
  proc.kill('SIGKILL')
  await exited
}
portTest('acquire, timeout names holder, release, reacquire', async () => {
  const port = await freePort()
  const lock = await acquirePortLock({ port })
  try {
    await assert.rejects(
      acquirePortLock({ port, waitMs: 0 }),
      (error) =>
        error.message.includes(`pid ${process.pid}`) &&
        error.message.includes('VIDEORC_SMOKE_HOST_LOCK_WAIT_MS')
    )
  } finally {
    await lock.release()
  }
  const next = await acquirePortLock({ port, waitMs: 0 })
  await next.release()
})
portTest('child waits for release and reports the holder', async (t) => {
  const port = await freePort()
  const lock = await acquirePortLock({ port })
  t.after(() => lock.release())
  const proc = child(
    `const lock = await acquirePortLock({port:${port},pollMs:10, log: line => process.send(line)}); process.send('acquired'); process.on('message', async () => { await lock.release(); process.disconnect() })`
  )
  t.after(() => stop(proc))
  assert.match(await message(proc), new RegExp(`pid ${process.pid}`))
  const acquired = message(proc)
  await lock.release()
  assert.equal(await acquired, 'acquired')
  proc.send('release')
  await once(proc, 'exit')
})
portTest('SIGKILL releases ownership immediately', async (t) => {
  const port = await freePort()
  const proc = child(
    `await acquirePortLock({port:${port}}); process.send('held'); setInterval(()=>{},1000)`
  )
  t.after(() => stop(proc))
  assert.equal(await message(proc), 'held')
  await stop(proc)
  const lock = await acquirePortLock({ port, waitMs: 0 })
  await lock.release()
})
portTest('host lock is reentrant in process and inherited by children', async (t) => {
  const port = await freePort()
  const proc = child(
    `const a = await acquireHostSmokeLock(); const b = await acquireHostSmokeLock(); process.send(a === b); process.on('message', () => process.disconnect())`,
    { VIDEORC_SMOKE_LOCK_PORT: String(port) }
  )
  t.after(() => stop(proc))
  assert.equal(await message(proc), true)
  const inherited = await acquireHostSmokeLock({
    env: { VIDEORC_SMOKE_HOST_LOCK_HOLDER: String(proc.pid) }
  })
  await inherited.release()
  proc.send('done')
  await once(proc, 'exit')
})
portTest('exactly N slots, nested builds and inherited holders', async (t) => {
  // Reserve arbitrary free ports independently; use a one-port base for each capacity test.
  let base
  for (;;) {
    base = await freePort()
    let a
    try {
      a = await acquirePortLock({ port: base + 1, waitMs: 0 })
      const b = await acquirePortLock({ port: base + 2, waitMs: 0 })
      await a.release()
      await b.release()
      break
    } catch {
      /* Pick another ephemeral range. */
    } finally {
      await a?.release()
    }
  }
  const env = { VIDEORC_SMOKE_LOCK_PORT: String(base), VIDEORC_SMOKE_BUILD_SLOTS: '2' }
  let active = 0
  let peak = 0
  await Promise.all(
    Array.from({ length: 5 }, () =>
      withBuildSlot(
        async () => {
          active++
          peak = Math.max(peak, active)
          await withBuildSlot(async () => {}, { env })
          await delay(20)
          active--
        },
        { env, pollMs: 5, log: () => {} }
      )
    )
  )
  assert.equal(peak, 2)
  const proc = child(
    `await withBuildSlot(async () => { process.send('held'); await new Promise(r => process.on('message',r)) }); process.disconnect()`,
    env
  )
  t.after(() => stop(proc))
  assert.equal(await message(proc), 'held')
  await withBuildSlot(async () => {}, {
    env: { ...env, VIDEORC_SMOKE_BUILD_SLOT_HOLDER: String(proc.pid) }
  })
  proc.send('done')
  await once(proc, 'exit')
})
portTest('release never waits on a peer that probed the lock port', async (t) => {
  const port = await freePort()
  const lock = await acquirePortLock({ port })
  // T3 Code probes every new localhost listener (HTTP GET, TLS hello) and keeps the socket open.
  const peer = net.connect({ host: '127.0.0.1', port })
  t.after(() => peer.destroy())
  peer.on('error', () => {})
  const hungUp = new Promise((done) => peer.once('close', done))
  peer.write('GET / HTTP/1.1\r\nhost: localhost\r\n\r\n')
  await delay(50)
  assert.equal(await Promise.race([lock.release().then(() => true), delay(2000, false)]), true)
  await hungUp
})
test(
  'Windows admits every smoke and build without taking a port',
  { skip: process.platform !== 'win32' && 'pins the Windows-only no-op admission', timeout: 10000 },
  async (t) => {
    // A listener already owns this port, so a real lock could only wait or time out.
    const port = await freePort()
    const owner = net.createServer((socket) => socket.destroy())
    owner.listen({ host: '127.0.0.1', port, exclusive: true })
    await once(owner, 'listening')
    t.after(() => new Promise((done) => owner.close(done)))
    await (await acquirePortLock({ port, waitMs: 0 })).release()
    await (await acquirePortLock({ port: 0, waitMs: 0 })).release()
    const env = { VIDEORC_SMOKE_LOCK_PORT: String(port) }
    const first = await acquireHostSmokeLock({ env })
    const second = await acquireHostSmokeLock({ env })
    await first.release()
    await second.release()
    assert.notEqual(process.env.VIDEORC_SMOKE_HOST_LOCK_HOLDER, String(process.pid))
    const slotEnv = { VIDEORC_SMOKE_LOCK_PORT: String(port - 1), VIDEORC_SMOKE_BUILD_SLOTS: '1' }
    let active = 0
    let peak = 0
    let releaseAll
    const gate = new Promise((done) => (releaseAll = done))
    const builds = Array.from({ length: 3 }, () =>
      withBuildSlot(
        async () => {
          peak = Math.max(peak, ++active)
          await gate
          active--
          return process.env.VIDEORC_SMOKE_BUILD_SLOT_HOLDER
        },
        { env: slotEnv }
      )
    )
    // withBuildSlot calls fn synchronously on Windows, so every build is already inside.
    assert.equal(peak, 3)
    releaseAll()
    for (const holder of await Promise.all(builds)) assert.notEqual(holder, String(process.pid))
  }
)
test('memory parsers and thresholds (swap alone does not block)', () => {
  assert.equal(parseDarwinMemory('1\n', '51', 'total = 8G used = 6.8G free = 1.2G').busy, false)
  assert.equal(parseDarwinMemory('2', '20', '').pressure, 'warning')
  assert.equal(parseDarwinMemory('4', '5', '').pressure, 'critical')
  assert.equal(parseLinuxMemory('MemTotal: 1000 kB\nMemAvailable: 99 kB').busy, true)
  assert.equal(parseAvailableMemory(10, 100).busy, false)
  assert.equal(parseAvailableMemory(9, 100).busy, true)
})
test('memory waits, times out clearly, and CI only logs', async () => {
  const busy = () => ({ busy: true, pressure: 'critical', freePercent: 3, swap: '6G of 8G' })
  const lines = []
  await waitForHostMemory({
    env: { CI: 'true', VIDEORC_SMOKE_MEMORY_WAIT_MS: '0' },
    read: busy,
    log: (line) => lines.push(line)
  })
  assert.match(lines[0], /Host busy: memory pressure critical/)
  await assert.rejects(
    waitForHostMemory({ env: { VIDEORC_SMOKE_MEMORY_WAIT_MS: '0' }, read: busy, log: () => {} }),
    /free 3%, swap 6G of 8G/
  )
  let calls = 0
  await waitForHostMemory({
    env: {},
    pollMs: 1,
    log: () => {},
    read: () => (++calls === 1 ? busy() : { busy: false })
  })
  assert.equal(calls, 2)
})
const FFMPEG = '/Applications/Videorc.app/Contents/Resources/ffmpeg/bin/ffmpeg'
test('a live stream is Videorc ffmpeg pushing FLV to a real ingest, never a loopback smoke sink', () => {
  const ps = [
    // The 2026-11-04 shape: recording MKV plus fifo-wrapped FLV legs to YouTube and Twitch.
    ` 4242 ${FFMPEG} -f mpegts -i /tmp/rec.ts -map 0:v -c:v copy /Users/me/Movies/Videorc/Recordings/a.mkv -f fifo -fifo_format flv -queue_size 512 rtmp://a.rtmp.youtube.com/live2/key -f fifo -fifo_format flv rtmps://ingest.global-contribute.live-video.net/app/key`,
    // Linux tee slave.
    ` 4343 /usr/bin/ffmpeg -i - -f tee [f=matroska]/tmp/a.mkv|[f=flv:onfail=ignore]rtmp://live.twitch.tv/app/key`,
    // A smoke streaming to its own local sink, and the sink itself.
    ` 5000 ${FFMPEG} -f mpegts -i /tmp/x.ts -f fifo -fifo_format flv rtmp://127.0.0.1:19501/live/test`,
    ` 5001 ffmpeg -listen 1 -i rtmp://127.0.0.1:19501/live/test -c copy /tmp/recv.flv`,
    ` 5002 ${FFMPEG} -f flv rtmp://localhost/live/a -f flv rtmp://[::1]:1935/live/b`,
    // A record-only session, an app named after a stream, and junk.
    ` 6000 ${FFMPEG} -f mpegts -i /tmp/rec.ts -c copy /tmp/b.mkv`,
    ` 6001 /Applications/Notes.app/Contents/MacOS/Notes rtmp://a.rtmp.youtube.com/live2 flv`,
    // An agent shell whose script quotes a live command line is not a stream.
    ` 6002 /bin/zsh -c eval 'node -e "${FFMPEG} -f fifo -fifo_format flv rtmp://a.rtmp.youtube.com/live2/k"'`,
    'not a ps line'
  ].join('\n')
  assert.deepEqual(liveStreamPids(ps), [4242, 4343])
  assert.deepEqual(liveStreamPids(''), [])
})
test('heavy work waits while live, says why once per notice window, and has an off switch', async () => {
  const lines = []
  let reads = 0
  await waitWhileVideorcLive({
    env: {},
    platform: 'darwin',
    pollMs: 1,
    noticeMs: 60000,
    log: (line) => lines.push(line),
    read: () => (++reads < 4 ? [4242] : [])
  })
  assert.equal(reads, 4)
  assert.equal(lines.length, 1)
  assert.match(lines[0], /Videorc is live on this machine \(pid 4242\)/)
  assert.match(lines[0], /VIDEORC_BUILD_WHILE_LIVE=1/)
  const never = () => {
    throw new Error('must not scan')
  }
  for (const [env, platform] of [
    [{ VIDEORC_BUILD_WHILE_LIVE: '1' }, 'darwin'],
    [{ CI: 'true' }, 'darwin'],
    [{}, 'win32']
  ]) {
    await waitWhileVideorcLive({ env, platform, read: never })
  }
  // A scan that fails never holds work back.
  await waitWhileVideorcLive({ env: {}, platform: 'darwin', read: never })
})
// 2026-11-19: a cloud talk show has no local ffmpeg push, so the installed app's on-air
// marker is what makes heavy work wait through one.
test('the installed app on-air marker counts while its pid lives', async () => {
  const { mkdtempSync, writeFileSync, rmSync } = await import('node:fs')
  const { tmpdir } = await import('node:os')
  const { join } = await import('node:path')

  assert.equal(
    installedAppOnAirMarkerPath({ env: {}, platform: 'darwin', home: '/Users/me' }),
    '/Users/me/Library/Application Support/Videorc/on-air.json'
  )
  // Smoke apps run on isolated profiles; only the installed app's folder is read.
  assert.equal(installedAppOnAirMarkerPath({ env: {}, platform: 'linux', home: '/h' }), null)
  assert.equal(
    installedAppOnAirMarkerPath({
      env: { VIDEORC_ON_AIR_MARKER: '/x/on-air.json' },
      platform: 'linux'
    }),
    '/x/on-air.json'
  )

  const alive = (pid) => pid === 4242
  assert.equal(onAirMarkerPid('{"v":1,"onAir":true,"pid":4242}', alive), 4242)
  // A crashed app's marker, an off-air marker and junk hold nothing back.
  assert.equal(onAirMarkerPid('{"v":1,"onAir":true,"pid":5151}', alive), null)
  assert.equal(onAirMarkerPid('{"v":1,"onAir":false,"pid":4242}', alive), null)
  assert.equal(onAirMarkerPid('{"v":1,"onAir":true}', alive), null)
  assert.equal(onAirMarkerPid('not json', alive), null)

  const dir = mkdtempSync(join(tmpdir(), 'videorc-on-air-'))
  const marker = join(dir, 'on-air.json')
  try {
    const env = { VIDEORC_ON_AIR_MARKER: marker }
    assert.deepEqual(readOnAirMarkerPids({ env }), [])
    writeFileSync(marker, JSON.stringify({ v: 1, onAir: true, pid: process.pid }))
    assert.deepEqual(readOnAirMarkerPids({ env }), [process.pid])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
test('zero knobs disable each feature', async () => {
  await (
    await acquireHostSmokeLock({
      env: { VIDEORC_SMOKE_HOST_LOCK: '0', VIDEORC_SMOKE_LOCK_PORT: 'invalid' }
    })
  ).release()
  assert.equal(
    await withBuildSlot(() => 42, {
      env: { VIDEORC_SMOKE_BUILD_SLOTS: '0', VIDEORC_SMOKE_LOCK_PORT: 'invalid' }
    }),
    42
  )
  await waitForHostMemory({
    env: { VIDEORC_SMOKE_MEMORY_CHECK: '0' },
    read: () => {
      throw new Error('must not read')
    }
  })
})
test('launch preparation orders prebuild, release, app-run lock, host lock, memory for every launch kind', async () => {
  for (const dev of [true, false]) {
    const order = []
    await prepareSmokeLaunch({
      dev,
      env: {},
      buildSlot: async (fn) => {
        order.push('slot')
        await fn()
        order.push('release')
      },
      prebuild: () => order.push('build'),
      appRunLock: () => order.push('run-lock'),
      hostLock: () => order.push('lock'),
      memory: () => order.push('memory'),
      live: () => order.push('live')
    })
    assert.deepEqual(
      order,
      dev
        ? ['live', 'slot', 'build', 'release', 'run-lock', 'lock', 'memory']
        : ['live', 'run-lock', 'lock', 'memory']
    )
  }
})

test('a launch never prebuilds while its process holds the smoke locks: the second launch skips the build', async () => {
  // A script that launches twice keeps the host lock from the first launch (it lasts for the process). Its second
  // prebuild would queue for a build slot while holding that lock and the app-run lock, blocking every other smoke.
  const events = []
  const held = { run: false, host: false }
  const builtKeys = new Set()
  const launch = (extra = {}) =>
    prepareSmokeLaunch({
      dev: true,
      env: {},
      onLine: (line) => events.push(`line: ${line}`),
      builtKeys,
      holdsLocks: () => held.run || held.host,
      live: () => {},
      memory: () => {},
      appRunLock: () => {
        held.run = true
      },
      hostLock: () => {
        held.host = true
      },
      buildSlot: async (fn) => {
        events.push(`slot (run lock held: ${held.run}, host lock held: ${held.host})`)
        await fn()
      },
      prebuild: () => events.push('build'),
      ...extra
    })
  await launch()
  assert.deepEqual(events, ['slot (run lock held: false, host lock held: false)', 'build'])
  assert.deepEqual(held, { run: true, host: true }, 'both locks are held after the first launch')
  events.length = 0
  await launch()
  assert.equal(
    events.some((event) => event.startsWith('slot') || event === 'build'),
    false,
    'the second launch never enters the build-slot queue while it holds the locks'
  )
  assert.match(events[0], /^line: \[smoke:prebuild\] skipped: this process already built/)
})

test('a launch that holds no smoke lock prepares as before, even for a backend this process built', async () => {
  const builtKeys = new Set()
  let builds = 0
  const launch = () =>
    prepareSmokeLaunch({
      dev: true,
      env: {},
      builtKeys,
      holdsLocks: () => false,
      live: () => {},
      memory: () => {},
      appRunLock: () => {},
      hostLock: () => {},
      buildSlot: async (fn) => fn(),
      prebuild: () => {
        builds++
      }
    })
  await launch()
  await launch()
  assert.equal(builds, 2)
})

test('a failed prebuild is not remembered: the next launch builds again, still before any lock', async () => {
  const builtKeys = new Set()
  const events = []
  const base = {
    dev: true,
    env: {},
    builtKeys,
    live: () => {},
    memory: () => {},
    appRunLock: () => events.push('run-lock'),
    hostLock: () => events.push('host-lock'),
    buildSlot: async (fn) => fn()
  }
  await assert.rejects(
    prepareSmokeLaunch({
      ...base,
      prebuild: () => {
        events.push('build-fails')
        throw new Error('backend build failed')
      }
    }),
    /backend build failed/
  )
  assert.deepEqual(events, ['build-fails'], 'no lock was taken for a launch whose build failed')
  assert.equal(builtKeys.size, 0)
  await prepareSmokeLaunch({ ...base, prebuild: () => events.push('build') })
  assert.deepEqual(events, ['build-fails', 'build', 'run-lock', 'host-lock'])
  assert.equal(builtKeys.size, 1)
})

portTest('port zero cannot accidentally disable mutual exclusion', async () => {
  await assert.rejects(acquirePortLock({ port: 0 }), /Invalid VIDEORC_SMOKE_LOCK_PORT/)
})

function sentinelDir(requests) {
  const dir = mkdtempSync(join(tmpdir(), 'sentinel-requests-'))
  for (const [id, request] of Object.entries(requests)) {
    writeFileSync(join(dir, `${id}-result.json`), JSON.stringify({ id, ...request }))
  }
  return dir
}

test('a live waiting sentinel request holds the build slot; dead, admitted and missing do not', async () => {
  const dir = sentinelDir({
    waiting: { pid: process.pid, status: 'waiting-for-exclusive-admission' },
    stale: { pid: 2147483646, status: 'waiting-for-exclusive-admission' },
    admitted: { pid: process.pid, status: 'running' }
  })
  try {
    assert.deepEqual(readSentinelWaiters({ dir }), [{ id: 'waiting', pid: process.pid }])
    assert.deepEqual(
      readSentinelWaiters({ dir, isLive: () => false }),
      [],
      'a dead pid is a stale file, not a waiter'
    )
    assert.deepEqual(readSentinelWaiters({ dir: join(dir, 'missing') }), [])
    const logs = []
    let polls = 0
    await waitForSentinelAdmission({
      log: (line) => logs.push(line),
      platform: 'darwin',
      env: {},
      pollMs: 1,
      maxMs: 60000,
      read: () => (++polls < 4 ? readSentinelWaiters({ dir }) : [])
    })
    assert.equal(polls, 4, 'waits while the request waits, returns when it is admitted')
    assert.equal(logs.length, 1, 'one line says why')
    assert.match(logs[0], /waiting/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the sentinel wait is capped, skipped by env and CI, and never throws on a failed read', async () => {
  const waiter = [{ id: 'w', pid: 1 }]
  const logs = []
  const started = Date.now()
  await waitForSentinelAdmission({
    log: (line) => logs.push(line),
    platform: 'darwin',
    env: {},
    pollMs: 5,
    maxMs: 40,
    read: () => waiter
  })
  assert.ok(Date.now() - started >= 40)
  assert.match(logs.at(-1), /starting anyway/)
  const never = () => assert.fail('read must not run')
  await waitForSentinelAdmission({ platform: 'darwin', env: { CI: 'true' }, read: never })
  await waitForSentinelAdmission({
    platform: 'darwin',
    env: { VIDEORC_SENTINEL_YIELD: '0' },
    read: never
  })
  await waitForSentinelAdmission({ platform: 'win32', env: {}, read: never })
  await waitForSentinelAdmission({
    platform: 'darwin',
    env: {},
    read: () => {
      throw new Error('boom')
    }
  })
})

// `ps -o lstart` prints a process start in the host's LOCAL time ("Sun Nov 29 04:00:03 2026"), and the
// production check reads it back with Date.parse, which also reads that shape as local time. Build the strings
// from instants so no test depends on the timezone of the machine that runs it.
const lstartAt = (ms) => {
  const d = new Date(ms)
  const day = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'][d.getDay()]
  const month = [
    'Jan',
    'Feb',
    'Mar',
    'Apr',
    'May',
    'Jun',
    'Jul',
    'Aug',
    'Sep',
    'Oct',
    'Nov',
    'Dec'
  ][d.getMonth()]
  const two = (n) => String(n).padStart(2, '0')
  return `${day} ${month} ${String(d.getDate()).padStart(2, ' ')} ${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())} ${d.getFullYear()}`
}

test('a zombie or a recycled pid is not a live sentinel waiter, and EPERM still is', () => {
  // These cases test the POSIX ps logic with an injected ps, so the platform is pinned: on Windows the real
  // default (win32) deliberately skips ps (see the next test).
  const posixAlive = (pid, request, options) =>
    sentinelPidAlive(pid, request, { platform: 'linux', ...options })
  const ps = (fields) => (_pid, field) => fields[field] ?? ''
  const live = () => true
  const savedAtMs = Date.parse('2026-11-29T03:25:35Z')
  const request = { time: new Date(savedAtMs).toISOString() }
  const before = lstartAt(savedAtMs - 25 * 60 * 1000) // started 25 min before the file was saved
  const after = lstartAt(savedAtMs + 2 * 60 * 60 * 1000) // started 2 h after it
  // A healthy process that started before the request file was saved.
  assert.equal(
    posixAlive(10, request, {
      isLive: live,
      run: ps({ stat: 'SN', lstart: before })
    }),
    true
  )
  // kill(pid, 0) succeeds for a zombie: the process was killed and not reaped.
  assert.equal(
    posixAlive(10, request, {
      isLive: live,
      run: ps({ stat: 'Z', lstart: before })
    }),
    false
  )
  assert.equal(posixAlive(10, request, { isLive: live, run: ps({ stat: 'Z+' }) }), false)
  // ps no longer knows it: gone between the two calls.
  assert.equal(posixAlive(10, request, { isLive: live, run: ps({}) }), false)
  // A pid given to a process that started after the request file's last save.
  assert.equal(
    posixAlive(10, request, { isLive: live, run: ps({ stat: 'S', lstart: after }) }),
    false
  )
  // No usable time on the request: the start-time check is skipped.
  assert.equal(posixAlive(10, {}, { isLive: live, run: ps({ stat: 'S', lstart: after }) }), true)
  // kill(pid, 0) says gone.
  assert.equal(posixAlive(10, request, { isLive: () => false, run: ps({ stat: 'S' }) }), false)
  // The folder read passes the request to the check, so a zombie's file does not hold the slot.
  const dir = sentinelDir({
    zombie: { pid: 10, status: 'waiting-for-exclusive-admission', time: request.time }
  })
  try {
    assert.deepEqual(
      readSentinelWaiters({
        dir,
        isLive: (pid, req) => posixAlive(pid, req, { isLive: live, run: ps({ stat: 'Z' }) })
      }),
      []
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('lane builds do not yield to a waiting nightly request, only to lane requests', () => {
  const dir = sentinelDir({
    'nightly-2026-11-29': { pid: process.pid, status: 'waiting-for-exclusive-admission' },
    'lane-run': { pid: process.pid, status: 'waiting-for-exclusive-admission' }
  })
  try {
    assert.deepEqual(readSentinelWaiters({ dir, isLive: () => true }), [
      { id: 'lane-run', pid: process.pid }
    ])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
  const only = sentinelDir({
    'nightly-2026-11-29': { pid: process.pid, status: 'waiting-for-exclusive-admission' }
  })
  try {
    assert.deepEqual(readSentinelWaiters({ dir: only, isLive: () => true }), [])
  } finally {
    rmSync(only, { recursive: true, force: true })
  }
})

test('without ps (Windows, a stripped PATH) a live pid stays a live sentinel waiter', () => {
  const live = () => true
  const request = { time: '2026-11-29T03:25:35+00:00' }
  // ps unavailable: the runner reports null, which keeps what kill(pid, 0) said.
  assert.equal(sentinelPidAlive(10, request, { isLive: live, run: () => null }), true)
  assert.equal(sentinelPidAlive(10, request, { isLive: () => false, run: () => null }), false)
  // win32 never asks ps at all.
  assert.equal(
    sentinelPidAlive(10, request, {
      isLive: live,
      platform: 'win32',
      run: () => assert.fail('ps must not run on Windows')
    }),
    true
  )
  // The real runner on this very process: with ps (POSIX) or without it (Windows, or an empty PATH here), a live
  // pid is never called dead.
  assert.equal(sentinelPidAlive(process.pid, {}, { isLive: live }), true)
  const path = process.env.PATH
  process.env.PATH = ''
  try {
    assert.equal(sentinelPidAlive(process.pid, {}, { isLive: live, platform: 'linux' }), true)
  } finally {
    process.env.PATH = path
  }
})

test('the slot queue keeps arrival order and lets only the oldest N live tickets try', () => {
  const dir = mkdtempSync(join(tmpdir(), 'slot-queue-'))
  try {
    // Written out of order on purpose: the order is by arrival time, then pid.
    const third = joinSlotQueue(dir, { pid: 30, now: 3000, nonce: 'c' })
    const first = joinSlotQueue(dir, { pid: 10, now: 1000, nonce: 'a' })
    const second = joinSlotQueue(dir, { pid: 20, now: 2000, nonce: 'b' })
    const tickets = liveSlotTickets(dir, { isAlive: () => true })
    assert.deepEqual(
      tickets.map((ticket) => ticket.pid),
      [10, 20, 30]
    )
    // One free slot: only the head may try. Two free: the oldest two. None known free still lets the head try.
    assert.deepEqual(
      [first, second, third].map((mine) => mayTryNow(tickets, mine, 1)),
      [true, false, false]
    )
    assert.deepEqual(
      [first, second, third].map((mine) => mayTryNow(tickets, mine, 2)),
      [true, true, false]
    )
    assert.equal(mayTryNow(tickets, first, 0), true)
    assert.equal(mayTryNow(tickets, second, 0), false)
    // A ticket that vanished never starves its waiter; leaving removes it and the next moves up.
    assert.equal(mayTryNow(tickets, { file: join(dir, 'gone.json') }, 1), true)
    leaveSlotQueue(first)
    const after = liveSlotTickets(dir, { isAlive: () => true })
    assert.deepEqual(
      after.map((ticket) => ticket.pid),
      [20, 30]
    )
    assert.equal(mayTryNow(after, second, 1), true)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('a dead or recycled ticket does not block the queue and is removed', () => {
  const dir = mkdtempSync(join(tmpdir(), 'slot-queue-'))
  try {
    const base = Date.parse('2026-11-29T10:00:00Z')
    const dead = joinSlotQueue(dir, { pid: 111, now: base + 1000, nonce: 'd' })
    const recycled = joinSlotQueue(dir, { pid: 222, now: base + 2000, nonce: 'r' })
    const waiter = joinSlotQueue(dir, { pid: 333, now: base + 3000, nonce: 'w' })
    writeFileSync(join(dir, 'garbage.json'), '{"pid": "nope"}')
    const posixAlive = (pid, ticket) =>
      sentinelPidAlive(pid, ticket, {
        platform: 'linux',
        isLive: (p) => p !== 111,
        // pid 222 is alive but started after its ticket was written: another process got the pid.
        run: (p, field) =>
          field === 'stat'
            ? 'S'
            : p === 222
              ? 'Sun Nov 29 23:59:00 2099'
              : 'Sun Nov 29 00:00:00 2026'
      })
    const tickets = liveSlotTickets(dir, { isAlive: posixAlive })
    assert.deepEqual(
      tickets.map((ticket) => ticket.pid),
      [333]
    )
    assert.equal(mayTryNow(tickets, waiter, 1), true, 'the live waiter is at the head now')
    // Dropped for good: the dead, recycled and malformed tickets are gone from the folder.
    assert.deepEqual(readdirSync(dir), [basename(waiter.file)])
    assert.equal(existsSync(dead.file) || existsSync(recycled.file), false)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('on Windows the queue falls back to kill(pid, 0) and keeps live tickets', () => {
  const dir = mkdtempSync(join(tmpdir(), 'slot-queue-'))
  try {
    joinSlotQueue(dir, { pid: 10, now: 1000, nonce: 'a' })
    joinSlotQueue(dir, { pid: 20, now: 2000, nonce: 'b' })
    const winAlive = (pid, ticket) =>
      sentinelPidAlive(pid, ticket, {
        platform: 'win32',
        isLive: (p) => p === 10,
        run: () => assert.fail('ps must not run on Windows')
      })
    assert.deepEqual(
      liveSlotTickets(dir, { isAlive: winAlive }).map((ticket) => ticket.pid),
      [10]
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

portTest('build slots go to waiters in arrival order, not to whoever polls first', async (t) => {
  const base = await freePort()
  const queueDir = mkdtempSync(join(tmpdir(), 'slot-queue-'))
  t.after(() => rmSync(queueDir, { recursive: true, force: true }))
  const env = {
    VIDEORC_SMOKE_BUILD_SLOTS: '1',
    VIDEORC_SMOKE_LOCK_PORT: String(base),
    VIDEORC_SLOT_QUEUE_DIR: queueDir,
    VIDEORC_SENTINEL_YIELD: '0',
    VIDEORC_BUILD_WHILE_LIVE: '1'
  }
  const code = (name) =>
    `await withBuildSlot(async () => { process.send({ got: ${JSON.stringify(name)}, at: Date.now() }); await new Promise((r) => setTimeout(r, 400)) }, { pollMs: ${name === 'c' ? 30 : 400}, log: () => {} }); process.exit(0)`
  // A holds the slot; B, C and D arrive 250 ms apart. C polls far more often than B and D: without a queue it
  // would win the slot the moment A lets go.
  const holder = child(
    `await withBuildSlot(async () => { process.send('held'); await new Promise((r) => setTimeout(r, 1500)) }, { log: () => {} }); process.exit(0)`,
    env
  )
  t.after(() => stop(holder))
  assert.equal(await message(holder), 'held')
  const got = []
  const waiters = []
  for (const name of ['b', 'c', 'd']) {
    const proc = child(code(name), env)
    waiters.push(proc)
    t.after(() => stop(proc))
    proc.on('message', (m) => m.got && got.push(m.got))
    await delay(250)
  }
  await Promise.all(waiters.map((proc) => once(proc, 'exit')))
  assert.deepEqual(got, ['b', 'c', 'd'])
})

test('the slot queue never leaves a half ticket, drops old unreadable residue and checks a ticket without a time', () => {
  const dir = mkdtempSync(join(tmpdir(), 'slot-queue-'))
  try {
    const ticket = joinSlotQueue(dir, {
      pid: 10,
      now: Date.parse('2026-11-29T10:00:00Z'),
      nonce: 'a'
    })
    // joinSlotQueue renames a whole file: no temp file is left in the folder.
    assert.deepEqual(readdirSync(dir), [basename(ticket.file)])
    // A fresh unreadable file waits (it may be mid-write elsewhere); an old one is residue and goes.
    writeFileSync(join(dir, 'torn.json'), '{"pid": 1,')
    const kept = liveSlotTickets(dir, { isAlive: () => true, statMtime: () => Date.now() })
    assert.equal(existsSync(join(dir, 'torn.json')), true)
    assert.deepEqual(
      kept.map((entry) => entry.pid),
      [10]
    )
    liveSlotTickets(dir, { isAlive: () => true, statMtime: () => Date.now() - 60000 })
    assert.equal(existsSync(join(dir, 'torn.json')), false)
    // A ticket file with no time still reaches the liveness check with one (so the recycled-pid rule runs).
    writeFileSync(join(dir, 'notime.json'), JSON.stringify({ pid: 12, at: 5000, nonce: 'n' }))
    const seen = []
    liveSlotTickets(dir, {
      isAlive: (pid, entry) => {
        seen.push([pid, entry.time])
        return true
      }
    })
    assert.deepEqual(
      seen.find(([pid]) => pid === 12),
      [12, new Date(5000).toISOString()]
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('a caller that holds cargo-serial.lock never yields to a waiting admission', async () => {
  const never = () => assert.fail('the sentinel must not be read')
  await waitForSentinelAdmission({
    platform: 'darwin',
    env: { VIDEORC_HOLDS_CARGO_SERIAL: '1' },
    read: never
  })
  // Without the marker the same waiter is read (and waits).
  let reads = 0
  await waitForSentinelAdmission({
    platform: 'darwin',
    env: {},
    pollMs: 1,
    read: () => (reads++ === 0 ? [{ id: 'x', pid: 1 }] : [])
  })
  assert.equal(reads, 2)
})

portTest('a runner holding cargo-serial and a waiting admission do not deadlock', async (t) => {
  // The deadlock: the runner holds cargo-serial.lock and runs cargo through with-build-slot; the slot yields to a
  // waiting admission; the admission waits for cargo-serial.lock. Simulated with a live waiting request.
  const requests = mkdtempSync(join(tmpdir(), 'sentinel-requests-'))
  const queue = mkdtempSync(join(tmpdir(), 'slot-queue-'))
  t.after(() => {
    rmSync(requests, { recursive: true, force: true })
    rmSync(queue, { recursive: true, force: true })
  })
  const waiter = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 30000)'], { stdio: 'ignore' })
  t.after(() => stop(waiter))
  writeFileSync(
    join(requests, 'lane-waiting-result.json'),
    JSON.stringify({
      id: 'lane-waiting',
      pid: waiter.pid,
      status: 'waiting-for-exclusive-admission',
      time: new Date(Date.now() + 1000).toISOString()
    })
  )
  const base = await freePort()
  const script = new URL('../with-build-slot.mjs', import.meta.url).pathname
  const env = {
    ...process.env,
    CI: '',
    VIDEORC_SENTINEL_YIELD: '',
    VIDEORC_HOLDS_CARGO_SERIAL: '',
    VIDEORC_BUILD_WHILE_LIVE: '1',
    VIDEORC_SENTINEL_REQUESTS_DIR: requests,
    VIDEORC_SMOKE_BUILD_SLOTS: '1',
    VIDEORC_SMOKE_LOCK_PORT: String(base),
    VIDEORC_SLOT_QUEUE_DIR: queue,
    VIDEORC_SMOKE_BUILD_SLOT_HOLDER: ''
  }
  const run = (extra) =>
    spawn(process.execPath, [script, process.execPath, '-e', '0'], {
      env: { ...env, ...extra },
      stdio: 'ignore'
    })
  // The runner's call (marker set): it goes straight through although the admission is waiting.
  const runner = run({ VIDEORC_HOLDS_CARGO_SERIAL: '1' })
  const [code] = await once(runner, 'exit')
  assert.equal(code, 0)
  // A lane's call (no marker) still yields to the waiting admission: it has not finished after 2.5 s.
  const lane = run({})
  t.after(() => stop(lane))
  const finished = await Promise.race([
    once(lane, 'exit').then(() => true),
    delay(2500).then(() => false)
  ])
  assert.equal(finished, false)
})
