#!/usr/bin/env node
// Plan 260 slice A4: the merge train (the logic is `lib/merge-train.mjs`).
//
//   node scripts/merge-train.mjs [--plan] [--write] [--prs 2601,2630] [--max-drops 3]
//
// --plan: readiness, the stack and the gate it would run; no cargo.
//
// 1. Reads the merge queue (queues.md) and asks GitHub about every open PR it
//    names; keeps the ready Rust ones (not a draft, LOCAL-GREEN at the head,
//    no HOLD, no failed or timed-out check at the head: a startup failure or
//    a cancel does not count), in queue order. REVIEWED at the head is needed
//    for a shipping surface: by path, by the diff's content (tokens, secrets,
//    signatures, permissions), or because a queue line asks for it. `--prs`
//    names the candidates instead (each must still be ready).
// 2. Stacks their exact heads on current origin/main in one throwaway
//    worktree (merge commits, rerere off); a conflict drops that PR and names
//    it.
// 3. Runs the gate once: fmt, the Plan 260 clippy, the backend clippy when
//    the backend is affected, the touched crates' tests, a GPUI build, every
//    cargo command through `scripts/with-build-slot.mjs` at 4 jobs and nice
//    10 in one target dir; then the backend suite through the sentinel's
//    admission when the backend is affected.
// 4. RED: drops PRs from the end one at a time (at most --max-drops) and
//    reruns the gate; the first GREEN stack names the culprit.
// 5. Prints the TRAIN line; `--write` appends it to queues.md. It never
//    merges: the steward does, exactly the heads on a GREEN line, in order,
//    while main is still the train's base.
//
// Paths (env): VIDEORC_TRAIN_REPORTS (the plan 260 reports folder, with
// queues.md and sentinel/), VIDEORC_TRAIN_WORKTREE, CARGO_TARGET_DIR. The
// worktree and the target persist between trains so cargo stays incremental.
//
// A stale train cancels itself (coordinator 2026-11-29): before every gate
// step it checks that main and every stacked head are unchanged and still
// open, and its backend request, while it still waits for the admission
// window (which makes every lane's builds yield to it), is cancelled after
// VIDEORC_TRAIN_ADMISSION_MAX_WAIT_MS (default 30 min) or as soon as the train
// goes stale. Then the line says CANCELLED: not a proof.

import { spawn, spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  rmSync,
  utimesSync,
  openSync,
  readFileSync,
  writeFileSync,
  appendFileSync,
  closeSync,
  renameSync
} from 'node:fs'
import { homedir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  ADMISSION_MAX_WAIT_MS,
  admissionCancelReason,
  affectedCrates,
  bisectStacks,
  blockingChecks,
  gatePlan,
  numberOption,
  queueEntries,
  readiness,
  staleReasons,
  trainLine,
  workspaceCrates
} from './lib/merge-train.mjs'

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const reports = path.resolve(
  process.env.VIDEORC_TRAIN_REPORTS ??
    path.join(homedir(), 'cloud-test/reports/2026-11-23-plan-260')
)
const queuePath = path.join(reports, 'queues.md')
const sentinel = path.join(reports, 'sentinel')
const worktree = path.resolve(
  process.env.VIDEORC_TRAIN_WORKTREE ?? path.join(homedir(), 'cloud-test/worktrees/merge-train')
)
const target = path.resolve(
  process.env.CARGO_TARGET_DIR ?? path.join(homedir(), 'cloud-test/targets/merge-train')
)

function parseArgs(argv) {
  const options = { write: false, plan: false, prs: null, maxDrops: 3 }
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    else if (arg === '--write') options.write = true
    else if (arg === '--plan') options.plan = true
    else if (arg === '--prs')
      options.prs = String(argv[++index])
        .split(',')
        .map((pr) => numberOption('--prs', pr, { min: 1, integer: true }))
    else if (arg === '--max-drops')
      options.maxDrops = numberOption('--max-drops', argv[++index], { integer: true })
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
const evidence = path.join(reports, 'merge-train', stamp)
mkdirSync(evidence, { recursive: true })
const log = (line) => {
  console.log(`[merge-train] ${line}`)
  appendFileSync(path.join(evidence, 'train.log'), `${new Date().toISOString()} ${line}\n`)
}

function run(command, args, { cwd = repo, allowFail = false } = {}) {
  const result = spawnSync(command, args, { cwd, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 })
  if (result.status !== 0 && !allowFail) {
    throw new Error(`${command} ${args.join(' ')}: ${(result.stderr || result.stdout).trim()}`)
  }
  return result
}
const git = (args, options) => run('git', args, options)
const gh = (args) => JSON.parse(run('gh', args).stdout)

/** GitHub's view of one PR, with the checks that failed at its head. */
function githubPr(number) {
  const view = gh([
    'pr',
    'view',
    String(number),
    '--json',
    'number,headRefOid,isDraft,state,mergeable,files,statusCheckRollup'
  ])
  const failed = blockingChecks(view.statusCheckRollup ?? [])
  // The diff, for the content side of the shipping-surface rule.
  const diff = run('gh', ['pr', 'diff', String(number)], { allowFail: true }).stdout ?? ''
  return {
    diff,
    number: view.number,
    head: view.headRefOid,
    isDraft: view.isDraft,
    state: view.state,
    mergeable: view.mergeable,
    files: (view.files ?? []).map((file) => file.path),
    failedChecks: failed
  }
}

/** What runs now, so a SIGINT or SIGTERM to the train can stop it cleanly. */
const active = { child: null, group: false, request: null, result: null }

/** Runs one cargo step through the build slot, its output in `logFile`. */
function cargoStep(step, logFile) {
  return new Promise((resolveStep) => {
    const out = openSync(logFile, 'w')
    const env = { ...process.env, ...step.env, CARGO_TARGET_DIR: target, CARGO_BUILD_JOBS: '4' }
    if (step.prependPath) env.PATH = `${step.prependPath}${path.delimiter}${env.PATH}`
    const child = spawn(
      'nice',
      ['-n', '10', 'node', path.join(repo, 'scripts/with-build-slot.mjs'), ...step.argv],
      // Its own process group, so a stop reaches cargo and rustc too.
      { cwd: worktree, env, stdio: ['ignore', out, out], detached: true }
    )
    Object.assign(active, { child, group: true })
    child.once('exit', (code) => {
      active.child = null
      closeSync(out)
      resolveStep(code === 0)
    })
  })
}

/** The train's base and stack, for the staleness checks. */
const train = { base: null, stack: [] }
const maxWaitMs = numberOption(
  'VIDEORC_TRAIN_ADMISSION_MAX_WAIT_MS',
  process.env.VIDEORC_TRAIN_ADMISSION_MAX_WAIT_MS ?? String(ADMISSION_MAX_WAIT_MS),
  { min: 60_000 }
)

/** What GitHub says now about main and the stacked PRs. */
function liveState() {
  const main = git(['ls-remote', 'origin', 'refs/heads/main'], { allowFail: true }).stdout.split(
    /\s/
  )[0]
  const prs = new Map()
  for (const pr of train.stack) {
    try {
      const view = gh(['pr', 'view', String(pr.number), '--json', 'headRefOid,state'])
      prs.set(pr.number, { head: view.headRefOid, state: view.state })
    } catch (error) {
      // Fail closed: staleReasons names a PR it could not read.
      prs.set(pr.number, { error: String(error?.message ?? error).slice(0, 120) })
    }
  }
  return { main: main || null, prs }
}
const stale = () => staleReasons(train, liveState())

/**
 * The backend suite at `sha` through the sentinel's admission (one window,
 * -j 1). While the request still waits for its window it holds every lane's
 * builds, so it cancels itself (SIGINT, which the admission script turns into
 * its own cleanup) once the train is stale or it has waited too long.
 */
/** A cancelled request: renamed, and its state file says so (no phantom waiter). */
function markCancelled(request, result, reason) {
  if (existsSync(request)) renameSync(request, `${request}.cancelled`)
  if (existsSync(result)) {
    const state = JSON.parse(readFileSync(result, 'utf8'))
    if (state.status === 'waiting-for-exclusive-admission' || state.status === 'blocked') {
      writeFileSync(
        result,
        `${JSON.stringify({ ...state, status: 'cancelled', cancelled: reason }, null, 2)}\n`
      )
    }
  }
}

function admission(sha, id) {
  return new Promise((resolveRun) => {
    const requests = path.join(sentinel, 'backend-requests')
    const request = path.join(requests, `${id}.json`)
    const result = path.join(requests, `${id}-result.json`)
    // The admission refuses a binary cargo calls fresh in a shared target (a
    // bisect can land on a tree this target built before): touching the
    // backend's root module forces the link without dirtying git.
    const now = new Date()
    utimesSync(path.join(worktree, 'crates/videorc-backend/src/main.rs'), now, now)
    writeFileSync(
      request,
      `${JSON.stringify({ id, lane: 'merge-train', worktree, sha, target_dir: target, notify: [], filters: [] }, null, 2)}\n`
    )
    const out = openSync(path.join(requests, `${id}.out`), 'w')
    const child = spawn('python3', [path.join(sentinel, 'backend-tests.py'), request], {
      cwd: sentinel,
      stdio: ['ignore', out, out]
    })
    Object.assign(active, { child, group: false, request, result })
    const startedAt = Date.now()
    let cancelReason = null
    const watch = setInterval(() => {
      const status = existsSync(result)
        ? JSON.parse(readFileSync(result, 'utf8')).status
        : 'missing'
      const reason = admissionCancelReason({
        status,
        waitedMs: Date.now() - startedAt,
        maxWaitMs,
        stale: stale()
      })
      if (reason && !cancelReason) {
        cancelReason = reason
        log(`admission ${id} cancels itself: ${reason}`)
        child.kill('SIGINT')
      }
    }, 30_000)
    child.once('exit', () => {
      clearInterval(watch)
      Object.assign(active, { child: null, request: null, result: null })
      closeSync(out)
      if (cancelReason) markCancelled(request, result, cancelReason)
      const status = existsSync(result)
        ? JSON.parse(readFileSync(result, 'utf8')).status
        : 'missing'
      resolveRun({ green: !cancelReason && status === 'green', status, result, cancelReason })
    })
  })
}

/** Stacks `prs` on `main` in the train worktree; returns the stacked and the conflicting. */
function stackOn(main, prs) {
  git(['-C', worktree, 'checkout', '-q', '-f', '--detach', main])
  git(['-C', worktree, 'clean', '-fdq'])
  const stacked = []
  const conflicts = []
  for (const pr of prs) {
    // The exact head GitHub reported: a head that moved since is not proven.
    const ref = `refs/merge-train/${pr.number}`
    git(['fetch', '-q', 'origin', `+refs/pull/${pr.number}/head:${ref}`], { allowFail: true })
    const fetched = git(['rev-parse', '--verify', '-q', ref], { allowFail: true }).stdout.trim()
    if (fetched !== pr.head) {
      conflicts.push({
        pr,
        reason: `its head moved to ${fetched.slice(0, 9) || 'nothing'} while the train ran`
      })
      continue
    }
    const merged = git(
      [
        '-C',
        worktree,
        '-c',
        'rerere.enabled=false',
        '-c',
        'user.name=merge-train',
        '-c',
        'user.email=merge-train@localhost',
        'merge',
        '-q',
        '--no-ff',
        '--no-edit',
        '-m',
        `train: #${pr.number}@${pr.head.slice(0, 9)}`,
        pr.head
      ],
      { allowFail: true }
    )
    if (merged.status === 0) {
      stacked.push(pr)
    } else {
      git(['-C', worktree, 'merge', '--abort'], { allowFail: true })
      conflicts.push({ pr, reason: 'conflicts with the PRs before it on main' })
    }
  }
  return { stacked, conflicts, sha: git(['-C', worktree, 'rev-parse', 'HEAD']).stdout.trim() }
}

function manifests() {
  const root = readFileSync(path.join(worktree, 'Cargo.toml'), 'utf8')
  const members = [
    ...(/members\s*=\s*\[([^\]]*)\]/.exec(root)?.[1] ?? '').matchAll(/"([^"]+)"/g)
  ].map((m) => m[1])
  return members.map((dir) => ({
    dir,
    text: readFileSync(path.join(worktree, dir, 'Cargo.toml'), 'utf8')
  }))
}

/** The crates a stack touches and affects (its gate plan's input). */
function stackCrates(prs) {
  const files = [...new Set(prs.flatMap((pr) => pr.files))]
  return affectedCrates(files, workspaceCrates(manifests()))
}

/**
 * The gate on the worktree's current tree. `crates` is always the full
 * stack's, so a bisect try (or main alone) runs exactly the same steps.
 */
async function gate(crates, label) {
  const steps = gatePlan(crates, { windows: windowsToolchain })
  const sha = git(['-C', worktree, 'rev-parse', 'HEAD']).stdout.trim()
  const ran = []
  for (const [index, step] of steps.entries()) {
    const staleNow = stale()
    if (staleNow.length) {
      return {
        green: false,
        cancelled: `the train went stale: ${staleNow.join('; ')}`,
        ran,
        crates
      }
    }
    log(`${label}: ${step.name}`)
    let ok
    if (step.admission) {
      const verdict = await admission(sha, `train-${stamp}-${label}`.replace(/[^\w-]/g, '-'))
      if (verdict.cancelReason)
        return { green: false, cancelled: verdict.cancelReason, ran, crates }
      ok = verdict.green
      if (!ok) log(`${label}: admission ${verdict.status} (${verdict.result})`)
    } else {
      ok = await cargoStep(
        step,
        path.join(evidence, `${label}-${index}-${step.name.replace(/\W+/g, '-')}.log`)
      )
    }
    if (!ok) return { green: false, failedStep: step.name, ran, crates }
    ran.push(step.name)
  }
  // The last step (an admitted backend run goes to its end) may have outlived
  // the base or a head: then it proves nothing.
  const staleAfter = stale()
  if (staleAfter.length) {
    return {
      green: false,
      cancelled: `the train went stale: ${staleAfter.join('; ')}`,
      ran,
      crates
    }
  }
  return { green: true, ran, crates }
}

/** Whether `cargo xwin` is here (the Windows clippy step runs only then). */
const windowsToolchain =
  spawnSync('cargo', ['xwin', '--version'], { encoding: 'utf8' }).status === 0

/** One train at a time: the worktree and the target are shared. */
const lockPath = `${worktree}.lock`
function takeLock() {
  try {
    mkdirSync(lockPath)
  } catch {
    const owner = Number(readFileSync(path.join(lockPath, 'pid'), 'utf8').trim())
    let alive = false
    try {
      process.kill(owner, 0)
      alive = true
    } catch {
      alive = false
    }
    if (alive) throw new Error(`another train (pid ${owner}) holds ${lockPath}`)
    log(`taking over a stale train lock (pid ${owner} is gone)`)
  }
  writeFileSync(path.join(lockPath, 'pid'), `${process.pid}\n`)
}
function releaseLock() {
  try {
    if (readFileSync(path.join(lockPath, 'pid'), 'utf8').trim() === String(process.pid)) {
      rmSync(lockPath, { recursive: true, force: true })
    }
  } catch {
    // Not ours, or gone.
  }
}

/** A stopped train stops what it started and leaves no waiting request. */
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, () => {
    log(`${signal}: stopping`)
    const { child, group, request, result } = active
    if (child) {
      try {
        if (group) process.kill(-child.pid, 'SIGINT')
        else child.kill('SIGINT')
      } catch {
        // Already gone.
      }
    }
    if (request) markCancelled(request, result, `the train got ${signal}`)
    releaseLock()
    process.exit(130)
  })
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  takeLock()
  git(['fetch', '-q', 'origin', 'main'])
  const base = git(['rev-parse', 'origin/main']).stdout.trim()
  log(`main ${base.slice(0, 9)}; evidence ${evidence}`)

  const entries = queueEntries(readFileSync(queuePath, 'utf8'))
  const open = new Set(
    gh(['pr', 'list', '--state', 'open', '--limit', '300', '--json', 'number']).map(
      (pr) => pr.number
    )
  )
  const candidates = options.prs
    ? options.prs.map((pr) => entries.find((entry) => entry.pr === pr) ?? { pr, lines: [] })
    : entries.filter((entry) => open.has(entry.pr))
  const ready = []
  const report = { main: base, candidates: [] }
  for (const entry of candidates) {
    let pr
    try {
      pr = githubPr(entry.pr)
    } catch (error) {
      report.candidates.push({
        pr: entry.pr,
        ready: false,
        reasons: [`gh: ${error.message.slice(0, 120)}`]
      })
      continue
    }
    if (pr.state !== 'OPEN') continue
    const verdict = readiness(pr, entry.lines)
    report.candidates.push({ pr: pr.number, head: pr.head, ...verdict })
    if (verdict.ready) ready.push(pr)
    else if (!verdict.reasons.includes('touches no Rust (not the train’s)'))
      log(`not ready #${pr.number}: ${verdict.reasons.join('; ')}`)
  }
  log(`ready: ${ready.map((pr) => `#${pr.number}`).join(' ') || 'none'}`)

  if (!existsSync(worktree)) git(['worktree', 'add', '-q', '--detach', worktree, base])
  const { stacked, conflicts } = stackOn(base, ready)
  train.base = base
  train.stack = stacked
  const dropped = [...conflicts]
  for (const { pr } of conflicts) log(`conflict: dropped #${pr.number}`)

  if (options.plan) {
    const files = [...new Set(stacked.flatMap((pr) => pr.files))]
    const crates = affectedCrates(files, workspaceCrates(manifests()))
    log(`stack: ${stacked.map((pr) => `#${pr.number}@${pr.head.slice(0, 9)}`).join(' ') || 'none'}`)
    log(
      `crates: touched ${crates.touched.join(' ') || 'none'}; affected ${crates.affected.join(' ') || 'none'}`
    )
    for (const step of gatePlan(crates, { windows: windowsToolchain }))
      log(`would run: ${step.admission ? step.name : step.argv.join(' ')}`)
    writeFileSync(
      path.join(evidence, 'report.json'),
      `${JSON.stringify({ ...report, stacked: stacked.map((pr) => pr.number), dropped }, null, 2)}\n`
    )
    return
  }

  let result
  if (stacked.length === 0) {
    result = { main: base, stack: [], verdict: 'GREEN', dropped, ran: [], evidence }
  } else {
    const crates = stackCrates(stacked)
    const first = await gate(crates, 'train')
    if (first.cancelled) {
      result = {
        main: base,
        stack: stacked,
        verdict: 'CANCELLED',
        cancelReason: first.cancelled,
        dropped,
        ran: first.ran
      }
    } else if (first.green) {
      result = {
        main: base,
        stack: stacked,
        verdict: 'GREEN',
        dropped,
        ran: first.ran,
        crates: first.crates
      }
    } else {
      log(`RED at ${first.failedStep}; bisecting from the end`)
      result = {
        main: base,
        stack: stacked,
        verdict: 'RED',
        failedStep: first.failedStep,
        dropped,
        ran: first.ran
      }
      for (const smaller of bisectStacks(stacked, options.maxDrops)) {
        const restacked = stackOn(base, smaller)
        // Staleness follows the stack being proven, not the PRs dropped from it.
        train.stack = smaller
        if (restacked.stacked.length !== smaller.length) {
          log(`bisect: the smaller stack no longer stacks cleanly; stopping`)
          break
        }
        const tried = await gate(crates, `drop-${stacked.length - smaller.length}`)
        if (tried.cancelled) {
          result = {
            ...result,
            verdict: 'CANCELLED',
            cancelReason: `while bisecting: ${tried.cancelled}`
          }
          break
        }
        if (!tried.green && smaller.length === 0) {
          log(`main ${base.slice(0, 9)} alone is RED at ${tried.failedStep}`)
          if (tried.failedStep === first.failedStep) result.mainRed = true
          break
        }
        if (tried.green) {
          const culprit = stacked[smaller.length]
          const after = stacked.slice(smaller.length + 1)
          result = {
            main: base,
            stack: smaller,
            verdict: 'GREEN',
            dropped: [
              ...dropped,
              { pr: culprit, reason: `culprit: RED at ${first.failedStep} with it on top` },
              ...after.map((pr) => ({ pr, reason: 'after the culprit; ride the next train' }))
            ],
            ran: tried.ran
          }
          break
        }
      }
      if (result.verdict === 'RED') result.culprit = null
    }
  }
  result.evidence = evidence
  result.notRun = [
    'the launch check',
    'release-profile clippy',
    'Linux compiles',
    ...(windowsToolchain ? [] : ['the Windows clippy (no cargo xwin here)'])
  ]
  const line = trainLine(result)
  writeFileSync(
    path.join(evidence, 'report.json'),
    `${JSON.stringify({ ...report, result: { ...result, line } }, null, 2)}\n`
  )
  console.log(line)
  if (options.write) appendFileSync(queuePath, `${line}\n`)
  process.exitCode = result.verdict === 'GREEN' ? 0 : result.verdict === 'CANCELLED' ? 3 : 1
}

main()
  .catch((error) => {
    log(`ERROR ${error.stack ?? error}`)
    process.exitCode = 2
  })
  .finally(releaseLock)
