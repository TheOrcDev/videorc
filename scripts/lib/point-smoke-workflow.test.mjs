import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { load } from 'js-yaml'

const raw = readFileSync(
  new URL('../../.github/workflows/point-smoke-macos.yml', import.meta.url),
  'utf8'
)
const workflow = load(raw)
const [job] = Object.values(workflow.jobs)
const step = (name) => job.steps.find((one) => one.name === name)

test('the Point smoke starts by hand only, reads only, and knows no secret', () => {
  assert.deepEqual(Object.keys(workflow.on), ['workflow_dispatch'])
  assert.deepEqual(workflow.permissions, { contents: 'read' })
  assert.equal(Object.keys(workflow.jobs).length, 1)
  assert.equal(job.permissions, undefined)
  assert.equal(job.environment, undefined)
  assert.doesNotMatch(raw, /secrets\.|github\.token|GITHUB_TOKEN/)
  assert.equal(step('Check out repository').with['persist-credentials'], false)
  // The smoke refuses any other Mac.
  assert.equal(job['runs-on'], 'macos-15')
})

test('it runs three times, and a part left out is red', () => {
  const { run } = step('Run the smoke three times')
  assert.match(run, /for run in 1 2 3; do/)
  assert.match(run, /node scripts\/smoke-point-app\.mjs/)
  assert.match(run, /grep -q '\^SKIP smoke:point'/)
  // The smoke still says it in those words.
  const smoke = readFileSync(new URL('../smoke-point-app.mjs', import.meta.url), 'utf8')
  assert.match(smoke, /`SKIP smoke:point \$\{name\}/)
})

test('the artifact holds reports and pictures, never the profile or a video, for 3 days', () => {
  const { with: upload } = step('Upload reports and pictures')
  const paths = upload.path.trim().split('\n')
  assert.ok(paths.length > 0)
  for (const path of paths)
    assert.match(
      path,
      /^\$\{\{ runner\.temp \}\}\/point\/run-\*\/(lines\.txt|point-report\.json|(pattern|pieces|window)\/\*\.png)$/
    )
  assert.equal(upload['retention-days'], 3)
})
