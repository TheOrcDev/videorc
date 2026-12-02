import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import {
  HARD_FREEZE_CEILING_MS,
  controlNoise,
  judgeIncident,
  nonNoiseDefect,
  runnerIdentity
} from './windows-incident-judge.mjs'

const RUNNER = {
  runId: '46254054265',
  attempt: '1',
  job: 'incident',
  runnerName: 'GitHub Actions 1000'
}

// Today's lines, as the analyzer wrote them on main 6eb367c65 (#2700).
const FREEZE = (ms, segments = 1) =>
  `freeze segment ${ms}ms exceeds 100ms (${segments} segment(s), exact-repeat corroborated)`
const BURST = (frames, bursts = 1) =>
  `repeated-frame burst of ${frames} consecutive identical frames exceeds 2 (${bursts} burst(s))`

function artifact(role, { freezeMs = 0, repeatRun = 1, failures = [], ...rest } = {}) {
  return {
    role,
    verdict: failures.length ? 'FAIL' : 'PASS',
    hasAudio: true,
    packetTail: { pass: true, tailMismatchMs: 20 },
    metrics: { longestCorroboratedFreezeMs: freezeMs, maxRepeatedFrameRun: repeatRun },
    failures,
    ...rest
  }
}

function run(scenario, repetition, artifacts, extra = {}) {
  const failing = artifacts.filter((item) => item.verdict !== 'PASS')
  const lines = failing.map(
    (item) => `${item.role} analyzed A/V artifact missing or failed: ${item.failures.join('; ')}`
  )
  return {
    scenario,
    repetition,
    startOutcome: 'running',
    errors: [],
    failure: null,
    artifacts,
    verdict: { pass: lines.length === 0, failures: lines },
    ...extra
  }
}

const clean = (scenario, repetition) =>
  run(scenario, repetition, [artifact('recording'), artifact('receiver-1')])

/** A report of one scenario's three repetitions. */
function report(runs, { runner = RUNNER, verdict, ...extra } = {}) {
  return {
    runner,
    scenarios: [{ id: runs[0].scenario }],
    runs,
    verdict: verdict ?? (runs.every((item) => item.verdict.pass) ? 'PASS' : 'FAIL'),
    ...extra
  }
}

const CASE = '1080p30-record-dual-controlled-same-process'
const CONTROL = '1080p30-dual-ffmpeg-control-restart'

const freezingCase = (freezeMs, repeatRun = 3) =>
  report([
    clean(CASE, 1),
    clean(CASE, 2),
    run(CASE, 3, [
      artifact('recording', {
        freezeMs,
        repeatRun,
        failures: [FREEZE(freezeMs), BURST(repeatRun)]
      }),
      artifact('receiver-1')
    ])
  ])
const freezingControl = (freezeMs, repeatRun = 3, opts) =>
  report(
    [
      clean(CONTROL, 1),
      clean(CONTROL, 2),
      run(CONTROL, 3, [
        artifact('receiver-1', {
          freezeMs,
          repeatRun,
          failures: [FREEZE(freezeMs, 3), BURST(repeatRun, 2)]
        })
      ])
    ],
    opts
  )

describe('the Windows incident judge (#2700)', () => {
  it("forgives today's case: the same run's control froze just as long", () => {
    const decision = judgeIncident(freezingCase(133), freezingControl(133))
    assert.equal(decision.verdict, 'PASS')
    assert.equal(decision.tolerated.length, 1)
    assert.ok(
      decision.lines.some(
        (line) =>
          line.includes(`runner noise ${CASE} #3`) &&
          line.includes('case 133 ms / 3 frames, control 133 ms / 3 frames')
      ),
      decision.lines.join('\n')
    )
  })

  it('fails a case freeze longer than the control, with both numbers', () => {
    const decision = judgeIncident(freezingCase(166, 4), freezingControl(133, 3))
    assert.equal(decision.verdict, 'FAIL')
    assert.ok(
      decision.lines.some((line) =>
        /worse than the control \(case 166 ms \/ 4 frames, control 133 ms \/ 3 frames\)/.test(line)
      )
    )
  })

  it('never forgives against a control from another runner or run (guardrail 1)', () => {
    for (const runner of [
      { ...RUNNER, runId: '1' },
      { ...RUNNER, attempt: '2' },
      { ...RUNNER, runnerName: 'other' },
      null
    ]) {
      const decision = judgeIncident(freezingCase(133), freezingControl(133, 3, { runner }))
      assert.equal(decision.verdict, 'FAIL', JSON.stringify(runner))
      assert.ok(decision.lines.some((line) => line.includes('no same-run control')))
    }
    // No control report at all: nothing is forgiven.
    assert.equal(judgeIncident(freezingCase(133), null).verdict, 'FAIL')
  })

  it(`fails a freeze above ${HARD_FREEZE_CEILING_MS} ms whatever the control showed (guardrail 2)`, () => {
    const decision = judgeIncident(freezingCase(300, 9), freezingControl(400, 12))
    assert.equal(decision.verdict, 'FAIL')
    assert.ok(
      decision.lines.some((line) =>
        /above the 250 ms ceiling \(case 300 ms \/ 9 frames, control 400 ms \/ 12 frames\)/.test(
          line
        )
      )
    )
    assert.equal(judgeIncident(freezingCase(250, 7), freezingControl(250, 7)).verdict, 'PASS')
  })

  it('never forgives anything but freeze and repeat lines on gate-clean artifacts', () => {
    const base = freezingCase(133)
    const withTail = structuredClone(base)
    withTail.runs[2].artifacts[0].packetTail = { pass: false, tailMismatchMs: 900 }
    assert.equal(judgeIncident(withTail, freezingControl(133)).verdict, 'FAIL')
    const withAudio = structuredClone(base)
    withAudio.runs[2].artifacts[0].failures.push('audio digital-zero run 400ms')
    withAudio.runs[2].verdict.failures[0] += '; audio digital-zero run 400ms'
    assert.equal(judgeIncident(withAudio, freezingControl(133)).verdict, 'FAIL')
    const startup = structuredClone(base)
    startup.runs[2].startOutcome = 'failed'
    assert.match(nonNoiseDefect(startup.runs[2]), /startup/)
    assert.equal(judgeIncident(startup, freezingControl(133)).verdict, 'FAIL')
  })

  it('fails when the control itself breaks on something other than noise', () => {
    const control = freezingControl(133)
    control.runs[0].artifacts[0].reason = 'receiver never connected'
    control.runs[0].artifacts[0].verdict = 'FAIL'
    control.runs[0].verdict = { pass: false, failures: ['receiver never connected'] }
    const decision = judgeIncident(freezingCase(133), control)
    assert.equal(decision.verdict, 'FAIL')
    assert.ok(decision.lines.some((line) => line.startsWith('FAIL control')))
  })

  it('fails an incomplete case report, and keeps a blocked one blocked', () => {
    const short = freezingCase(133)
    short.runs.pop()
    assert.equal(judgeIncident(short, freezingControl(133)).verdict, 'FAIL')
    assert.equal(
      judgeIncident({ verdict: 'BLOCKED', runs: [] }, freezingControl(133)).verdict,
      'BLOCKED'
    )
    assert.equal(judgeIncident(null, freezingControl(133)).verdict, 'FAIL')
  })

  it("keeps the runner's own single-burst rule, and passes a clean case", () => {
    const burstOnly = report([
      clean(CASE, 1),
      clean(CASE, 2),
      run(CASE, 3, [artifact('recording', { repeatRun: 3, failures: [BURST(3)] })])
    ])
    burstOnly.verdict = 'PASS'
    burstOnly.ciNoiseTolerated = [{ scenario: CASE, repetition: 3 }]
    assert.equal(
      judgeIncident(burstOnly, report([clean(CONTROL, 1), clean(CONTROL, 2), clean(CONTROL, 3)]))
        .verdict,
      'PASS'
    )
    const fine = report([clean(CASE, 1), clean(CASE, 2), clean(CASE, 3)])
    assert.equal(
      judgeIncident(fine, report([clean(CONTROL, 1), clean(CONTROL, 2), clean(CONTROL, 3)]))
        .verdict,
      'PASS'
    )
  })

  it('reads the worst noise over all control runs, and the runner identity from the env', () => {
    assert.deepEqual(controlNoise(freezingControl(133, 3)), { freezeMs: 133, repeatRun: 3 })
    assert.deepEqual(
      runnerIdentity({
        GITHUB_RUN_ID: '1',
        GITHUB_RUN_ATTEMPT: '1',
        GITHUB_JOB: 'j',
        RUNNER_NAME: 'r'
      }),
      { runId: '1', attempt: '1', job: 'j', runnerName: 'r' }
    )
    // A local run has no identity, so it can never be forgiven.
    assert.equal(runnerIdentity({}), null)
  })
})
