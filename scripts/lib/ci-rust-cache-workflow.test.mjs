import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import test from 'node:test'
import { load } from 'js-yaml'

const workflowsDir = new URL('../../.github/workflows/', import.meta.url)
const MAIN_ONLY_SAVE_IF =
  "${{ github.ref == 'refs/heads/main' && github.event_name != 'pull_request' }}"

// Untouched here to avoid overlap with in-flight PRs:
// - release-windows-gates.yml moves from event_name != 'pull_request' to MAIN_ONLY_SAVE_IF in #3345.
// - release-linux-alpha.yml is touched by #3300; it already fails closed on
//   GITHUB_REF != refs/heads/main before rust-cache with cache-on-failure: false.
const PRE_3345_WINDOWS_GATES_SAVE_IF = "${{ github.event_name != 'pull_request' }}"

test('every Rust build cache only saves on main (or never saves)', () => {
  const checked = []
  for (const file of readdirSync(workflowsDir)
    .filter((name) => name.endsWith('.yml'))
    .sort()) {
    const raw = readFileSync(new URL(file, workflowsDir), 'utf8')
    const workflow = load(raw)
    for (const [jobId, job] of Object.entries(workflow.jobs ?? {})) {
      const steps = job.steps ?? []
      for (let i = 0; i < steps.length; i += 1) {
        const step = steps[i]
        if (!step.uses?.startsWith('Swatinem/rust-cache@')) continue
        checked.push(`${file}:${jobId}`)
        const saveIf = step.with?.['save-if']
        if (file === 'release-windows-gates.yml') {
          assert.ok(
            saveIf === MAIN_ONLY_SAVE_IF || saveIf === PRE_3345_WINDOWS_GATES_SAVE_IF,
            `${file} job "${jobId}" rust-cache save-if drifted: ${JSON.stringify(saveIf)}`
          )
          continue
        }
        if (file === 'release-linux-alpha.yml' && saveIf === undefined) {
          const guardedBeforeCache = steps
            .slice(0, i)
            .some((prev) => prev.run?.includes('"${GITHUB_REF}" != "refs/heads/main"'))
          assert.ok(
            guardedBeforeCache && step.with?.['cache-on-failure'] === false,
            `${file} job "${jobId}" must fail closed on non-main before rust-cache with cache-on-failure: false`
          )
          continue
        }
        assert.ok(
          saveIf === false || saveIf === MAIN_ONLY_SAVE_IF,
          `${file} job "${jobId}" rust-cache step must set save-if to false or ${MAIN_ONLY_SAVE_IF}, got ${JSON.stringify(saveIf)}`
        )
      }
    }
  }
  assert.deepEqual(checked, [
    'ci.yml:rust',
    'ci.yml:sentinel',
    'gpui-compile.yml:compile',
    'gpui-compile.yml:compile-windows',
    'gpui-linux-appimage.yml:appimage',
    'gpui-windows.yml:gpui-windows',
    'linux.yml:gates',
    'release-linux-alpha.yml:candidate',
    'release-windows-alpha.yml:source-rust',
    'release-windows-alpha.yml:unsigned',
    'release-windows-gates.yml:rust',
    'windows.yml:installer',
    'windows.yml:incident'
  ])
})

test('Linux Rust gates job timeout leaves headroom for a cold build', () => {
  const linux = load(readFileSync(new URL('linux.yml', workflowsDir), 'utf8'))
  assert.equal(linux.jobs.gates['timeout-minutes'], 90)
})
