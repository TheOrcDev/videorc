import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { load } from 'js-yaml'
test('D3 real Actions upload exports controller flag, quiescence and read-only state identity', async () => {
  const workflow = load(
    await readFile(
      new URL('../../.github/workflows/promote-macos-capture-decay-d3.yml', import.meta.url),
      'utf8'
    )
  )
  const upload = workflow.jobs.promote.steps.find(
    (step) => step.run === 'pnpm release:upload:macos'
  )
  assert.equal(workflow.concurrency.group, 'release-publication')
  assert.equal(
    upload.env.VIDEORC_RELEASE_CONTROLLER_ENABLED,
    '${{ vars.VIDEORC_RELEASE_CONTROLLER_ENABLED }}'
  )
  assert.equal(
    upload.env.VIDEORC_D3_CONTROLLER_QUIESCED,
    '${{ vars.VIDEORC_D3_CONTROLLER_QUIESCED }}'
  )
  assert.equal(
    upload.env.VIDEORC_RELEASE_CONTROL_S3_ACCESS_KEY_ID,
    '${{ secrets.VIDEORC_RELEASE_CONTROL_READ_S3_ACCESS_KEY_ID }}'
  )
  assert.equal(upload.env.VIDEORC_CAPTURE_DECAY_D3_EXACT_PROMOTION, '1')
})

test('Windows releases retain every JS gate when the optional CI input is omitted', async () => {
  const readWorkflow = async (name) =>
    load(await readFile(new URL(`../../.github/workflows/${name}.yml`, import.meta.url), 'utf8'))
  const gates = await readWorkflow('release-windows-gates')
  const release = await readWorkflow('release-windows-alpha')
  assert.equal(gates.concurrency, undefined)
  assert.equal(gates.on.workflow_call.inputs.js.default, true)
  assert.equal(release.jobs.gates.uses, './.github/workflows/release-windows-gates.yml')
  assert.equal(release.jobs.gates.with.js, undefined)
  assert.equal(gates.jobs.js.if, '${{ inputs.js }}')
  assert.equal(gates.jobs['js-vitest'].if, '${{ inputs.js }}')
})

test('Windows Plan 260 gates run in sentinel dispatches without billing each PR', async () => {
  const [gpui, gates] = await Promise.all(
    ['gpui-compile', 'release-windows-gates'].map(async (name) =>
      load(await readFile(new URL(`../../.github/workflows/${name}.yml`, import.meta.url), 'utf8'))
    )
  )
  const windows = gpui.jobs['compile-windows']
  assert.ok(Object.hasOwn(gpui.on, 'workflow_dispatch'))
  assert.equal(windows.if, "github.event_name == 'workflow_dispatch'")
  assert.equal(windows['runs-on'], 'windows-latest')
  assert.equal(windows['timeout-minutes'], 120)
  assert.ok(windows.steps.some((step) => step.with?.components === 'clippy'))

  const stepName = 'Plan 260 crates (clippy + test)'
  const planSteps = windows.steps.filter((step) => step.name === stepName)
  assert.equal(planSteps.length, 1)
  assert.equal(planSteps[0].shell, 'pwsh')
  // Preserve the workspace targets, warnings-as-errors and both failure exits.
  const targets =
    '--workspace --exclude videorc-backend --exclude videorc-native-preview-addon --exclude videorc-wer-helper'
  assert.deepEqual(planSteps[0].run.trim().split('\n'), [
    `cargo clippy ${targets} --all-targets -- -D warnings`,
    'if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }',
    `cargo test ${targets}`,
    'if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }'
  ])
  assert.ok(!gates.jobs.rust.steps.some((step) => step.name === stepName))
  assert.equal(gates.jobs.rust['timeout-minutes'], 100)
})

test('Windows GPUI compile dispatch uploads downloadable debug app, backend and MCP binaries (B3)', async () => {
  const gpui = load(
    await readFile(new URL('../../.github/workflows/gpui-compile.yml', import.meta.url), 'utf8')
  )
  const windows = gpui.jobs['compile-windows']
  const artifactCondition = "github.event_name == 'workflow_dispatch' && inputs.artifacts"

  const buildStep = windows.steps.find(
    (step) => step.name === 'Build Windows debug app, backend and MCP bridge'
  )
  assert.ok(buildStep, 'missing Windows debug artifact build step')
  assert.equal(buildStep.if, artifactCondition)
  assert.equal(buildStep.shell, 'pwsh')
  assert.match(buildStep.run, /cargo build --locked -p videorc-app --bin Videorc/)
  assert.match(
    buildStep.run,
    /cargo build --locked -p videorc-backend --bin videorc-backend --bin videorc-mcp/
  )
  assert.match(buildStep.run, /\$LASTEXITCODE -ne 0/)

  const bundleStep = windows.steps.find(
    (step) => step.name === 'Bundle executable Windows debug binaries'
  )
  assert.ok(bundleStep, 'missing Windows debug artifact bundle step')
  assert.equal(bundleStep.if, artifactCondition)
  assert.equal(bundleStep.shell, 'pwsh')
  for (const expected of [
    'Videorc.exe',
    'videorc-backend.exe',
    'videorc-mcp.exe',
    'Cargo.lock',
    'SOURCE_SHA'
  ]) {
    assert.ok(bundleStep.run.includes(expected), `bundle step must include ${expected}`)
  }

  const uploadStep = windows.steps.find((step) => step.name === 'Upload Windows debug binaries')
  assert.ok(uploadStep, 'missing Windows debug artifact upload step')
  assert.equal(uploadStep.if, artifactCondition)
  assert.equal(uploadStep.uses, 'actions/upload-artifact@v4')
  assert.equal(uploadStep.with.name, 'gpui-windows-x64-${{ github.sha }}')
  assert.equal(uploadStep.with.path, '${{ runner.temp }}/gpui-windows-x64')
  assert.equal(uploadStep.with['if-no-files-found'], 'error')
  assert.equal(uploadStep.with['retention-days'], 3)
})
