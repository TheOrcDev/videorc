import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  labelPreviewBackstop,
  sceneSwitchHeldReason,
  normalizeWindowsHost,
  takeOverrunFailures,
  windowsMeasurement,
  windowsPreviewProgress,
  windowsRecordingSample
} from './perf-gpui-windows.mjs'

const roots = { appPid: 10, backendPid: 11 }

test('Windows only credits live, visible preview commits within the sample', () => {
  const start = { atMs: 10, presented: 2, presentedFrameId: 5, state: 'live', visible: true }
  const end = { ...start, atMs: 2010, presented: 62, presentedFrameId: 145 }
  assert.deepEqual(windowsPreviewProgress(start, end), { state: 'advancing', commitsPerSecond: 30 })
  const stale = { ...start, atMs: 2010, state: 'stalled', presentFps: 21 }
  assert.deepEqual(windowsPreviewProgress(start, stale), {
    state: 'no-progress',
    commitsPerSecond: null
  })
  assert.equal(windowsPreviewProgress(start, { ...end, visible: false }).commitsPerSecond, null)
  assert.equal(windowsPreviewProgress(start, { ...end, presented: 1 }).commitsPerSecond, null)
})

function row(pid, ppid, comm) {
  return {
    pid,
    ppid,
    comm,
    birth: String(pid),
    KernelModeTime: 1000000,
    UserModeTime: 3000000,
    WorkingSetSize: 2097152,
    PrivatePageCount: 1048576
  }
}

function snapshot(at) {
  return {
    at,
    rows: [
      row(10, 1, 'Videorc.exe'),
      row(11, 10, 'videorc-backend.exe'),
      row(12, 11, 'ffmpeg.exe'),
      row(13, 1, 'unrelated.exe')
    ]
  }
}

test('Windows counts CPU seconds per core and reports the working set separately from private memory', () => {
  const after = snapshot(12)
  after.rows[0].UserModeTime += 5000000
  after.rows[1].KernelModeTime += 20000000
  after.rows[2].UserModeTime += 1000000
  after.rows[3].UserModeTime = null
  after.rows.reverse()
  assert.deepEqual(windowsMeasurement(snapshot(10), after, roots), {
    seconds: 2,
    cpu: { totalPct: 130, byRolePct: { app: 25, backend: 100, ffmpeg: 5 }, otherByNamePct: {} },
    memoryMb: { app: 2, backend: 2 },
    privateMb: { app: 1, backend: 1 }
  })
})

test('Windows names the processes counted as other, without the idle ones', () => {
  const before = snapshot(10)
  before.rows.push(row(14, 11, 'conhost.exe'), row(15, 10, 'WerFault.exe'))
  const after = snapshot(12)
  after.rows.push(
    { ...row(14, 11, 'conhost.exe'), UserModeTime: 3000000 + 3000000 },
    row(15, 10, 'WerFault.exe')
  )
  const { cpu } = windowsMeasurement(before, after, roots)
  assert.equal(cpu.byRolePct.other, 15)
  assert.deepEqual(cpu.otherByNamePct, { 'conhost.exe': 15 })
})

test('Windows rejects missing, recycled, replaced and reparented processes', () => {
  for (const change of [
    (rows) => rows.shift(),
    (rows) => rows.splice(1, 1),
    (rows) => rows.splice(2, 1),
    (rows) => rows.push(row(20, 10, 'helper.exe')),
    (rows) => rows.push(rows[0]),
    (rows) => {
      rows[1].birth = '13'
    },
    (rows) => {
      rows[2].ppid = 10
    },
    (rows) => {
      rows[2].pid = 30
    },
    (rows) => {
      rows[0].KernelModeTime = 0
    }
  ]) {
    const after = snapshot(12)
    change(after.rows)
    assert.throws(() => windowsMeasurement(snapshot(10), after, roots), /process/)
  }
})

test('Windows excludes stale parent PIDs and refuses concurrent Videorc launches', () => {
  const before = snapshot(10)
  const after = snapshot(12)
  const stale = { ...row(25, 10, 'stale.exe'), birth: '9' }
  before.rows.push(stale)
  after.rows.push({ ...stale, UserModeTime: 30000000 })
  assert.equal(windowsMeasurement(before, after, roots).cpu.totalPct, 0)
  after.rows.push(row(99, 1, 'Videorc.exe'))
  assert.throws(() => windowsMeasurement(before, after, roots), /another Videorc/)
})

test('Windows refuses incomplete samples instead of reporting a quiet machine', () => {
  for (const key of [
    'birth',
    'KernelModeTime',
    'UserModeTime',
    'WorkingSetSize',
    'PrivatePageCount'
  ]) {
    const before = snapshot(10)
    before.rows[0][key] = null
    assert.throws(() => windowsMeasurement(before, snapshot(12), roots), /incomplete/)
  }
  assert.throws(() => windowsMeasurement(snapshot(10), snapshot(10), roots), /interval/)
  assert.throws(() => windowsMeasurement(snapshot(10), snapshot(11), { appPid: 10 }), /PID/)
})

test('Windows recording samples identify the measured route and reject other sessions and Clips', () => {
  const status = { sessionId: 'take', state: 'recording' }
  const stats = {
    sessionId: 'take',
    compositorBackend: 'd3d11',
    targetFps: 30,
    windowsD3d11Media: {
      state: 'live',
      captureBackend: 'desktop-duplication',
      encoderGpuSamples: 45
    },
    encoderBridgeEncodedOutputFrames: 25,
    recordingPath: 'private'
  }
  const sample = windowsRecordingSample(status, stats, 'take')
  assert.equal(sample.compositor, 'd3d11')
  assert.equal(sample.d3d11.encoderGpuSamples, 45)
  assert.equal(sample.d3d11.captureBackend, 'desktop-duplication')
  assert.ok(!('encoderBridgeEncodedOutputFrames' in sample))
  assert.ok(!('recordingPath' in sample))
  assert.throws(() => windowsRecordingSample(status, stats, 'next'), /mismatched/)
  assert.throws(
    () => windowsRecordingSample({ ...status, replayOnly: true }, stats, 'take'),
    /mismatched/
  )
  assert.throws(
    () => windowsRecordingSample(status, { ...stats, sessionId: 'old' }, 'take'),
    /mismatched/
  )
})

test('Windows host info names adapters, display modes and the power source', () => {
  const host = normalizeWindowsHost({
    adapters: [
      { Name: 'Intel(R) Graphics', DriverVersion: '32.0.101.8331' },
      {
        Name: 'NVIDIA GeForce GTX 1650 SUPER',
        DriverVersion: '32.0.16.2147',
        CurrentHorizontalResolution: 1920,
        CurrentVerticalResolution: 1080,
        CurrentRefreshRate: 60
      }
    ],
    line: 'Online',
    scheme: 'Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)',
    dpi: 144
  })
  assert.equal(host.adapters[0].display, null)
  assert.deepEqual(host.adapters[1].display, { width: 1920, height: 1080, refreshHz: 60 })
  assert.equal(host.power, 'ac')
  assert.equal(host.powerPlan, 'Balanced')
  assert.equal(host.systemScalePct, 150)
  // Missing fields stay unknown rather than defaulting to a desktop on AC.
  assert.deepEqual(normalizeWindowsHost({ line: 'Unknown' }), {
    adapters: [],
    power: 'unknown',
    powerPlan: null,
    systemDpi: null,
    systemScalePct: null
  })
  assert.equal(normalizeWindowsHost({ line: 'Offline' }).power, 'battery')
})

test('a stalled Windows preview says why and what the ring writer did', () => {
  const ring = (written, idle) => ({
    open: true,
    framesWritten: written,
    framesIdle: idle,
    framesWithoutPixels: 0,
    framesSkipped: 0
  })
  const start = { atMs: 0, presented: 9, presentedFrameId: 9, state: 'live', visible: true }
  const stalled = {
    ...start,
    atMs: 1000,
    state: 'stalled',
    message: 'Compositor frames are not advancing.'
  }
  assert.deepEqual(
    windowsPreviewProgress({ ...start, ring: ring(9, 4) }, { ...stalled, ring: ring(9, 34) }),
    {
      state: 'no-progress',
      commitsPerSecond: null,
      reason: 'Compositor frames are not advancing.',
      ring: { written: 0, idle: 30, withoutPixels: 0, skipped: 0 }
    }
  )
  // A reopened ring restarts its counts: the interval is unknown, not negative.
  assert.ok(
    !(
      'ring' in
      windowsPreviewProgress({ ...start, ring: ring(9, 4) }, { ...stalled, ring: ring(1, 1) })
    )
  )
  // Same handle: the delta is kept. A new handle or a falling ringsCreated: unknown.
  const handled = (handle, created, written, idle) => ({
    ...ring(written, idle),
    ringsCreated: created,
    ring: { handle }
  })
  assert.deepEqual(
    windowsPreviewProgress(
      { ...start, ring: handled('Local\\a', 1, 9, 4) },
      { ...stalled, ring: handled('Local\\a', 1, 9, 34) }
    ).ring,
    { written: 0, idle: 30, withoutPixels: 0, skipped: 0 }
  )
  assert.ok(
    !(
      'ring' in
      windowsPreviewProgress(
        { ...start, ring: handled('Local\\a', 1, 9, 4) },
        { ...stalled, ring: handled('Local\\b', 2, 39, 34) }
      )
    )
  )
  assert.ok(
    !(
      'ring' in
      windowsPreviewProgress(
        { ...start, ring: handled('Local\\a', 2, 9, 4) },
        { ...stalled, ring: handled('Local\\a', 1, 39, 34) }
      )
    )
  )
  // An advancing preview carries no stale reason.
  const live = { ...start, atMs: 1000, presented: 39, presentedFrameId: 39, message: 'old' }
  assert.ok(!('reason' in windowsPreviewProgress(start, live)))
})

test('a take longer than Record was held fails, a normal drain does not', () => {
  assert.deepEqual(takeOverrunFailures({ heldMs: 18000, actualSeconds: 18.6 }), [])
  assert.match(takeOverrunFailures({ heldMs: 18000, actualSeconds: 66.6 })[0], /exceeds/)
  assert.deepEqual(takeOverrunFailures({ heldMs: 0, actualSeconds: 1 }), [
    'take duration is unknown'
  ])
})

test('a release backend holding the Preview off the test pattern is named, not called a stall', () => {
  const held = {
    state: 'no-progress',
    commitsPerSecond: null,
    reason: 'Compositor frames are not advancing.'
  }
  const log =
    'WARN videorc_backend::compositor::preview_frame_lease: preview backstop: refusing a frame composed from a test-pattern scene to the Preview on run 1'
  // The state stays `no-progress`: the log cannot say what held this interval.
  const labelled = labelPreviewBackstop(held, log)
  assert.equal(labelled.state, 'no-progress')
  assert.equal(labelled.likelyCause, 'held-by-backstop')
  assert.match(labelled.reason, /^Likely held/)
  assert.equal(labelPreviewBackstop(held, 'other lines').state, 'no-progress')
  assert.ok(!('likelyCause' in labelPreviewBackstop(held, 'other lines')))
  // An unavailable or not-live preview keeps its own state, whatever the log says.
  const unavailable = { state: 'unavailable', commitsPerSecond: null, reason: 'no sample' }
  assert.equal(labelPreviewBackstop(unavailable, log), unavailable)
  const notLive = { state: 'not-live', commitsPerSecond: null }
  assert.equal(labelPreviewBackstop(notLive, log), notLive)
  const advancing = { state: 'advancing', commitsPerSecond: 30 }
  assert.equal(labelPreviewBackstop(advancing, log), advancing)
  assert.equal(labelPreviewBackstop(null, log), null)
})

test('scene switches a held Preview never shows are named, not averaged as missing', () => {
  const log = 'preview backstop: refusing a frame composed from a test-pattern scene to the Preview'
  const none = [
    { ackMs: 1, presentedMs: null },
    { ackMs: 2, presentedMs: null }
  ]
  assert.match(sceneSwitchHeldReason(none, log), /Likely held/)
  assert.equal(sceneSwitchHeldReason(none, 'no backstop here'), null)
  assert.equal(sceneSwitchHeldReason([{ ackMs: 1, presentedMs: 40 }, ...none], log), null)
  assert.equal(sceneSwitchHeldReason([], log), null)
})
