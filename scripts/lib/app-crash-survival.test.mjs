import assert from 'node:assert/strict'
import { createServer, connect } from 'node:net'
import { describe, it } from 'node:test'

import {
  CRASH_SURVIVAL_GAPS,
  crashSurvivalGaps,
  formatCrashSurvivalGaps,
  largestByteGap,
  startByteTimelineTap,
  studioBackendPid,
  studioShowsSession,
  CRASH_SMOKE_PLATFORMS,
  hardKillName,
  loadGateApplies
} from './app-crash-survival.mjs'

const SESSION = 'session-1'
const RUNNING = {
  connection: { state: 'connected', pid: 4242 },
  phase: 'live',
  status: { state: 'recording', sessionId: SESSION }
}
/** What today's relaunch shows: its own Clips ring on a new backend. */
const OWN_RING = {
  connection: { state: 'connected', pid: 5151 },
  phase: 'recording',
  status: { state: 'recording', sessionId: 'ring-2', replayOnly: true }
}

/** A run that survived: the shape S4.M1 asks for. */
function survived(overrides = {}) {
  return {
    session: { id: SESSION },
    beforeCrash: { studioState: RUNNING },
    backend: { pid: 4242, aliveAfterMs: 20_000, exitedAtMs: null, watchMs: 20_000 },
    stream: { gapMs: 400, budgetMs: 3000, resumed: true },
    relaunch: { studioState: RUNNING },
    stop: { route: 'app', sessionId: SESSION, error: null },
    take: { path: '/takes/take.mp4', pass: true, failures: [] },
    ...overrides
  }
}

describe('the GPUI app crash survival verdict (S4.M1)', () => {
  it('passes a run where the session outlived the app and the relaunch adopted it', () => {
    assert.deepEqual(crashSurvivalGaps(survived()), [])
  })

  it('names today’s gap: the backend exits with the app, and everything after it follows', () => {
    const gaps = crashSurvivalGaps(
      survived({
        backend: { pid: 4242, aliveAfterMs: 5_100, exitedAtMs: 123, watchMs: 20_000 },
        stream: { gapMs: 0, budgetMs: 3000, resumed: false },
        relaunch: { studioState: OWN_RING },
        stop: { route: 'none', error: null },
        take: { path: '/takes/take.mkv', pass: false, failures: ['moov atom not found'] }
      })
    )
    assert.deepEqual(
      gaps.map((gap) => gap.name),
      [
        'backend-exited-with-the-app',
        'stream-gap-over-budget',
        'relaunch-did-not-adopt-the-backend',
        'relaunch-does-not-show-the-session',
        'stop-not-through-the-app',
        'take-not-playable'
      ]
    )
    assert.match(gaps[0].detail, /backend 4242 exited 5100 ms after the app was killed/)
    assert.match(formatCrashSurvivalGaps(gaps), /^GAP backend-exited-with-the-app: /)
  })

  it('fails a stream gap over its budget, and passes one inside it', () => {
    const over = crashSurvivalGaps(
      survived({ stream: { gapMs: 3001, budgetMs: 3000, resumed: true } })
    )
    assert.deepEqual(
      over.map((gap) => gap.name),
      ['stream-gap-over-budget']
    )
    assert.deepEqual(
      crashSurvivalGaps(survived({ stream: { gapMs: 3000, budgetMs: 3000, resumed: true } })),
      []
    )
  })

  it('fails a relaunch that came up on a second backend while the first one lives', () => {
    const gaps = crashSurvivalGaps(
      survived({
        relaunch: { studioState: { ...RUNNING, connection: { state: 'connected', pid: 9 } } }
      })
    )
    assert.deepEqual(
      gaps.map((gap) => gap.name),
      ['relaunch-did-not-adopt-the-backend']
    )
  })

  it('fails a relaunch that never came up, and a Stop the app could not do', () => {
    const gaps = crashSurvivalGaps(
      survived({
        relaunch: { error: 'backend-ready not seen in 120000 ms' },
        stop: { route: 'none', sessionId: null, error: 'Not recording.' }
      })
    )
    assert.deepEqual(
      gaps.map((gap) => gap.name),
      // No Stop through the app: the playable file is not the Stop's take.
      ['relaunch-did-not-adopt-the-backend', 'stop-not-through-the-app', 'take-not-playable']
    )
    assert.match(gaps[1].detail, /Not recording/)
  })

  it('never counts the relaunched app’s own Clips ring as the session, nor its Stop (the 11-29 run)', () => {
    const gaps = crashSurvivalGaps(
      survived({
        backend: { pid: 4242, aliveAfterMs: 761, exitedAtMs: 761, watchMs: 15_000 },
        stream: { gapMs: 8_390, budgetMs: 2_000, resumed: false },
        relaunch: { studioState: OWN_RING },
        // The app's Stop "worked": it ended its own ring.
        stop: { route: 'app', sessionId: 'ring-2', error: null },
        // The dying backend finalized the cut take: playable, but no Stop made it.
        take: { path: '/takes/take.mp4', pass: true, failures: [] }
      })
    )
    assert.deepEqual(
      gaps.map((gap) => gap.name),
      [
        'backend-exited-with-the-app',
        'stream-gap-over-budget',
        'relaunch-did-not-adopt-the-backend',
        'relaunch-does-not-show-the-session',
        'stop-not-through-the-app',
        'take-not-playable'
      ]
    )
    assert.match(gaps[3].detail, /its own Clips replay ring \(session ring-2\)/)
    assert.match(gaps[4].detail, /ended session ring-2, not session-1/)
    assert.match(gaps[5].detail, /is playable, but no Stop through the app finalized it/)
  })

  it('names a run where the app never showed the session it is about to lose', () => {
    const gaps = crashSurvivalGaps(survived({ beforeCrash: { studioState: { phase: 'idle' } } }))
    assert.deepEqual(
      gaps.map((gap) => gap.name),
      ['app-did-not-show-the-session']
    )
  })

  it('lists every gap name it can produce, in causal order', () => {
    assert.equal(new Set(CRASH_SURVIVAL_GAPS).size, CRASH_SURVIVAL_GAPS.length)
    const everything = crashSurvivalGaps({})
    for (const gap of everything) assert.ok(CRASH_SURVIVAL_GAPS.includes(gap.name), gap.name)
    const order = everything.map((gap) => CRASH_SURVIVAL_GAPS.indexOf(gap.name))
    assert.deepEqual(
      order,
      [...order].sort((left, right) => left - right)
    )
  })
})

describe('studio-state readings', () => {
  it('reads a running session from the phase or the backend status', () => {
    assert.equal(studioShowsSession(RUNNING), true)
    assert.equal(studioShowsSession(RUNNING, SESSION), true)
    assert.equal(studioShowsSession(RUNNING, 'another'), false)
    assert.equal(studioShowsSession(OWN_RING), false, 'the Clips ring is never the session')
    assert.equal(studioShowsSession({ phase: 'idle', status: { state: 'streaming' } }), true)
    assert.equal(studioShowsSession({ phase: 'idle', status: { state: 'idle' } }), false)
    assert.equal(studioShowsSession(null), false)
  })

  it('reads the connected backend PID only from a connected state', () => {
    assert.equal(studioBackendPid(RUNNING), 4242)
    assert.equal(studioBackendPid({ connection: { state: 'waiting' } }), null)
    assert.equal(studioBackendPid({ connection: { state: 'connected', pid: 1 } }), null)
  })
})

describe('the receiver gap', () => {
  it('measures the largest silence, including before the first and after the last byte', () => {
    const arrivals = [100, 200, 2_700, 2_800].map((atMs) => ({ atMs }))
    assert.deepEqual(largestByteGap(arrivals, { fromMs: 0, untilMs: 3_000 }), {
      gapMs: 2_500,
      startMs: 200,
      endMs: 2_700
    })
    assert.equal(largestByteGap([], { fromMs: 0, untilMs: 4_000 }).gapMs, 4_000)
    assert.equal(largestByteGap(arrivals, { fromMs: 2_800, untilMs: 9_000 }).gapMs, 6_200)
  })

  it('ignores arrivals outside the window and refuses a reversed one', () => {
    const arrivals = [-50, 10, 20, 5_000].map((atMs) => ({ atMs }))
    assert.equal(largestByteGap(arrivals, { fromMs: 0, untilMs: 30 }).gapMs, 10)
    assert.throws(() => largestByteGap(arrivals, { fromMs: 10, untilMs: 0 }))
  })

  it('timestamps each chunk the publisher sends through the tap and forwards it', async () => {
    const received = []
    const receiver = createServer((socket) => socket.on('data', (chunk) => received.push(chunk)))
    await new Promise((done) => receiver.listen(0, '127.0.0.1', done))
    let clock = 1_000
    const fixed = await startByteTimelineTap({
      listenPort: 0,
      targetPort: receiver.address().port,
      now: () => clock
    })
    try {
      const publisher = connect({ host: '127.0.0.1', port: fixed.port })
      await new Promise((done) => publisher.once('connect', done))
      publisher.write('abc')
      await waitFor(() => fixed.arrivals.length === 1)
      clock = 2_500
      publisher.write('defg')
      await waitFor(() => fixed.arrivals.length === 2 && Buffer.concat(received).length === 7)
      publisher.destroy()
      await waitFor(() => fixed.connections[0]?.closedAtMs != null)
      assert.deepEqual(
        fixed.arrivals.map(({ atMs, bytes }) => [atMs, bytes]),
        [
          [1_000, 3],
          [2_500, 4]
        ]
      )
      assert.equal(Buffer.concat(received).toString(), 'abcdefg')
      assert.equal(fixed.connections[0].openedAtMs, 1_000)
    } finally {
      await fixed.close()
      receiver.close()
    }
  })
})

async function waitFor(condition, timeoutMs = 2_000) {
  const deadline = Date.now() + timeoutMs
  while (!condition()) {
    if (Date.now() > deadline) throw new Error('timed out')
    await new Promise((done) => setTimeout(done, 10))
  }
}

describe('the smoke on Windows', () => {
  it('runs on macOS, Linux and Windows only', () => {
    assert.deepEqual([...CRASH_SMOKE_PLATFORMS], ['darwin', 'linux', 'win32'])
    assert.equal(CRASH_SMOKE_PLATFORMS.includes('freebsd'), false)
  })

  it('names the hard kill per platform: TerminateProcess on Windows', () => {
    assert.equal(hardKillName('win32'), 'TerminateProcess')
    assert.equal(hardKillName('darwin'), 'SIGKILL')
    assert.equal(hardKillName('linux'), 'SIGKILL')
  })

  it('skips the load gate where there is no load average', () => {
    assert.equal(loadGateApplies('win32'), false)
    assert.equal(loadGateApplies('darwin'), true)
    assert.equal(loadGateApplies('linux'), true)
  })
})
