import assert from 'node:assert/strict'
import test from 'node:test'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

// Only what main already exports, so this test runs (and fails) against the
// lock library before the fix too.
import { acquireAppRunLock, formatOwner } from './app-run-lock.mjs'

function scratch() {
  const dir = mkdtempSync(join(tmpdir(), 'app-run-lock-race-'))
  return {
    lockPath: join(dir, 'videorc-app-run.lock'),
    done: () => rmSync(dir, { recursive: true, force: true })
  }
}

// 2026-11-29 08:50: the sentinel held the app-run lock and a waiting run
// removed it under it. The waiter had read a dead owner; between that read
// and its rmSync, the sentinel cleared the same stale lock and took it.
test('a waiter that read a dead owner never removes the lock another taker re-took meanwhile', async () => {
  const s = scratch()
  try {
    const DEAD = 999_999
    const SENTINEL = 424_242
    mkdirSync(s.lockPath)
    writeFileSync(join(s.lockPath, 'owner'), formatOwner({ lane: 'old run', pid: DEAD }))
    const sentinelOwner = formatOwner({ lane: 'sentinel', pid: SENTINEL })
    let raced = false
    await assert.rejects(
      acquireAppRunLock({
        lockPath: s.lockPath,
        lane: 'crash smoke',
        pid: 1234,
        timeoutMs: 50,
        pollMs: 5,
        ancestors: () => [],
        alive: (pid) => {
          if (pid === DEAD && !raced) {
            // Inside the waiter's check-then-clear window, the sentinel
            // clears the same stale lock and takes it.
            raced = true
            rmSync(s.lockPath, { recursive: true, force: true })
            mkdirSync(s.lockPath)
            writeFileSync(join(s.lockPath, 'owner'), sentinelOwner)
            return false
          }
          return pid === SENTINEL
        }
      }),
      /held by sentinel \(pid 424242/
    )
    assert.equal(raced, true)
    assert.equal(
      readFileSync(join(s.lockPath, 'owner'), 'utf8'),
      sentinelOwner,
      "the sentinel's lock survived"
    )
  } finally {
    s.done()
  }
})

// 2026-12-13, Windows CI: the same race on a slow runner. The waiter's first
// pass outlasted its whole wait, and it gave up naming the dead owner it
// had read instead of the sentinel that held the lock. The clock here jumps
// past the deadline inside the race, as that runner's did.
test('a waiter whose wait ends inside the race names who holds the lock now', async () => {
  const s = scratch()
  try {
    const DEAD = 999_999
    const SENTINEL = 424_242
    mkdirSync(s.lockPath)
    writeFileSync(join(s.lockPath, 'owner'), formatOwner({ lane: 'old run', pid: DEAD }))
    let clock = 1_000
    let raced = false
    await assert.rejects(
      acquireAppRunLock({
        lockPath: s.lockPath,
        lane: 'crash smoke',
        pid: 1234,
        timeoutMs: 50,
        pollMs: 5,
        now: () => clock,
        sleep: async (ms) => {
          clock += ms
        },
        ancestors: () => [],
        alive: (pid) => {
          if (pid === DEAD && !raced) {
            raced = true
            rmSync(s.lockPath, { recursive: true, force: true })
            mkdirSync(s.lockPath)
            writeFileSync(
              join(s.lockPath, 'owner'),
              formatOwner({ lane: 'sentinel', pid: SENTINEL })
            )
            clock += 100
            return false
          }
          return pid === SENTINEL
        }
      }),
      /held by sentinel \(pid 424242/
    )
    assert.equal(raced, true)
  } finally {
    s.done()
  }
})

const eperm = (path) =>
  Object.assign(new Error(`EPERM: operation not permitted, mkdir '${path}'`), { code: 'EPERM' })

// #3073 review (Windows): another process removes the stale lock while a
// handle is still open on it, so it sits in STATUS_DELETE_PENDING. The
// waiter's clear finds it "gone" and goes straight back to mkdir, which fails
// with EPERM until the last handle closes. That is a lock still held: the
// waiter sleeps a poll and takes it, instead of throwing.
test('on Windows a lock still being removed (EPERM) is waited for a poll, then taken', async () => {
  const s = scratch()
  try {
    const DEAD = 999_999
    mkdirSync(s.lockPath)
    writeFileSync(join(s.lockPath, 'owner'), formatOwner({ lane: 'old run', pid: DEAD }))
    let removed = false
    let pending = false
    const sleeps = []
    const lock = await acquireAppRunLock({
      lockPath: s.lockPath,
      lane: 'crash smoke',
      pid: 1234,
      timeoutMs: 1_000,
      pollMs: 5,
      platform: 'win32',
      sleep: async (ms) => {
        sleeps.push(ms)
        // The last handle closes: the removal completes.
        pending = false
      },
      makeDir: (path) => {
        if (pending) throw eperm(path)
        mkdirSync(path)
      },
      ancestors: () => [],
      alive: (pid) => {
        if (pid === DEAD && !removed) {
          // Another waiter removes the stale lock inside this one's
          // check-then-clear window, and it stays delete-pending.
          removed = true
          rmSync(s.lockPath, { recursive: true, force: true })
          pending = true
        }
        return false
      }
    })
    assert.equal(lock.held, 'taken')
    assert.deepEqual(sleeps, [5], 'one poll while the removal finished')
    assert.match(readFileSync(join(s.lockPath, 'owner'), 'utf8'), /^crash smoke pid 1234 /)
    lock.release()
  } finally {
    s.done()
  }
})

test('on Windows a lock that stays delete-pending past the wait throws, naming it', async () => {
  const s = scratch()
  try {
    let clock = 1_000
    await assert.rejects(
      acquireAppRunLock({
        lockPath: s.lockPath,
        lane: 'crash smoke',
        pid: 1234,
        timeoutMs: 50,
        pollMs: 5,
        platform: 'win32',
        now: () => clock,
        sleep: async (ms) => {
          clock += ms
        },
        makeDir: (path) => {
          throw eperm(path)
        },
        ancestors: () => []
      }),
      /is still being removed or access denied \(EPERM\)/
    )
  } finally {
    s.done()
  }
})

test('off Windows EPERM from mkdir is a real permission error and throws at once', async () => {
  const s = scratch()
  try {
    const sleeps = []
    await assert.rejects(
      acquireAppRunLock({
        lockPath: s.lockPath,
        lane: 'crash smoke',
        pid: 1234,
        timeoutMs: 1_000,
        pollMs: 5,
        platform: 'darwin',
        sleep: async (ms) => {
          sleeps.push(ms)
        },
        makeDir: (path) => {
          throw eperm(path)
        },
        ancestors: () => []
      }),
      { code: 'EPERM' }
    )
    assert.deepEqual(sleeps, [])
  } finally {
    s.done()
  }
})

// #3085 review: a Windows permission denial is EPERM too. Consecutive EPERM
// from mkdir is retried only for a short grace (not the 30-minute wait), the
// wait is reported through onWait, and the error says it may be either.
test('on Windows EPERM that never clears gives up after the short grace, not the full wait', async () => {
  const s = scratch()
  try {
    let clock = 1_000
    const waits = []
    const error = await acquireAppRunLock({
      lockPath: s.lockPath,
      lane: 'crash smoke',
      pid: 1234,
      timeoutMs: 30 * 60 * 1000,
      pollMs: 2_000,
      platform: 'win32',
      now: () => clock,
      sleep: async (ms) => {
        clock += ms
      },
      onWait: (owner) => waits.push(owner),
      makeDir: (path) => {
        throw eperm(path)
      },
      ancestors: () => []
    }).then(
      () => assert.fail('took a lock it was denied'),
      (caught) => caught
    )
    assert.match(error.message, /is still being removed or access denied \(EPERM\); retried 10 s/)
    assert.equal(error.cause?.code, 'EPERM')
    assert.equal(clock - 1_000, 10_000, 'stopped at the 10 s grace, not the 30-minute wait')
    assert.deepEqual(waits, [null], 'the wait was reported once')
  } finally {
    s.done()
  }
})

// #3085 review: only the take (mkdir) can meet a delete-pending lock. EPERM
// from the owner write is a real error: thrown at once, never retried into an
// ownerless lock directory and a 10 s EEXIST stall.
test('on Windows EPERM from the owner write throws at once', async () => {
  const s = scratch()
  try {
    const sleeps = []
    let made = 0
    await assert.rejects(
      acquireAppRunLock({
        lockPath: s.lockPath,
        lane: 'crash smoke',
        pid: 1234,
        timeoutMs: 1_000,
        pollMs: 5,
        platform: 'win32',
        sleep: async (ms) => {
          sleeps.push(ms)
        },
        makeDir: (path) => {
          made += 1
          mkdirSync(path)
        },
        writeFile: (path) => {
          throw Object.assign(new Error(`EPERM: operation not permitted, open '${path}'`), {
            code: 'EPERM'
          })
        },
        ancestors: () => []
      }),
      { code: 'EPERM', message: /^EPERM: operation not permitted, open / }
    )
    assert.equal(made, 1, 'one take, no retry')
    assert.deepEqual(sleeps, [])
  } finally {
    s.done()
  }
})
