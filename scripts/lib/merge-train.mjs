// Plan 260 slice A4 (review 2026-11-28): the merge train. One builder proves
// the queue's ready Rust PRs stacked in queue order on current main, once, and
// the steward merges exactly those heads in that order without re-proving.
// This module is pure (queue parsing, readiness, the gate plan, the bisect, the
// TRAIN line); `scripts/merge-train.mjs` does the git, gh and cargo work.

/** A PR reference that starts a queue line: `- TheOrcDev/videorc#N` or `- #N`. */
const SUBJECT = /^\s*-\s+(?:TheOrcDev\/videorc)?#(\d{2,6})\b/
const SHA = '[0-9a-f]{7,40}'

/**
 * Every queue line grouped by the PR it is about (the PR named at its start),
 * in the order each PR first appears: the queue's merge order.
 */
export function queueEntries(text) {
  const entries = new Map()
  for (const [index, line] of text.split('\n').entries()) {
    const match = SUBJECT.exec(line)
    if (!match) continue
    const pr = Number(match[1])
    if (!entries.has(pr)) entries.set(pr, { pr, firstLine: index + 1, lines: [] })
    entries.get(pr).lines.push(line)
  }
  return [...entries.values()].sort((left, right) => left.firstLine - right.firstLine)
}

/**
 * Whether one HOLD-bearing line lifts the hold: it says the hold *was*
 * lifted ("HOLD lifted", "lifted by G8egz"), not that it will be ("until the
 * coordinator lifts it", "until lifted").
 */
export function liftsHold(line) {
  return (
    /\blifted\b/i.test(line) &&
    !/\b(until|till|once|when|unless|after|before)\s+(it\s+(is|was)\s+|is\s+)?lifted\b/i.test(line)
  )
}

/** The markers a PR's queue lines carry (the lines in the queue's order). */
export function queueMarkers(lines) {
  const text = lines.join('\n')
  const shas = (pattern) => [...text.matchAll(pattern)].map((match) => match[1].toLowerCase())
  // The last line that mentions HOLD decides: a newer HOLD binds again after
  // an older lift.
  const lastHold = lines.filter((line) => /\bHOLD\b/.test(line)).at(-1)
  return {
    localGreen: shas(new RegExp(`LOCAL-GREEN\\s+(${SHA})`, 'gi')),
    reviewed: [...text.matchAll(new RegExp(`REVIEWED\\s+(${SHA})\\s+by\\s+([\\w:-]+)`, 'gi'))].map(
      (match) => ({ sha: match[1].toLowerCase(), by: match[2] })
    ),
    held: lastHold !== undefined && !liftsHold(lastHold),
    doNotMerge: /\bdo not merge\b/i.test(text),
    // The lanes write "needs REVIEWED" on lines whose surface paths alone do
    // not show (a token written by an unremarkable file, say).
    asksForReview: /\bneeds?\s+(a\s+)?(REVIEWED|second reader)\b|\bshipping[- ]surface\b/i.test(
      text
    )
  }
}

const matches = (sha, head) => sha.length >= 7 && head.toLowerCase().startsWith(sha)

/** Files that make a PR Rust: sources, manifests, the lock, build scripts' patches. */
export function touchesRust(files) {
  return files.some((file) => /\.rs$|(^|\/)Cargo\.(toml|lock)$|^patches\/[^/]+\//.test(file))
}

/**
 * Why a PR is a shipping surface (steward rule 3: it needs a second reader),
 * or null. The updater and bridge, installers and packaging, signing and
 * entitlements, release scripts, auth and token paths, the resource
 * authority, workflows, and anything that runs downloaded code.
 */
export function shippingSurface(files) {
  const rules = [
    [/^\.github\/workflows\//, 'a workflow'],
    [/updater|update[-_]feed|update[-_]bridge/i, 'the updater'],
    [
      /(^|\/)(package|sign|dmg|notar)[-\w]*\.(mjs|cjs|js|ts)$|electron-builder|installer|nsis/i,
      'packaging or signing'
    ],
    [/entitlements/i, 'entitlements'],
    [/(^|\/)release[-\w]*\.(mjs|cjs|js|ts|yml)$|^scripts\/lib\/release-/i, 'a release script'],
    [
      /resource_authority|resources\/capability\.rs|resource-capabilities\.ts/,
      'the resource authority'
    ],
    [
      /(^|\/)[\w-]*(auth|oauth|token|secret|keychain|credential)[\w-]*\.(rs|ts|mjs)$/i,
      'an auth or token path'
    ],
    [/^patches\/|(^|\/)build\.rs$/, 'code run at build time']
  ]
  for (const file of files) {
    for (const [pattern, reason] of rules) {
      if (pattern.test(file)) return `${reason} (${file})`
    }
  }
  return null
}

/**
 * Whether one PR may ride the train, from GitHub's view (`pr`: number, head,
 * isDraft, state, mergeable, files, failedChecks) and its queue lines. Returns
 * `{ ready, reasons }`; a PR that is not Rust is simply not this train's.
 */
export function readiness(pr, lines) {
  const reasons = []
  const markers = queueMarkers(lines)
  if (pr.state && pr.state !== 'OPEN') reasons.push(`is ${pr.state.toLowerCase()}`)
  if (pr.isDraft) reasons.push('is a draft')
  if (!touchesRust(pr.files)) reasons.push('touches no Rust (not the train’s)')
  if (pr.mergeable === 'CONFLICTING') reasons.push('conflicts with main on GitHub')
  if (!markers.localGreen.some((sha) => matches(sha, pr.head))) {
    reasons.push(
      markers.localGreen.length
        ? `LOCAL-GREEN is for ${markers.localGreen.join(', ')}, not the head ${pr.head.slice(0, 9)}`
        : 'has no LOCAL-GREEN'
    )
  }
  if (markers.held) reasons.push('is on HOLD')
  if (markers.doNotMerge) reasons.push('says "do not merge"')
  const surface =
    shippingSurface(pr.files) ??
    (pr.diff ? contentSurface(pr.diff) : null) ??
    (markers.asksForReview ? 'its queue line asks for a second reader' : null)
  if (surface && !markers.reviewed.some((review) => matches(review.sha, pr.head))) {
    reasons.push(`is a shipping surface (${surface}) with no REVIEWED at the head`)
  }
  for (const check of pr.failedChecks ?? [])
    reasons.push(`has a failed check at the head: ${check}`)
  return { ready: reasons.length === 0, reasons, surface }
}

/** `[{ dir, name, deps }]` from the workspace members' Cargo.toml texts. */
export function workspaceCrates(manifests) {
  const names = manifests.map(({ dir, text }) => ({
    dir: dir.replace(/\/$/, ''),
    name: /^name\s*=\s*"([^"]+)"/m.exec(text)?.[1]
  }))
  const known = new Set(names.map((crate) => crate.name))
  return manifests.map(({ text }, index) => {
    const deps = new Set()
    for (const match of text.matchAll(/^([A-Za-z0-9_-]+)\s*=/gm)) {
      if (known.has(match[1]) && match[1] !== names[index].name) deps.add(match[1])
    }
    for (const match of text.matchAll(/package\s*=\s*"([^"]+)"/g)) {
      if (known.has(match[1])) deps.add(match[1])
    }
    return { ...names[index], deps: [...deps] }
  })
}

/**
 * The workspace crates the files touch, and every crate that depends on
 * them. A root manifest, the lock or a patch touches all of them.
 */
export function affectedCrates(files, crates) {
  const everything = files.some((file) =>
    /^(Cargo\.(toml|lock)|rust-toolchain\.toml)$|^patches\//.test(file)
  )
  const touched = new Set(
    everything
      ? crates.map((crate) => crate.name)
      : crates
          .filter((crate) => files.some((file) => file.startsWith(`${crate.dir}/`)))
          .map((crate) => crate.name)
  )
  const affected = new Set(touched)
  for (let grew = true; grew; ) {
    grew = false
    for (const crate of crates) {
      if (!affected.has(crate.name) && crate.deps.some((dep) => affected.has(dep))) {
        affected.add(crate.name)
        grew = true
      }
    }
  }
  return { touched: [...touched].sort(), affected: [...affected].sort() }
}

/** The crates CI's Plan 260 steps leave out (they have their own). */
export const OUTSIDE_PLAN_260 = Object.freeze([
  'videorc-backend',
  'videorc-native-preview-addon',
  'videorc-wer-helper'
])

/**
 * The train's gate, once, for the stacked tree: each step's argv (run through
 * the build slot by the caller) or the backend admission.
 */
export function gatePlan({ affected }, { windows = false } = {}) {
  const exclude = OUTSIDE_PLAN_260.flatMap((name) => ['--exclude', name])
  const steps = [
    { name: 'fmt', argv: ['cargo', 'fmt', '--check', '--all'] },
    {
      name: 'Plan 260 clippy',
      argv: ['cargo', 'clippy', '--workspace', ...exclude, '--all-targets', '--', '-D', 'warnings']
    }
  ]
  const backend = affected.includes('videorc-backend')
  if (backend) {
    steps.push({
      name: 'backend clippy',
      argv: ['cargo', 'clippy', '-p', 'videorc-backend', '--all-targets', '--', '-D', 'warnings']
    })
  }
  // The dependents too: an app-core change that breaks videorc-app's tests is
  // caught only if they run.
  const tested = affected.filter((name) => !OUTSIDE_PLAN_260.includes(name))
  if (tested.length) {
    steps.push({
      name: `tests ${tested.join(' ')}`,
      argv: ['cargo', 'test', ...tested.flatMap((name) => ['-p', name])]
    })
  }
  steps.push({ name: 'GPUI build', argv: ['cargo', 'build', '-p', 'videorc-app'] })
  if (windows) {
    // CI's Windows Plan 260 clippy, cross-checked here (`pnpm check:windows`'s
    // toolchain): a Windows-only dead_code or cfg break otherwise merges
    // unseen while Actions is down.
    steps.push({
      name: 'Windows Plan 260 clippy (xwin)',
      argv: [
        'cargo',
        'xwin',
        'clippy',
        '--target',
        'x86_64-pc-windows-msvc',
        '--workspace',
        ...exclude,
        '--all-targets',
        '--',
        '-D',
        'warnings'
      ],
      env: { XWIN_ACCEPT_LICENSE: '1' },
      prependPath: '/opt/homebrew/opt/llvm/bin'
    })
  }
  if (backend) steps.push({ name: 'backend tests (sentinel admission)', admission: true })
  return steps
}

/**
 * The stacks to try after a RED one: drop PRs from the end, one at a time, at
 * most `maxDrops` times, down to main alone. The first GREEN stack names the
 * PR dropped last as the culprit; main alone RED means main is red there.
 * Every try runs the full stack's gate plan.
 */
export function bisectStacks(stack, maxDrops = 3) {
  const stacks = []
  for (let drop = 1; drop <= Math.min(maxDrops, stack.length); drop += 1) {
    stacks.push(stack.slice(0, stack.length - drop))
  }
  return stacks
}

/**
 * Why a running train no longer proves anything: main moved, or a stacked
 * PR's head moved or it merged or closed. `live`: `{ main, prs: Map(number,
 * { head, state }) }`.
 */
export function staleReasons({ base, stack }, live) {
  const reasons = []
  // Fail closed: what cannot be read cannot be shown unchanged.
  if (!live.main) reasons.push('main could not be read from GitHub')
  else if (live.main !== base) {
    reasons.push(`main moved from ${base.slice(0, 9)} to ${live.main.slice(0, 9)}`)
  }
  for (const pr of stack) {
    const now = live.prs?.get(pr.number)
    if (!now || now.error) reasons.push(`#${pr.number} could not be read from GitHub`)
    else if (now.state && now.state !== 'OPEN')
      reasons.push(`#${pr.number} is ${now.state.toLowerCase()}`)
    else if (now.head !== pr.head) {
      reasons.push(`#${pr.number}'s head moved to ${String(now.head).slice(0, 9)}`)
    }
  }
  return reasons
}

/** The longest a train's backend request may wait for its admission window. */
export const ADMISSION_MAX_WAIT_MS = 30 * 60 * 1000

/**
 * Whether a train's backend request cancels itself: only while it still
 * waits for its window (it then holds every lane's builds, which yield to a
 * waiting admission), when it has waited too long or the train went stale.
 * Once admitted it runs to its end; a stale verdict is then discarded.
 */
export function admissionCancelReason({
  status,
  waitedMs,
  maxWaitMs = ADMISSION_MAX_WAIT_MS,
  stale = []
}) {
  if (status !== 'waiting-for-exclusive-admission' && status !== 'missing') return null
  if (stale.length) return `the train went stale: ${stale.join('; ')}`
  if (waitedMs > maxWaitMs)
    return `it waited ${Math.round(waitedMs / 60000)} min for the admission window (limit ${Math.round(maxWaitMs / 60000)})`
  return null
}

const ref = (pr) => `#${pr.number}@${pr.head.slice(0, 9)}`

/**
 * The one queue line. `result`: `{ main, stack, verdict: 'GREEN' | 'RED',
 * failedStep, culprit, dropped: [{pr, reason}], ran, notRun, evidence }`.
 */
export function trainLine(result) {
  const head = `TRAIN ${result.main.slice(0, 9)} + ${result.stack.map(ref).join(' ') || '(none)'}`
  const parts = [`${head}: ${result.verdict}`]
  if (result.verdict === 'CANCELLED') {
    parts[0] += ` (${result.cancelReason}); not a proof, the steward merges nothing from it`
  }
  if (result.verdict === 'RED') {
    parts[0] += ` at ${result.failedStep}`
    parts.push(
      result.mainRed
        ? `main ${result.main.slice(0, 9)} alone is RED there too: the stack is not the cause, fix main first`
        : 'no culprit within the drops'
    )
  }
  for (const { pr, reason } of result.dropped ?? []) parts.push(`dropped ${ref(pr)} (${reason})`)
  if (result.verdict === 'GREEN' && result.stack.length) {
    parts.push(
      `the steward may merge exactly these heads in this order, starting from main ${result.main.slice(0, 9)} with nothing else merged in between`
    )
  }
  if (result.ran?.length) parts.push(`ran: ${result.ran.join(', ')}`)
  if (result.notRun?.length) parts.push(`not run: ${result.notRun.join(', ')}`)
  if (result.evidence) parts.push(`evidence ${result.evidence}`)
  return `- ${parts.join('; ')}.`
}

/**
 * The checks at a head that block the train (steward rule 1): a check run
 * that FAILED or TIMED_OUT, a status that is FAILURE or ERROR. Not a
 * STARTUP_FAILURE (GitHub Actions itself was down), a cancelled or skipped
 * one: those prove nothing either way. Returns the blocking names.
 */
export function blockingChecks(rollup = []) {
  const blocking = new Set(['FAILURE', 'TIMED_OUT', 'ACTION_REQUIRED', 'ERROR'])
  return rollup
    .filter((check) => blocking.has(check.conclusion || check.state || ''))
    .map((check) => check.name ?? check.context)
}

/** A number option, or a thrown error: a NaN must never switch a guard off. */
export function numberOption(name, raw, { min = 0, integer = false } = {}) {
  const value = Number(raw)
  if (raw === undefined || raw === '' || !Number.isFinite(value) || value < min) {
    throw new Error(`${name} must be a number >= ${min}, not ${JSON.stringify(raw)}`)
  }
  if (integer && !Number.isInteger(value)) throw new Error(`${name} must be a whole number`)
  return value
}

/** Token-handling and security code, as it reads in a diff (G77uq: #2655). */
const SECURITY_CONTENT =
  /\b(admin[_-]?token|access[_-]?token|refresh[_-]?token|bearer|authorization|api[_-]?key|client[_-]?secret|secret[_-]?key|password|credentials?|keychain|hmac|private[_-]?key|codesign|notari[sz]e|entitlement|set_permissions|0o600|rendezvous)\b/i

/**
 * Why a PR's diff is a shipping surface by its content, or null: the first
 * added line (not a comment-only line) that handles tokens, secrets,
 * signatures or permissions, with its file. Paths alone miss a token written
 * by an unremarkable file.
 */
export function contentSurface(diff) {
  let file = null
  for (const line of String(diff).split('\n')) {
    const header = /^\+\+\+ b\/(.+)$/.exec(line)
    if (header) {
      file = header[1]
      continue
    }
    if (!line.startsWith('+') || line.startsWith('+++')) continue
    const code = line.slice(1).trim()
    if (/^(\/\/|#|\*|\/\*)/.test(code)) continue
    const match = SECURITY_CONTENT.exec(code)
    if (match) return `${match[1]} in ${file ?? 'the diff'}`
  }
  return null
}
