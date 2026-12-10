// Plan 260 S4: the GPUI Windows runner job (.github/workflows/gpui-windows.yml)
// stays a manual, secret-free test job, and every pnpm script and repo file it
// calls exists.
import test from 'node:test'
import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { load } from 'js-yaml'

const repo = new URL('../../', import.meta.url)
const text = await readFile(new URL('.github/workflows/gpui-windows.yml', repo), 'utf8')
const workflow = load(text)
const packageJson = JSON.parse(await readFile(new URL('package.json', repo), 'utf8'))
const smokesJob = workflow.jobs['gpui-windows']
const parityJob = workflow.jobs['gpui-windows-parity']
const steps = smokesJob.steps
const paritySteps = parityJob.steps
const allSteps = [...steps, ...paritySteps]
const stepIndex = (list, pattern) => list.findIndex((step) => pattern.test(step.name ?? ''))

test('the GPUI Windows jobs run on manual dispatch only', () => {
  assert.deepEqual(Object.keys(workflow.on), ['workflow_dispatch'])
  assert.deepEqual(Object.keys(workflow.jobs).sort(), ['gpui-windows', 'gpui-windows-parity'])
  assert.equal(smokesJob['runs-on'], 'windows-latest')
  assert.equal(parityJob['runs-on'], 'windows-latest')
})

test('the GPUI Windows job uses no secrets, no protected environment and no write token', () => {
  assert.doesNotMatch(text, /secrets\./)
  assert.equal(smokesJob.environment, undefined)
  assert.equal(parityJob.environment, undefined)
  assert.deepEqual(workflow.permissions, { contents: 'read' })
  assert.doesNotMatch(text, /id-token|azure\/login|Invoke-TrustedSigning|release:upload/)
})

test('the GPUI Windows job never opts in to real devices', () => {
  assert.equal(smokesJob.env.VIDEORC_SMOKE_ALLOW_REAL_DEVICES, '0')
  assert.equal(parityJob.env.VIDEORC_SMOKE_ALLOW_REAL_DEVICES, '0')
  for (const step of allSteps) {
    assert.notEqual(step.env?.VIDEORC_SMOKE_ALLOW_REAL_DEVICES, '1', step.name)
  }
})

test('every pnpm script the GPUI Windows job calls exists', () => {
  const called = new Set()
  for (const step of allSteps) {
    for (const match of (step.run ?? '').matchAll(/\bpnpm ([a-z][\w:-]*)/g)) {
      if (match[1] !== 'install') called.add(match[1])
    }
  }
  for (const name of [
    'package:backend',
    'package:gpui:windows',
    'smoke:first-run',
    'smoke:recording-native-preview',
    'smoke:record-latency',
    'smoke:gpui-app-crash-survival',
    'proof:parity'
  ]) {
    assert.ok(called.has(name), `the job no longer runs pnpm ${name}`)
  }
  for (const name of called) {
    assert.ok(packageJson.scripts[name], `package.json has no script ${name}`)
  }
})

test('every repo script the GPUI Windows job runs with node exists', () => {
  for (const step of allSteps) {
    for (const match of (step.run ?? '').matchAll(/\bnode (scripts\/[\w./-]+\.mjs)/g)) {
      assert.ok(existsSync(new URL(match[1], repo)), `${match[1]} is missing`)
    }
  }
})

test('the first-run step skips out loud only while the GPUI smoke still refuses Windows', async () => {
  const step = steps.find((candidate) => candidate.name === 'Smoke: first run')
  assert.ok(step, 'the job has no first-run step')
  const refusal = step.run.match(/\$refusal = '([^']+)'/)?.[1]
  assert.ok(refusal, 'the first-run step names the refusal it keys the skip on')
  const script = await readFile(new URL('scripts/smoke-first-run-gpui.mjs', repo), 'utf8')
  if (script.includes(refusal)) {
    // Never a silent pass: a notice on the run and a skipped record next to
    // the other smoke records.
    assert.match(step.run, /::notice title=smoke:first-run skipped::/)
    assert.match(step.run, /status = 'skipped'/)
    assert.match(step.run, /first-run-skipped\.json/)
  }
  // Otherwise (or after the skip) it runs the real smoke and keeps its exit code.
  assert.match(step.run, /pnpm smoke:first-run\s*\n\s*exit \$LASTEXITCODE/)
})

test('the app-driven smokes and the sweep run the GPUI debug build', () => {
  const smokes = steps.filter((step) => /^'?Smoke:/.test(step.name))
  assert.equal(smokes.length, 4)
  const proofs = paritySteps.filter((step) => /^'?Proof:/.test(step.name))
  assert.equal(proofs.length, 1)
  for (const step of [...smokes, ...proofs]) {
    assert.equal(step.env.VIDEORC_APP, 'gpui', step.name)
    assert.match(step.env.VIDEORC_GPUI_APP_BINARY, /target\\debug\\Videorc\.exe$/, step.name)
    assert.equal(step.if, "${{ !cancelled() && steps.debug-build.outcome == 'success' }}")
  }
})

// W198: a runner lost during the sweep (run 48565529691) kept no step log and
// ran neither upload. The sweep is never in the smokes job again, and that
// job's evidence is uploaded whatever happens to the sweep.
test('the parity sweep runs in its own job, never in the installer and smokes job', () => {
  assert.equal(stepIndex(steps, /^'?Proof:/), -1)
  assert.doesNotMatch(JSON.stringify(steps), /proof:parity/)
  assert.equal(parityJob.needs, 'gpui-windows')
  assert.equal(
    parityJob.if,
    "${{ !cancelled() && needs.gpui-windows.outputs.debug_build == 'success' }}"
  )
  assert.equal(smokesJob.outputs.debug_build, '${{ steps.debug-build.outcome }}')
})

test('the smokes job uploads its records and the installer last, whatever failed', () => {
  const records = stepIndex(steps, /^Upload GPUI Windows records$/)
  const installer = stepIndex(steps, /^Upload unsigned GPUI installer$/)
  assert.ok(records > 0 && installer > 0)
  assert.equal(steps[records].if, 'always()')
  assert.match(steps[installer].if, /always\(\)/)
  // Nothing after them but the uploads: no later step can lose them.
  assert.deepEqual(
    steps.slice(records).map((step) => step.name),
    ['Upload GPUI Windows records', 'Upload unsigned GPUI installer']
  )
  // The record-latency outcome file is a .txt and must be in the upload.
  assert.match(steps[records].with.path, /gpui-windows-records\/\*\*\/\*\.txt/)
})

test('the sweep job takes the smokes job debug build, not a second build', () => {
  const upload = steps.find((step) => /^Upload the debug build/.test(step.name))
  assert.ok(upload, 'the smokes job does not upload its debug build')
  assert.ok(
    stepIndex(steps, /^Upload the debug build/) < stepIndex(steps, /^'?Smoke:/),
    'the debug build is uploaded before the first smoke'
  )
  for (const file of ['Videorc.exe', 'videorc-backend.exe', 'videorc-mcp.exe']) {
    assert.match(upload.with.path, new RegExp(`target/debug/${file.replace('.', '\\.')}`))
  }
  const download = paritySteps.find((step) => /download-artifact/.test(step.uses ?? ''))
  assert.ok(download, 'the sweep job does not download the debug build')
  assert.equal(download.with.name, upload.with.name)
  assert.ok(!paritySteps.some((step) => /cargo build/.test(step.run ?? '')))
  // Every action is pinned to a commit.
  for (const step of allSteps) {
    if (step.uses) assert.match(step.uses, /@[0-9a-f]{40}$/, step.uses)
  }
})

test('the sweep is a bounded proof whose records are always uploaded', () => {
  assert.equal(parityJob['continue-on-error'], true)
  assert.ok(parityJob['timeout-minutes'] <= 180)
  const sweep = paritySteps.find((step) => /^'?Proof: parity sweep/.test(step.name))
  assert.ok(sweep['timeout-minutes'] > 0 && sweep['timeout-minutes'] < parityJob['timeout-minutes'])
  const summarize = stepIndex(paritySteps, /^Summarize a sweep that did not finish$/)
  assert.ok(summarize > paritySteps.indexOf(sweep))
  assert.match(paritySteps[summarize].run, /pnpm proof:parity --summarize/)
  const upload = paritySteps.at(-1)
  assert.match(upload.uses, /upload-artifact/)
  assert.equal(upload.if, 'always()')
})

test('both jobs list (never stop) the app processes left behind', () => {
  for (const list of [steps, paritySteps]) {
    const census = list.find((step) => /^Census of app processes/.test(step.name))
    assert.ok(census, 'a job has no process census')
    assert.equal(census.if, 'always()')
    assert.match(census.run, /leftover-processes\.json/)
    assert.doesNotMatch(census.run, /Stop-Process|taskkill|\.Kill\(/)
  }
})

test('W199: the release build takes the static CRT from .cargo/config.toml and packaging checks it', () => {
  // A RUSTFLAGS or CARGO_ENCODED_RUSTFLAGS anywhere in the job would replace
  // the config's target rustflags and bring VCRUNTIME140.dll back.
  assert.doesNotMatch(text, /RUSTFLAGS/)
  const build = steps.find((step) => step.id === 'release-build')
  assert.match(build.run, /pnpm package:backend/)
  assert.match(build.run, /cargo build --release --locked -p videorc-app --bin Videorc/)
  // package:gpui:windows runs scripts/lib/windows-pe-imports.mjs on the staging folder.
  const pack = steps.find((step) => step.id === 'package')
  assert.match(pack.run, /pnpm package:gpui:windows/)
  assert.equal(packageJson.scripts['package:gpui:windows'], 'node scripts/package-gpui-windows.mjs')
})
