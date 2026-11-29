import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import {
  admissionCancelReason,
  affectedCrates,
  bisectStacks,
  blockingChecks,
  contentSurface,
  liftsHold,
  numberOption,
  gatePlan,
  queueEntries,
  queueMarkers,
  readiness,
  shippingSurface,
  staleReasons,
  touchesRust,
  trainLine,
  workspaceCrates
} from './merge-train.mjs'

const HEAD = 'c32222cdd4e5f60718293a4b5c6d7e8f90a1b2c3'

const QUEUE = `# Plan 260 merge queue
## MERGE QUEUE
- TheOrcDev/videorc#2636 (scene hold): LOCAL-GREEN c32222cdd: fmt, clippy. REVIEWED c32222cdd by G1t9d.
- TheOrcDev/videorc#2601 (room): HOLD (G8egz: needs a room run). LOCAL-GREEN fa7a8a117.
- MAIN-GATE a5c66dd9f: GREEN (mentions #2636 and #2601, but is about neither).
- TheOrcDev/videorc-ui#112 READY (the kit's PR, not this repo).
- #2630 updater nits: LOCAL-GREEN 990a2add9
- TheOrcDev/videorc#2601 HOLD lifted by G8egz.
- TheOrcDev/videorc#2636 a later note.
`

/** One GitHub PR as `scripts/merge-train.mjs` reads it. */
const pr = (overrides = {}) => ({
  number: 2636,
  head: HEAD,
  isDraft: false,
  state: 'OPEN',
  mergeable: 'MERGEABLE',
  files: ['apps/videorc/src/screens/scene/stage/mod.rs'],
  failedChecks: [],
  ...overrides
})

describe('the merge queue as the train reads it', () => {
  it('groups lines by the PR they start with, in first-seen order', () => {
    const entries = queueEntries(QUEUE)
    assert.deepEqual(
      entries.map((entry) => entry.pr),
      [2636, 2601, 2630]
    )
    assert.equal(entries[0].lines.length, 2)
    assert.equal(entries[1].lines.length, 2, 'a later line about the same PR joins it')
  })

  it('reads LOCAL-GREEN, REVIEWED, HOLD and its lift', () => {
    const [scene, room] = queueEntries(QUEUE)
    const markers = queueMarkers(scene.lines)
    assert.deepEqual(markers.localGreen, ['c32222cdd'])
    assert.deepEqual(markers.reviewed, [{ sha: 'c32222cdd', by: 'G1t9d' }])
    assert.equal(markers.held, false)
    assert.equal(queueMarkers(room.lines).held, false, 'a lifted HOLD no longer binds')
    assert.equal(queueMarkers([room.lines[0]]).held, true)
    assert.equal(queueMarkers(['- #1 needs REVIEWED re-marked']).reviewed.length, 0)
  })
})

describe('who rides the train', () => {
  const lines = queueEntries(QUEUE)[0].lines

  it('takes a ready Rust PR with LOCAL-GREEN at its head', () => {
    assert.deepEqual(readiness(pr(), lines), { ready: true, reasons: [], surface: null })
  })

  it('refuses a stale LOCAL-GREEN, a draft, a conflict and a failed check', () => {
    const verdict = readiness(
      pr({
        head: 'f'.repeat(40),
        isDraft: true,
        mergeable: 'CONFLICTING',
        failedChecks: ['Linux gates']
      }),
      lines
    )
    assert.equal(verdict.ready, false)
    assert.deepEqual(verdict.reasons, [
      'is a draft',
      'conflicts with main on GitHub',
      'LOCAL-GREEN is for c32222cdd, not the head fffffffff',
      'has a failed check at the head: Linux gates'
    ])
  })

  it('refuses a HOLD and a "do not merge"', () => {
    assert.match(
      readiness(pr(), ['- #2636 HOLD (G77uq: wait)', `- #2636 LOCAL-GREEN ${HEAD}`]).reasons[0],
      /HOLD/
    )
    assert.match(
      readiness(pr(), [`- #2636 LOCAL-GREEN ${HEAD}; do not merge until #2611`]).reasons[0],
      /do not merge/
    )
  })

  it('wants REVIEWED at the head for a shipping surface', () => {
    const files = ['crates/videorc-backend/src/resource_authority.rs']
    const unreviewed = readiness(pr({ files }), [`- #2636 LOCAL-GREEN ${HEAD}`])
    assert.match(unreviewed.reasons[0], /shipping surface \(the resource authority/)
    const stale = readiness(pr({ files }), [
      `- #2636 LOCAL-GREEN ${HEAD} REVIEWED 0123456 by G1t9d`
    ])
    assert.equal(stale.ready, false)
    assert.equal(readiness(pr({ files }), lines).ready, true)
  })

  it('leaves PRs that touch no Rust to the steward', () => {
    assert.ok(
      readiness(pr({ files: ['scripts/x.mjs'] }), lines).reasons.includes(
        'touches no Rust (not the train’s)'
      )
    )
    assert.equal(touchesRust(['Cargo.lock']), true)
    assert.equal(touchesRust(['patches/webrtc-sys-build/src/lib.rs']), true)
    assert.equal(touchesRust(['plans/260-gpui-rewrite.md']), false)
  })

  it('names the shipping surfaces of steward rule 3', () => {
    for (const [file, reason] of [
      ['.github/workflows/linux.yml', /workflow/],
      ['crates/videorc-updater/src/lib.rs', /updater/],
      ['apps/desktop/src/main/updater-bridge.ts', /updater/],
      ['scripts/package-gpui-macos.mjs', /packaging/],
      ['config/entitlements.mac.plist', /entitlements/],
      ['scripts/lib/release-upload-s3.mjs', /release script/],
      ['crates/videorc-backend/src/oauth_tokens.rs', /auth or token/],
      ['patches/webrtc-sys-build/src/lib.rs', /build time/],
      ['crates/videorc-backend/build.rs', /build time/]
    ]) {
      assert.match(shippingSurface([file]) ?? 'none', reason, file)
    }
    assert.equal(shippingSurface(['apps/videorc/src/screens/scene/stage/mod.rs']), null)
  })
})

const CRATES = workspaceCrates([
  {
    dir: 'crates/videorc-protocol',
    text: 'name = "videorc-protocol"\n[dependencies]\nserde = "1"\n'
  },
  {
    dir: 'crates/videorc-app-core',
    text: 'name = "videorc-app-core"\n[dependencies]\nvideorc-protocol = { workspace = true }\n'
  },
  {
    dir: 'crates/videorc-backend',
    text: 'name = "videorc-backend"\n[dependencies]\nvideorc-protocol = { path = "../videorc-protocol" }\n'
  },
  {
    dir: 'apps/videorc',
    text: 'name = "videorc-app"\n[dependencies]\ncore = { package = "videorc-app-core", path = "x" }\n'
  }
])

describe('the gate the stack gets', () => {
  it('reads the workspace graph from the manifests', () => {
    assert.deepEqual(
      CRATES.map((crate) => [crate.name, crate.deps]),
      [
        ['videorc-protocol', []],
        ['videorc-app-core', ['videorc-protocol']],
        ['videorc-backend', ['videorc-protocol']],
        ['videorc-app', ['videorc-app-core']]
      ]
    )
  })

  it('an app-only change: Plan 260 clippy, its tests, the GPUI build, no backend', () => {
    const crates = affectedCrates(['apps/videorc/src/main.rs'], CRATES)
    assert.deepEqual(crates, { touched: ['videorc-app'], affected: ['videorc-app'] })
    assert.deepEqual(
      gatePlan(crates).map((step) => step.name),
      ['fmt', 'Plan 260 clippy', 'tests videorc-app', 'GPUI build']
    )
  })

  it('a protocol change reaches the backend through its dependents', () => {
    const crates = affectedCrates(['crates/videorc-protocol/src/lib.rs'], CRATES)
    assert.deepEqual(crates.affected, [
      'videorc-app',
      'videorc-app-core',
      'videorc-backend',
      'videorc-protocol'
    ])
    const steps = gatePlan(crates)
    assert.deepEqual(
      steps.map((step) => step.name),
      [
        'fmt',
        'Plan 260 clippy',
        'backend clippy',
        'tests videorc-app videorc-app-core videorc-protocol',
        'GPUI build',
        'backend tests (sentinel admission)'
      ]
    )
    assert.equal(steps.at(-1).admission, true)
  })

  it('the lock or a patch touches every crate; backend tests only through the admission', () => {
    const crates = affectedCrates(['Cargo.lock'], CRATES)
    assert.equal(crates.touched.length, 4)
    const tests = gatePlan(crates).find((step) => step.name.startsWith('tests '))
    assert.ok(!tests.argv.includes('videorc-backend'))
    assert.deepEqual(gatePlan(crates)[1].argv.slice(0, 3), ['cargo', 'clippy', '--workspace'])
  })
})

describe('the bisect and the line', () => {
  const a = pr({ number: 1, head: 'a'.repeat(40) })
  const b = pr({ number: 2, head: 'b'.repeat(40) })
  const c = pr({ number: 3, head: 'c'.repeat(40) })
  const d = pr({ number: 4, head: 'd'.repeat(40) })

  it('drops from the end, one at a time, at most three times, down to main alone', () => {
    assert.deepEqual(
      bisectStacks([a, b, c, d]).map((stack) => stack.map((p) => p.number)),
      [[1, 2, 3], [1, 2], [1]]
    )
    assert.deepEqual(
      bisectStacks([a, b], 3).map((stack) => stack.length),
      [1, 0]
    )
    assert.deepEqual(bisectStacks([a]), [[]], 'a train of one tries main alone')
  })

  it('writes one GREEN line with the exact heads, in order', () => {
    const line = trainLine({
      main: 'e'.repeat(40),
      stack: [a, b],
      verdict: 'GREEN',
      dropped: [{ pr: c, reason: 'culprit: RED at backend clippy with it on top' }],
      ran: ['fmt', 'GPUI build'],
      notRun: ['the launch check'],
      evidence: '/x'
    })
    assert.equal(
      line,
      '- TRAIN eeeeeeeee + #1@aaaaaaaaa #2@bbbbbbbbb: GREEN; dropped #3@ccccccccc (culprit: RED at backend clippy with it on top); the steward may merge exactly these heads in this order, starting from main eeeeeeeee with nothing else merged in between; ran: fmt, GPUI build; not run: the launch check; evidence /x.'
    )
    assert.ok(!/—/.test(line), 'no em dash (the queue is read by the em-dash gate’s readers)')
  })

  it('says main is red when main alone fails the same step (tonight’s #2629 and #2631)', () => {
    assert.match(
      trainLine({
        main: 'e'.repeat(40),
        stack: [a],
        verdict: 'RED',
        failedStep: 'tests videorc-app-core',
        mainRed: true
      }),
      /: RED at tests videorc-app-core; main eeeeeeeee alone is RED there too: the stack is not the cause, fix main first\.$/
    )
  })

  it('writes RED with no culprit when the drops ran out', () => {
    assert.match(
      trainLine({
        main: 'e'.repeat(40),
        stack: [a, b],
        verdict: 'RED',
        failedStep: 'fmt',
        culprit: null
      }),
      /^- TRAIN eeeeeeeee \+ #1@aaaaaaaaa #2@bbbbbbbbb: RED at fmt; no culprit within the drops\.$/
    )
  })
})

describe('a train that went stale cancels itself (coordinator 11-29)', () => {
  const a = pr({ number: 1, head: 'a'.repeat(40) })
  const b = pr({ number: 2, head: 'b'.repeat(40) })
  const base = 'e'.repeat(40)

  it('names main moving, a head moving and a PR merging', () => {
    const live = {
      main: 'f'.repeat(40),
      prs: new Map([
        [1, { head: 'c'.repeat(40), state: 'OPEN' }],
        [2, { head: b.head, state: 'MERGED' }]
      ])
    }
    assert.deepEqual(staleReasons({ base, stack: [a, b] }, live), [
      'main moved from eeeeeeeee to fffffffff',
      "#1's head moved to ccccccccc",
      '#2 is merged'
    ])
    assert.deepEqual(
      staleReasons(
        { base, stack: [a] },
        { main: base, prs: new Map([[1, { head: a.head, state: 'OPEN' }]]) }
      ),
      []
    )
  })

  it('cancels a waiting request after 30 minutes or when stale, never one already running', () => {
    const waiting = 'waiting-for-exclusive-admission'
    assert.equal(admissionCancelReason({ status: waiting, waitedMs: 29 * 60000 }), null)
    assert.match(
      admissionCancelReason({ status: waiting, waitedMs: 31 * 60000 }),
      /waited 31 min .*limit 30/
    )
    assert.match(
      admissionCancelReason({ status: waiting, waitedMs: 1000, stale: ['main moved'] }),
      /stale: main moved/
    )
    assert.equal(
      admissionCancelReason({ status: 'running', waitedMs: 90 * 60000, stale: ['main moved'] }),
      null
    )
  })

  it('writes a CANCELLED line that is not a proof', () => {
    assert.match(
      trainLine({ main: base, stack: [a], verdict: 'CANCELLED', cancelReason: 'main moved' }),
      /: CANCELLED \(main moved\); not a proof, the steward merges nothing from it\.$/
    )
  })
})

describe('the reviews of 21a6ac3dc (G1t9d, G77uq)', () => {
  it('lets the last HOLD line decide: a newer HOLD binds after an older lift', () => {
    assert.equal(queueMarkers(['- #1 HOLD (a: x)', '- #1 HOLD lifted by a']).held, false)
    assert.equal(
      queueMarkers(['- #1 HOLD (a: x)', '- #1 HOLD lifted by a', '- #1 HOLD (b: new reason)']).held,
      true
    )
  })

  it('never reads a future lift as a lift', () => {
    for (const line of [
      '- #1 HOLD (owner: wait until I lift this)',
      '- #1 HOLD until the coordinator lifts it',
      '- #1 HOLD (G8egz: until lifted)',
      '- #1 HOLD until it is lifted'
    ]) {
      assert.equal(liftsHold(line), false, line)
      assert.equal(queueMarkers([line]).held, true, line)
    }
    assert.equal(liftsHold('- #1 HOLD lifted by G8egz'), true)
    assert.equal(liftsHold('- #1 HOLD (G8egz: room run) LIFTED 03:10Z'), true)
  })

  it('wants REVIEWED when the queue line asks for it, whatever the paths', () => {
    const files = ['crates/videorc-backend/src/backend_rendezvous.rs']
    const verdict = readiness(pr({ files }), [
      `- #2636 LOCAL-GREEN ${HEAD}; needs REVIEWED (writes the admin token)`
    ])
    assert.equal(verdict.ready, false)
    assert.match(verdict.reasons[0], /queue line asks for a second reader/)
    assert.equal(
      readiness(pr({ files }), [
        `- #2636 LOCAL-GREEN ${HEAD}; Needs REVIEWED.`,
        `- #2636 REVIEWED ${HEAD.slice(0, 9)} by G1t9d`
      ]).ready,
      true
    )
  })

  it('blocks on failed and timed-out checks, not on a startup failure or a cancel', () => {
    assert.deepEqual(
      blockingChecks([
        { name: 'Linux gates', conclusion: 'FAILURE' },
        { name: 'Windows Rust', conclusion: 'TIMED_OUT' },
        { name: 'CI', conclusion: 'STARTUP_FAILURE' },
        { name: 'GPUI compile', conclusion: 'CANCELLED' },
        { name: 'skip twin', conclusion: 'SKIPPED' },
        { context: 'legacy status', state: 'ERROR' },
        { name: 'JS checks', conclusion: 'SUCCESS' }
      ]),
      ['Linux gates', 'Windows Rust', 'legacy status']
    )
  })

  it('refuses a NaN or negative number option instead of switching a guard off', () => {
    assert.equal(numberOption('--max-drops', '3', { integer: true }), 3)
    assert.equal(numberOption('--max-drops', '0', { integer: true }), 0)
    for (const raw of ['three', '', undefined, '-1', '1.5']) {
      assert.throws(() => numberOption('--max-drops', raw, { integer: true }), /--max-drops/)
    }
    assert.throws(() => numberOption('VIDEORC_TRAIN_ADMISSION_MAX_WAIT_MS', 'NaN', { min: 60_000 }))
    assert.throws(() =>
      numberOption('VIDEORC_TRAIN_ADMISSION_MAX_WAIT_MS', '1000', { min: 60_000 })
    )
  })

  it('tests the dependents of a change, and adds the Windows clippy when xwin is there', () => {
    const crates = affectedCrates(['crates/videorc-app-core/src/lib.rs'], CRATES)
    const steps = gatePlan(crates, { windows: true })
    assert.ok(steps.some((step) => step.name === 'tests videorc-app videorc-app-core'))
    const windows = steps.find((step) => step.name.startsWith('Windows'))
    assert.deepEqual(windows.argv.slice(0, 5), [
      'cargo',
      'xwin',
      'clippy',
      '--target',
      'x86_64-pc-windows-msvc'
    ])
    assert.equal(windows.env.XWIN_ACCEPT_LICENSE, '1')
    assert.equal(
      gatePlan(crates).some((step) => step.name.startsWith('Windows')),
      false
    )
  })

  it('fails closed when GitHub cannot be read', () => {
    const a = pr({ number: 1, head: 'a'.repeat(40) })
    assert.deepEqual(
      staleReasons(
        { base: 'e'.repeat(40), stack: [a] },
        { main: null, prs: new Map([[1, { error: 'HTTP 502' }]]) }
      ),
      ['main could not be read from GitHub', '#1 could not be read from GitHub']
    )
  })
})

describe('a shipping surface by content (G77uq, #2655)', () => {
  const diff = (file, ...added) =>
    [
      `diff --git a/${file} b/${file}`,
      `--- a/${file}`,
      `+++ b/${file}`,
      '@@ -1 +1 @@',
      ...added.map((l) => `+${l}`)
    ].join('\n')

  it('finds token and security code in added lines, with its file', () => {
    assert.equal(
      contentSurface(
        diff(
          'crates/videorc-backend/src/backend_rendezvous.rs',
          'let admin_token = state.admin_token.clone();'
        )
      ),
      'admin_token in crates/videorc-backend/src/backend_rendezvous.rs'
    )
    assert.match(
      contentSurface(diff('a.rs', 'std::fs::set_permissions(&path, perms)?;')),
      /set_permissions/
    )
    assert.match(
      contentSurface(diff('a.ts', 'headers: { Authorization: `Bearer ${t}` }')),
      /Authorization/i
    )
  })

  it('ignores comments, removed lines and ordinary words', () => {
    assert.equal(contentSurface(diff('a.rs', '// the admin_token is never logged')), null)
    assert.equal(contentSurface('--- a/a.rs\n+++ b/a.rs\n-let admin_token = 1;'), null)
    assert.equal(
      contentSurface(diff('a.rs', 'let tokens = tokenize(source);', 'let signal = 1;')),
      null
    )
  })

  it('makes readiness ask for REVIEWED', () => {
    const verdict = readiness(
      pr({
        files: ['crates/videorc-backend/src/main.rs'],
        diff: diff('crates/videorc-backend/src/main.rs', 'write_rendezvous(&admin_token)?;')
      }),
      [`- #2636 LOCAL-GREEN ${HEAD}`]
    )
    assert.equal(verdict.ready, false)
    assert.match(
      verdict.reasons[0],
      /shipping surface \(admin_token in crates\/videorc-backend\/src\/main\.rs\)/
    )
  })
})
