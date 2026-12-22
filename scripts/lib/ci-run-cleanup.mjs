// Only ordinary PR CI is eligible. Dispatches (including requested artifacts),
// tag runs, and every release/sign/promotion workflow are outside this boundary.
const WORKFLOWS = new Set([
  '.github/workflows/ci.yml',
  '.github/workflows/windows.yml',
  '.github/workflows/linux.yml',
  '.github/workflows/gpui-compile.yml'
])

export function obsoletePullRequestRun(run, pull, { eventHeadSha } = {}) {
  if (run.status === 'completed' || run.event !== 'pull_request') return false
  if (!WORKFLOWS.has(run.path?.split('@')[0])) return false
  if (!pull.head.repo?.id || run.head_repository?.id !== pull.head.repo.id) return false
  if (run.head_branch !== pull.head.ref) return false
  // GitHub removes PR associations from some runs after the PR closes. The
  // repository ID and branch still identify those; a different linked PR does not.
  if (run.pull_requests?.length && !run.pull_requests.some((pr) => pr.number === pull.number)) {
    return false
  }
  if (pull.state === 'closed') return true
  if (eventHeadSha && run.head_sha === eventHeadSha) return false
  return run.head_sha !== pull.head.sha
}

export async function cancelObsoletePullRequestRuns({
  github,
  owner,
  repo,
  pullNumber,
  headRef,
  eventHeadSha
}) {
  // List runs before reading PR state so a push that lands between the two
  // calls cannot put a newer commit's run into the list while PR state still
  // names the previous head.
  const branch =
    headRef ?? (await github.rest.pulls.get({ owner, repo, pull_number: pullNumber })).data.head.ref
  const runs = await github.paginate(github.rest.actions.listWorkflowRunsForRepo, {
    owner,
    repo,
    event: 'pull_request',
    branch,
    per_page: 100
  })
  // Read fresh PR state after listing runs rather than trusting a delayed event.
  const { data: pull } = await github.rest.pulls.get({ owner, repo, pull_number: pullNumber })
  const cancelled = []
  for (const run of runs) {
    if (!obsoletePullRequestRun(run, pull, { eventHeadSha })) continue
    try {
      // Normal concurrency cancellation can leave an always() summary queued.
      // Force-cancel only the obsolete, allow-listed PR run, never a release caller.
      await github.request('POST /repos/{owner}/{repo}/actions/runs/{run_id}/force-cancel', {
        owner,
        repo,
        run_id: run.id
      })
      cancelled.push(run.id)
    } catch (error) {
      if (error.status !== 409) throw error // It may have completed during the request.
    }
  }
  return cancelled
}
