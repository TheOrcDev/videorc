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

test('cleanup reads fresh PR state and force-cancels only obsolete runs', async () => {
  const calls = []
  const github = {
    rest: {
      pulls: { get: async () => ({ data: pull }) },
      actions: { listWorkflowRunsForRepo: 'list' }
    },
    paginate: async (_, options) => {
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
    await cancelObsoletePullRequestRuns({ github, owner: 'owner', repo: 'repo', pullNumber: 42 }),
    [100]
  )
  assert.deepEqual(calls, [100, 102])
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
    cleanup.steps.every((step) => step.run === undefined),
    'cleanup workflow must not interpolate untrusted text into shell steps'
  )
  assert.doesNotMatch(cleanupRaw, /\bsecrets\./)
})
