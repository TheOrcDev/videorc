import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import {
  existsSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readdirSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { setTimeout as sleep } from 'node:timers/promises'

import { containerParts } from './stop-hang-recording.mjs'
import {
  createStopHangTrap,
  ffmpegChildren,
  filesAndPipesOf,
  holdersOf,
  parseLsof,
  pipesOf,
  stopHangTrapRefusal,
  unfinishedRecordings,
  withoutUser
} from './stop-hang-trap.mjs'

const SESSION = '2bdb9acd-e8d4-4406-9b5a-581101baa2db'
const hosted = (dir) => ({
  VIDEORC_STOP_HANG_DIR: dir,
  GITHUB_ACTIONS: 'true',
  RUNNER_ENVIRONMENT: 'github-hosted'
})
const mark = (phase) =>
  `[app] [backend:info] \u001b[2m2026-12-26T18:50:10.092455Z\u001b[0m  INFO videorc_backend::recording_timeline: recording timeline mark kind="stop" session="${SESSION}" phase="${phase}" at_ms=0 delta_ms=0`
const ENGINE = '[app] [backend:info] Backend generation 1 spawned as pid 47743.'

/** Header, a Segment and a Cluster whose sizes were never filled in. */
const UNFINISHED_MKV = [
  ...['1a45dfa3', '82', 'aaaa'],
  ...['18538067', '01ffffffffffffff'],
  ...['1549a966', '82', 'bbbb'],
  ...['1f43b675', '82', 'cccc'],
  ...['1f43b675', 'ff', 'dddd']
].join('')

/** What `lsof -F pcfatn` prints for FFmpeg (500) and the engine (47743). */
const lsofText = (recording) =>
  [
    'p500',
    'cffmpeg',
    ...['fcwd', 'a ', 'tDIR', 'n/'],
    ...['ftxt', 'a ', 'tREG', 'n/app/ffmpeg'],
    ...['f0', 'ar', 'tCHR', 'n/dev/null'],
    ...['f3', 'ar', 'tFIFO', 'D0x1', 'i42', 'n/tmp/session/video.ts'],
    ...['f4', 'au', 'tIPv4', 'n127.0.0.1:5000->10.0.0.1:1935'],
    ...['f5', 'aw', 'tREG', `n${recording}`],
    ...['f6', 'aw', 'tREG', 'n/tmp/session/ring/00001.ts'],
    'p47743',
    'cvideorc-backend',
    ...['f9', 'aw', 'tPIPE', 'n->0x1234'],
    ...['f10', 'au', 'tIPv4', 'n127.0.0.1:53127'],
    ...['f11', 'au', 'tREG', 'n/profile/videorc.sqlite'],
    'p777',
    'cother',
    ...['f7', 'aw', 'tFIFO', 'D0x1', 'i42', 'n'],
    ...['f8', 'aw', 'tFIFO', 'D0x1', 'i43', 'n/tmp/unrelated.fifo'],
    ''
  ].join('\n')

function fakeRun(recording, calls = []) {
  return async (command, args) => {
    calls.push([command, ...args])
    if (command === '/bin/ps')
      return {
        ok: true,
        code: 0,
        stdout: '  500 47743 /app/ffmpeg\n  501 1 /other/ffmpeg\n'
      }
    if (command === '/usr/bin/sudo') return { ok: false, code: 1, stdout: '' }
    if (command === '/usr/bin/sample')
      return {
        ok: true,
        code: 0,
        stdout: 'Path: /Users/somebody/app/ffmpeg\nThread_1 read (in libsystem)'
      }
    if (command === '/usr/sbin/lsof') return { ok: true, code: 0, stdout: lsofText(recording) }
    if (command === 'ffprobe') {
      const streams = [
        { index: 0, codec_type: 'video' },
        { index: 1, codec_type: 'audio' }
      ]
      const packets = [
        { stream_index: 0, pts_time: '0.0' },
        { stream_index: 0, pts_time: '3.9' },
        { stream_index: 1, pts_time: '3.5' }
      ]
      return { ok: true, code: 0, stdout: JSON.stringify({ streams, packets }), stderr: '' }
    }
    return { ok: true, code: 0, stdout: '', stderr: 'File ended prematurely\n' }
  }
}

test('the trap runs only on GitHub-hosted Macs, never with real devices', () => {
  const env = hosted('/evidence')
  assert.equal(stopHangTrapRefusal(env, 'darwin'), null)
  assert.match(stopHangTrapRefusal(env, 'linux'), /not a Mac/)
  assert.match(
    stopHangTrapRefusal({ ...env, RUNNER_ENVIRONMENT: 'self-hosted' }, 'darwin'),
    /hosted/
  )
  assert.match(stopHangTrapRefusal({ ...env, GITHUB_ACTIONS: '' }, 'darwin'), /hosted/)
  assert.match(
    stopHangTrapRefusal({ ...env, VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1' }, 'darwin'),
    /real camera/
  )
  assert.match(stopHangTrapRefusal({}, 'darwin'), /not set/)
  assert.equal(createStopHangTrap({ env: {}, platform: 'darwin' }), null)
})

test('only the FFmpeg processes of this engine are looked at', () => {
  const ps = ' 500 47743 /a b/ffmpeg\n 501 47743 /a/videorc-mcp\n 502 1 ffmpeg\n503 47743 ffmpeg\n'
  assert.deepEqual(ffmpegChildren(ps, 47743), [500, 503])
})

test('open files: pipes and files are kept, sockets never', () => {
  const rows = parseLsof(lsofText('/rec/a.mkv'))
  const ffmpeg = rows.filter((row) => row.pid === 500)
  assert.deepEqual(
    filesAndPipesOf(ffmpeg).map((row) => row.fd),
    ['0', '3', '5', '6']
  )
  assert.deepEqual(
    pipesOf(rows).map((row) => [row.command, row.fd, row.access]),
    [
      ['ffmpeg', '3', 'r'],
      ['videorc-backend', '9', 'w'],
      ['other', '7', 'w'],
      ['other', '8', 'w']
    ]
  )
  // The same pipe, known by its inode or its name; never an unrelated one.
  assert.deepEqual(
    holdersOf(pipesOf(ffmpeg), rows).map((row) => [row.command, row.fd]),
    [
      ['ffmpeg', '3'],
      ['other', '7']
    ]
  )
  assert.equal(holdersOf([{ name: '/a' }], [{ type: 'FIFO', name: '/a' }]).length, 1)
  assert.equal(holdersOf([{ name: '' }], [{ type: 'FIFO', name: '' }]).length, 0)
  assert.deepEqual(unfinishedRecordings(ffmpeg), ['/rec/a.mkv'])
})

test('user names and home folders are replaced', () => {
  assert.equal(
    withoutUser('/Users/jo.smith/a /home/jo/b jo joy "/Users/jo"', 'jo'),
    '/Users/user/a /home/user/b user joy "/Users/user"'
  )
  assert.equal(withoutUser('/users/Jo/a JO', 'jo'), '/users/user/a user')
  assert.equal(withoutUser('/Users/jo/a b', ''), '/Users/user/a b')
})

test('an MP4 without its index, cut inside its media, is told apart', () => {
  const path = join(mkdtempSync(join(tmpdir(), 'videorc-stop-hang-')), 'a.mp4')
  const part = (size, name, body) => {
    const bytes = Buffer.alloc(8 + body)
    bytes.writeUInt32BE(size, 0)
    bytes.write(name, 4, 'latin1')
    return bytes
  }
  writeFileSync(path, Buffer.concat([part(12, 'ftyp', 4), part(100, 'mdat', 20)]))
  const { kind, parts, hasIndex } = containerParts(path)
  assert.deepEqual([kind, hasIndex], ['mp4', false])
  assert.deepEqual(parts, [
    { name: 'ftyp', at: 0, bytes: 12 },
    { name: 'mdat', at: 12, bytes: 28, missing: 72 }
  ])
})

test('a damaged header never keeps the trap busy', () => {
  const path = join(mkdtempSync(join(tmpdir(), 'videorc-stop-hang-')), 'a.mp4')
  const header = (size, long) => {
    const bytes = Buffer.alloc(40)
    bytes.writeUInt32BE(size, 0)
    bytes.write('mdat', 4, 'latin1')
    bytes.writeBigUInt64BE(long, 8)
    return bytes
  }
  // A 64-bit size not filled in yet, one too small, and a short size too small.
  for (const bytes of [header(1, 0n), header(1, 15n), header(5, 0n)]) {
    writeFileSync(path, bytes)
    const { parts, complete } = containerParts(path)
    assert.deepEqual([parts, complete], [[{ name: 'unreadable', at: 0, bytes: 40 }], false])
  }
  writeFileSync(path, header(1, 40n))
  assert.deepEqual(containerParts(path).parts, [{ name: 'mdat', at: 0, bytes: 40 }])
})

test('a Stop that ends in time leaves nothing', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-stop-hang-'))
  const calls = []
  const options = {
    env: hosted(dir),
    platform: 'darwin',
    afterMs: 30,
    run: fakeRun('', calls)
  }
  const trap = createStopHangTrap(options)
  for (const line of [ENGINE, mark('stopping-published'), mark('ffmpeg-exit')]) trap.onLine(line)
  await sleep(60)
  await trap.dispose()
  assert.deepEqual(calls, [])
  assert.deepEqual(readdirSync(dir), [])
})

test('a hung Stop is saved: threads, pipes, who holds them, the recording', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-stop-hang-'))
  const recording = join(dir, 'take.mkv')
  writeFileSync(recording, Buffer.from(UNFINISHED_MKV, 'hex'))
  const evidence = join(dir, 'evidence')
  const calls = []
  const trap = createStopHangTrap({
    env: hosted(evidence),
    platform: 'darwin',
    afterMs: 10,
    run: fakeRun(recording, calls)
  })
  trap.onLine(ENGINE)
  trap.onLine('[app] [smoke] backend-ready {"port":53127,"token":"not-for-anyone","pid":47743}')
  trap.onLine(mark('stopping-published'))
  await sleep(40)
  await trap.dispose()

  const saved = join(evidence, `stop-${SESSION}`)
  assert.deepEqual(readdirSync(saved).sort(), [
    'facts.json',
    'ffmpeg-500-sample.txt',
    'open-files.json'
  ])
  const open = JSON.parse(readFileSync(join(saved, 'open-files.json'), 'utf8'))
  assert.deepEqual(
    open.whoHoldsFfmpegsNamedPipes.map((row) => [row.pid, row.access]),
    [
      [500, 'r'],
      [777, 'w']
    ]
  )
  const facts = JSON.parse(readFileSync(join(saved, 'facts.json'), 'utf8'))
  assert.deepEqual(
    facts.ffmpeg.map(({ pid, sampled, code }) => [pid, sampled, code]),
    [[500, true, 0]]
  )
  const [take] = facts.recordings
  assert.deepEqual(
    take.container.parts.map(({ name, bytes, open }) => [name, bytes, open]),
    [
      ['EBML header', 7, undefined],
      ['Info', 7, undefined],
      ['Cluster', 7, undefined],
      ['Cluster', 7, true]
    ]
  )
  assert.equal(take.container.segmentSizeFilledIn, false)
  assert.equal(take.container.hasIndex, false)
  assert.equal(take.container.complete, false)
  assert.deepEqual(take.tracks, [
    { track: 0, kind: 'video', packets: 2, lastSeconds: 3.9 },
    { track: 1, kind: 'audio', packets: 1, lastSeconds: 3.5 }
  ])
  assert.equal(take.ffmpegReadsToTheEnd, false)
  assert.ok(!calls.flat().includes('-mayDie'), 'too slow on a fresh Mac')
  // Public evidence: no app log, no address, no command line was asked for.
  const everything = readdirSync(saved)
    .map((name) => readFileSync(join(saved, name), 'utf8'))
    .join('\n')
  assert.doesNotMatch(
    everything,
    /not-for-anyone|somebody|127\.0\.0\.1|10\.0\.0\.1|sqlite|unrelated/
  )
  assert.ok(
    calls.every(([command, ...args]) => command !== '/bin/ps' || args[1] === 'pid=,ppid=,comm=')
  )
})

test('a sample that fails early is reported once, never as an unhandled error', async () => {
  const unhandled = []
  const note = (error) => unhandled.push(error)
  process.on('unhandledRejection', note)
  const lines = []
  const answer = fakeRun('/not/there.mkv')
  const trap = createStopHangTrap({
    env: hosted(mkdtempSync(join(tmpdir(), 'videorc-stop-hang-'))),
    platform: 'darwin',
    afterMs: 5,
    log: (line) => lines.push(line),
    run: async (command, args) => {
      if (command === '/usr/bin/sudo') throw new Error('no sample')
      if (command === '/usr/sbin/lsof') await sleep(30)
      return answer(command, args)
    }
  })
  trap.onLine(ENGINE)
  trap.onLine(mark('stopping-published'))
  await sleep(80)
  await trap.dispose()
  process.off('unhandledRejection', note)
  assert.deepEqual(unhandled, [])
  assert.match(lines.at(-1), /could not save the hung Stop: no sample/)
})

test('a trap that fails says so and changes nothing else', async () => {
  const lines = []
  const trap = createStopHangTrap({
    env: hosted(join(tmpdir(), 'videorc-stop-hang-none')),
    platform: 'darwin',
    afterMs: 5,
    log: (line) => {
      lines.push(line)
      throw new Error('the output is closed')
    },
    run: async () => {
      throw new Error('no such tool')
    }
  })
  trap.onLine(ENGINE)
  trap.onLine(mark('stopping-published'))
  await sleep(30)
  await trap.dispose()
  assert.match(lines.join(), /could not save the hung Stop: no such tool/)
})

const realFfmpeg = [
  process.env.VIDEORC_SMOKE_FFMPEG_PATH,
  process.env.VIDEORC_BUNDLED_FFMPEG_PATH,
  '/opt/homebrew/bin/ffmpeg',
  '/opt/homebrew/opt/ffmpeg@8/bin/ffmpeg'
].find((candidate) => candidate && existsSync(candidate))
if (process.platform === 'darwin' && process.env.VIDEORC_REQUIRE_FFMPEG === '1' && !realFfmpeg) {
  throw new Error('VIDEORC_REQUIRE_FFMPEG is set on macOS, but no real FFmpeg binary was found')
}

test(
  'on a Mac: a real FFmpeg waiting on a pipe nobody closes is caught in read()',
  { skip: process.platform !== 'darwin' || !realFfmpeg, timeout: 60_000 },
  async () => {
    const dir = mkdtempSync(join(tmpdir(), 'videorc-stop-hang-'))
    const fifo = join(dir, 'audio.f32le')
    const evidence = join(dir, 'evidence')
    execFileSync('/usr/bin/mkfifo', [fifo])
    const input = ['-f', 'f32le', '-ar', '48000', '-ac', '2', '-i', fifo]
    const child = spawn(realFfmpeg, ['-v', 'error', ...input, join(dir, 'take.mkv')], {
      stdio: 'ignore'
    })
    // Read-write, so the open does not wait; this end stays open: the hang.
    const held = openSync(fifo, 'r+')
    try {
      writeFileSync(held, Buffer.alloc(48_000 * 8))
      const trap = createStopHangTrap({
        env: { ...process.env, ...hosted(evidence) },
        afterMs: 500
      })
      trap.onLine(`Backend generation 1 spawned as pid ${process.pid}.`)
      trap.onLine(mark('stopping-published'))
      // The engine kills FFmpeg 4.5 s after the trap began.
      setTimeout(() => child.kill('SIGKILL'), 5_000).unref()
      await sleep(900)
      await trap.dispose()
      const saved = join(evidence, `stop-${SESSION}`)
      const sample = readFileSync(join(saved, `ffmpeg-${child.pid}-sample.txt`), 'utf8')
      assert.match(sample, /\bread {2}\(in libsystem_kernel/)
      const open = JSON.parse(readFileSync(join(saved, 'open-files.json'), 'utf8'))
      assert.ok(
        open.whoHoldsFfmpegsNamedPipes.some((row) => row.pid === process.pid),
        JSON.stringify(open, null, 2)
      )
      const facts = JSON.parse(readFileSync(join(saved, 'facts.json'), 'utf8'))
      const { began, recordingCopied } = facts.afterStopMs
      assert.ok(recordingCopied - began < 4_500, JSON.stringify(facts.afterStopMs))
      assert.ok(facts.ffmpeg[0].doneMs - began < 4_500, JSON.stringify(facts))
      console.log(JSON.stringify({ ...facts.afterStopMs, sampleDoneMs: facts.ffmpeg[0].doneMs }))
      assert.equal(facts.recordings.length, 1)
    } finally {
      child.kill('SIGKILL')
    }
  }
)
