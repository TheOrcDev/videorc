import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { load } from 'js-yaml'
import { cancelObsoletePullRequestRuns, obsoletePullRequestRun } from './ci-run-cleanup.mjs'

const pull = {
  number: 42,
  state: 'open',
  head: { ref: 'feature', sha: 'current', repo: { id: 7 } }
}
const run = {
  id: 100,
  status: 'queued',
  event: 'pull_request',
  path: '.github/workflows/windows.yml',
  head_branch: 'feature',
  head_sha: 'old',
  head_repository: { id: 7 },
  pull_requests: [{ number: 42 }]
}

test('stale heads and closed PRs are retired, including detached PR associations', () => {
  assert.equal(obsoletePullRequestRun(run, pull), true)
  assert.equal(obsoletePullRequestRun({ ...run, head_sha: 'current' }, pull), false)
  assert.equal(
    obsoletePullRequestRun(
      { ...run, head_sha: 'current', pull_requests: [] },
      { ...pull, state: 'closed' }
    ),
    true
  )
})

test('release workflows, dispatches, tags, forks and unrelated PRs are never retired', () => {
  for (const changed of [
    { path: '.github/workflows/release-macos.yml' },
    { path: '.github/workflows/release-windows-alpha.yml' },
    { path: '.github/workflows/release-windows-gates.yml' },
    { path: '.github/workflows/release-linux-alpha.yml' },
    { path: '.github/workflows/sign-windows-alpha.yml' },
    { path: '.github/workflows/promote-windows-alpha.yml' },
    { path: '.github/workflows/retire-obsolete-pr-runs.yml' },
    { event: 'workflow_dispatch' },
    { event: 'workflow_dispatch', head_sha: 'current' },
    { event: 'push', head_branch: 'main' },
    { event: 'push', head_branch: 'v0.38.0' },
    { head_repository: { id: 8 } },
    { head_repository: null },
    { head_branch: 'other-feature' },
    { pull_requests: [{ number: 43 }] },
    { status: 'completed' }
  ]) {
    assert.equal(
      obsoletePullRequestRun({ ...run, ...changed }, { ...pull, state: 'closed' }),
      false
    )
  }
})

test('cleanup lists runs before reading PR state and force-cancels only obsolete runs', async () => {
  const order = []
  const calls = []
  const github = {
    rest: {
      pulls: {
        get: async () => {
          order.push('pulls.get')
          return { data: pull }
        }
      },
      actions: { listWorkflowRunsForRepo: 'list' }
    },
    paginate: async (_, options) => {
      order.push('runs.list')
      assert.equal(options.event, 'pull_request')
      assert.equal(options.branch, 'feature')
      return [run, { ...run, id: 101, head_sha: 'current' }, { ...run, id: 102 }]
    },
    request: async (route, args) => {
      assert.ok(route.endsWith('/force-cancel'))
      calls.push(args.run_id)
      if (args.run_id === 102) throw Object.assign(new Error('Finished'), { status: 409 })
    }
  }
  assert.deepEqual(
    await cancelObsoletePullRequestRuns({
      github,
      owner: 'owner',
      repo: 'repo',
      pullNumber: 42,
      headRef: 'feature',
      eventHeadSha: 'current'
    }),
    [100]
  )
  assert.deepEqual(order, ['runs.list', 'pulls.get'])
  assert.deepEqual(calls, [100, 102])
})

test('a push that lands between API reads never cancels the newest commit', async () => {
  // Case 1: headRef provided — commit B lands before/during runs.list, so both
  // runs.list and the subsequent pulls.get observe commit B (never stale A).
  let headSha = 'commit-a'
  const order = []
  const cancelledWithRef = []
  const githubWithRef = {
    rest: {
      pulls: {
        get: async () => {
          order.push(`pulls.get:${headSha}`)
          return { data: { ...pull, head: { ...pull.head, sha: headSha } } }
        }
      },
      actions: { listWorkflowRunsForRepo: 'list' }
    },
    paginate: async () => {
      // Commit B is pushed before the PR state is read.
      headSha = 'commit-b'
      order.push(`runs.list:${headSha}`)
      return [
        { ...run, id: 200, head_sha: 'commit-old' },
        { ...run, id: 201, head_sha: 'commit-a' },
        { ...run, id: 202, head_sha: 'commit-b' }
      ]
    },
    request: async (_, args) => {
      cancelledWithRef.push(args.run_id)
    }
  }
  assert.deepEqual(
    await cancelObsoletePullRequestRuns({
      github: githubWithRef,
      owner: 'owner',
      repo: 'repo',
      pullNumber: 42,
      headRef: 'feature',
      eventHeadSha: 'commit-a'
    }),
    [200]
  )
  assert.deepEqual(order, ['runs.list:commit-b', 'pulls.get:commit-b'])
  assert.deepEqual(cancelledWithRef, [200])

  // Case 2: headRef omitted — initial pulls.get sees A, then B lands before
  // runs.list; fresh pulls.get after runs.list sees B so B is never cancelled.
  let fallbackHeadSha = 'commit-a'
  let pullsGets = 0
  const cancelledFallback = []
  const githubFallback = {
    rest: {
      pulls: {
        get: async () => {
          pullsGets += 1
          return { data: { ...pull, head: { ...pull.head, sha: fallbackHeadSha } } }
        }
      },
      actions: { listWorkflowRunsForRepo: 'list' }
    },
    paginate: async () => {
      fallbackHeadSha = 'commit-b'
      return [
        { ...run, id: 300, head_sha: 'commit-a' },
        { ...run, id: 301, head_sha: 'commit-b' }
      ]
    },
    request: async (_, args) => {
      cancelledFallback.push(args.run_id)
    }
  }
  assert.deepEqual(
    await cancelObsoletePullRequestRuns({
      github: githubFallback,
      owner: 'owner',
      repo: 'repo',
      pullNumber: 42
    }),
    [300]
  )
  assert.equal(pullsGets, 2)
  assert.deepEqual(cancelledFallback, [300])

  // Case 3: delayed pulls.get still reports A while the event is for B on an
  // open PR — eventHeadSha protects B; closing the PR still retires B.
  assert.equal(
    obsoletePullRequestRun(
      { ...run, head_sha: 'commit-b' },
      { ...pull, state: 'open', head: { ...pull.head, sha: 'commit-a' } },
      { eventHeadSha: 'commit-b' }
    ),
    false
  )
  assert.equal(
    obsoletePullRequestRun(
      { ...run, head_sha: 'commit-b' },
      { ...pull, state: 'closed', head: { ...pull.head, sha: 'commit-a' } },
      { eventHeadSha: 'commit-b' }
    ),
    true
  )
})

test('cleanup workflow avoids pull_request_target, checks out only default branch, and keeps minimal permissions', () => {
  const ciRaw = readFileSync(new URL('../../.github/workflows/ci.yml', import.meta.url), 'utf8')
  const ci = load(ciRaw)
  assert.equal(ci.on.pull_request_target, undefined)
  assert.equal(ci.jobs['retire-obsolete-pr-runs'], undefined)
  assert.equal(ci.jobs.scope.if, undefined)
  assert.equal(ci.concurrency.group, 'ci-${{ github.ref }}')
  assert.equal(ci.concurrency['cancel-in-progress'], true)
  assert.ok(ci.jobs.js.if.includes('!cancelled()'))

  const cleanupRaw = readFileSync(
    new URL('../../.github/workflows/retire-obsolete-pr-runs.yml', import.meta.url),
    'utf8'
  )
  const cleanupWorkflow = load(cleanupRaw)
  assert.equal(cleanupWorkflow.on.pull_request_target, undefined)
  assert.deepEqual(cleanupWorkflow.on.pull_request.types, ['synchronize', 'closed'])
  assert.deepEqual(cleanupWorkflow.on.pull_request.branches, ['main'])
  assert.deepEqual(cleanupWorkflow.permissions, {})
  assert.equal(cleanupWorkflow.concurrency['cancel-in-progress'], true)
  assert.equal(
    cleanupWorkflow.concurrency.group,
    'retire-obsolete-pr-runs-${{ github.event.pull_request.number }}'
  )

  const cleanup = cleanupWorkflow.jobs['retire-obsolete-pr-runs']
  assert.equal(cleanup.if, 'github.event.pull_request.head.repo.full_name == github.repository')
  assert.deepEqual(cleanup.permissions, {
    contents: 'read',
    actions: 'write',
    'pull-requests': 'read'
  })
  assert.equal(cleanup.steps[0].with.ref, '${{ github.event.repository.default_branch }}')
  assert.equal(cleanup.steps[0].with['persist-credentials'], false)
  assert.ok(
    cleanup.steps.every((step) => /^[^@]+@[0-9a-f]{40}$/.test(step.uses ?? '')),
    'every action in the cleanup workflow must be pinned to a full commit SHA'
  )
  assert.ok(cleanup.steps[1].with.script.includes('headRef: context.payload.pull_request.head.ref'))
  assert.ok(
    cleanup.steps[1].with.script.includes('eventHeadSha: context.payload.pull_request.head.sha')
  )
  assert.ok(
    cleanup.steps.every((step) => step.run === undefined),
    'cleanup workflow must not interpolate untrusted text into shell steps'
  )
  assert.doesNotMatch(cleanupRaw, /\bsecrets\./)
})
