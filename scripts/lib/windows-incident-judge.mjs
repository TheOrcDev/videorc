// Issue #2700: the Windows startup incident diagnostics failed on runner noise.
// A single 133 ms freeze (one frame shown 4 times at 30 fps, the same event as
// a "3 consecutive identical frames" burst) appeared in the app's
// controlled-audio case AND in the independent FFmpeg-only control, which does
// not run Videorc's capture path. The two steps were judged separately, so the
// case never looked at the control.
//
// The judge reads both steps' `incident-report.json` and decides the job:
// - a failed case run is forgiven only when the control from the SAME runner
//   and run (`runner` identity in both reports; never a remembered or global
//   floor) froze at least as long and repeated a frame at least as many times,
//   and the case run's only defects are freeze and repeated-frame lines on
//   otherwise gate-clean artifacts;
// - a freeze above HARD_FREEZE_CEILING_MS fails regardless, so a real product
//   stall is never hidden;
// - the control itself fails the job if it fails on anything but those lines.
// The product gates (100 ms, 2 repeated frames) are unchanged for local and PC
// runs; every forgiven run is listed with the case's and the control's numbers.

/** A freeze this long fails whatever the control measured. */
export const HARD_FREEZE_CEILING_MS = 250

const NOISE_LINE =
  /^(freeze segment \d+ms exceeds \d+ms \(\d+ segment\(s\)(, exact-repeat corroborated)?\)|repeated-frame burst of \d+ consecutive identical frames exceeds \d+ \(\d+ burst\(s\)\))$/

/** The identity of the run a report came from: the same runner and run, or null. */
export function runnerIdentity(env = process.env) {
  const id = {
    runId: env.GITHUB_RUN_ID,
    attempt: env.GITHUB_RUN_ATTEMPT,
    job: env.GITHUB_JOB,
    runnerName: env.RUNNER_NAME
  }
  return Object.values(id).every((value) => typeof value === 'string' && value.length > 0)
    ? id
    : null
}

const sameRunner = (a, b) =>
  Boolean(a && b) &&
  a.runId === b.runId &&
  a.attempt === b.attempt &&
  a.job === b.job &&
  a.runnerName === b.runnerName

/** An artifact's freeze and repeat numbers (the analyzer's gated values). */
export function artifactNoise(artifact) {
  const metrics = artifact?.metrics ?? {}
  const freeze = metrics.longestCorroboratedFreezeMs ?? metrics.longestFreezeMs ?? 0
  return {
    freezeMs: Number.isFinite(freeze) ? freeze : 0,
    repeatRun: Number.isFinite(metrics.maxRepeatedFrameRun) ? metrics.maxRepeatedFrameRun : 0
  }
}

/** The worst freeze and repeat the control measured, over all its runs and artifacts. */
export function controlNoise(controlReport) {
  let freezeMs = 0
  let repeatRun = 0
  for (const run of controlReport?.runs ?? []) {
    for (const artifact of run.artifacts ?? []) {
      const noise = artifactNoise(artifact)
      freezeMs = Math.max(freezeMs, noise.freezeMs)
      repeatRun = Math.max(repeatRun, noise.repeatRun)
    }
  }
  return { freezeMs, repeatRun }
}

/**
 * Why a failed run's defects are not all freeze and repeat lines on otherwise
 * gate-clean artifacts, or null when they are.
 */
export function nonNoiseDefect(run) {
  if (run.state === 'BLOCKED') return 'blocked'
  if (run.startOutcome !== 'running') return 'startup did not reach running'
  if (run.failure || (Array.isArray(run.errors) && run.errors.length > 0)) return 'run errors'
  const artifacts = run.artifacts ?? []
  if (artifacts.length === 0) return 'no artifacts'
  for (const artifact of artifacts) {
    if (artifact.verdict === 'PASS') continue
    if (artifact.reason) return `${artifact.role}: ${artifact.reason}`
    if (artifact.hasAudio !== true) return `${artifact.role}: no audio`
    if (artifact.packetTail?.pass !== true) return `${artifact.role}: packet tail`
    const other = (artifact.failures ?? []).find((failure) => !NOISE_LINE.test(String(failure)))
    if (other) return `${artifact.role}: ${other}`
  }
  // The run-level failures must all come from those artifact lines.
  const runLines = run.verdict?.failures ?? []
  const artifactLine = /^\S+ analyzed A\/V artifact missing or failed: (.+)$/
  for (const line of runLines) {
    const match = artifactLine.exec(String(line))
    if (!match) return `run: ${line}`
    if (!match[1].split('; ').every((part) => NOISE_LINE.test(part))) return `run: ${line}`
  }
  return null
}

const worst = (run) =>
  (run.artifacts ?? []).reduce(
    (acc, artifact) => {
      const noise = artifactNoise(artifact)
      return {
        freezeMs: Math.max(acc.freezeMs, noise.freezeMs),
        repeatRun: Math.max(acc.repeatRun, noise.repeatRun)
      }
    },
    { freezeMs: 0, repeatRun: 0 }
  )

const runName = (run) => `${run.scenario} #${run.repetition}`

/**
 * The job's verdict from the case report and the control report.
 * Returns `{ verdict: 'PASS' | 'FAIL' | 'BLOCKED', lines, tolerated }`.
 */
export function judgeIncident(
  caseReport,
  controlReport,
  { ceilingMs = HARD_FREEZE_CEILING_MS } = {}
) {
  const lines = []
  const tolerated = []
  if (!caseReport || caseReport.verdict === 'BLOCKED' || caseReport.verdict === 'INCOMPLETE') {
    lines.push(
      `case: ${caseReport?.verdict ?? 'missing'}${caseReport?.reason ? ` (${caseReport.reason})` : ''}`
    )
    return { verdict: caseReport?.verdict === 'BLOCKED' ? 'BLOCKED' : 'FAIL', lines, tolerated }
  }
  const expected = (caseReport.scenarios?.length ?? 0) * 3
  if (!Array.isArray(caseReport.runs) || caseReport.runs.length !== expected) {
    lines.push(`FAIL case: ${caseReport.runs?.length ?? 0} of ${expected} runs`)
    return { verdict: 'FAIL', lines, tolerated }
  }
  // What the runner's own CI rule already forgave (a single 3-frame burst).
  const alreadyTolerated = new Set(
    (caseReport.ciNoiseTolerated ?? []).map((item) => `${item.scenario}#${item.repetition}`)
  )
  const control = controlReport && Array.isArray(controlReport.runs) ? controlReport : null
  const same = control && sameRunner(caseReport.runner, control.runner)
  const noise = same ? controlNoise(control) : null
  lines.push(
    same
      ? `control on the same runner (${caseReport.runner.runnerName}, run ${caseReport.runner.runId}.${caseReport.runner.attempt}): worst freeze ${Math.round(noise.freezeMs)} ms, worst repeat ${noise.repeatRun} frames`
      : 'no control from the same runner and run: nothing is forgiven'
  )

  // The control must itself be sound: only freeze and repeat noise allowed.
  let failed = false
  if (control && control.verdict !== 'PASS') {
    for (const run of control.runs.filter((item) => !item.verdict?.pass)) {
      const defect = nonNoiseDefect(run)
      if (defect) {
        failed = true
        lines.push(`FAIL control ${runName(run)}: ${defect}`)
      }
    }
    if (control.reason) {
      failed = true
      lines.push(`FAIL control: ${control.reason}`)
    }
  }

  for (const run of caseReport.runs ?? []) {
    if (run.verdict?.pass) continue
    if (alreadyTolerated.has(`${run.scenario}#${run.repetition}`)) {
      lines.push(`runner noise ${runName(run)}: the incident rule's single 3-frame burst`)
      continue
    }
    const mine = worst(run)
    const numbers =
      `case ${Math.round(mine.freezeMs)} ms / ${mine.repeatRun} frames` +
      (noise ? `, control ${Math.round(noise.freezeMs)} ms / ${noise.repeatRun} frames` : '')
    const defect = nonNoiseDefect(run)
    if (defect) {
      failed = true
      lines.push(`FAIL ${runName(run)}: ${defect}`)
    } else if (mine.freezeMs > ceilingMs) {
      failed = true
      lines.push(`FAIL ${runName(run)}: freeze above the ${ceilingMs} ms ceiling (${numbers})`)
    } else if (!noise) {
      failed = true
      lines.push(`FAIL ${runName(run)}: no same-run control to compare (${numbers})`)
    } else if (mine.freezeMs > noise.freezeMs || mine.repeatRun > noise.repeatRun) {
      failed = true
      lines.push(`FAIL ${runName(run)}: worse than the control (${numbers})`)
    } else {
      tolerated.push({
        scenario: run.scenario,
        repetition: run.repetition,
        ...mine,
        control: noise
      })
      lines.push(`runner noise ${runName(run)}: no worse than the same-run control (${numbers})`)
    }
  }
  if (caseReport.reason) {
    failed = true
    lines.push(`FAIL case: ${caseReport.reason}`)
  }
  return { verdict: failed ? 'FAIL' : 'PASS', lines, tolerated }
}
