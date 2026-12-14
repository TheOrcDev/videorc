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
