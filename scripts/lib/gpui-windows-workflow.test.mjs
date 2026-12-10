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
const steps = workflow.jobs['gpui-windows'].steps

test('the GPUI Windows job runs on manual dispatch only', () => {
  assert.deepEqual(Object.keys(workflow.on), ['workflow_dispatch'])
  assert.equal(workflow.jobs['gpui-windows']['runs-on'], 'windows-latest')
})

test('the GPUI Windows job uses no secrets, no protected environment and no write token', () => {
  assert.doesNotMatch(text, /secrets\./)
  assert.equal(workflow.jobs['gpui-windows'].environment, undefined)
  assert.deepEqual(workflow.permissions, { contents: 'read' })
  assert.doesNotMatch(text, /id-token|azure\/login|Invoke-TrustedSigning|release:upload/)
})

test('the GPUI Windows job never opts in to real devices', () => {
  assert.equal(workflow.jobs['gpui-windows'].env.VIDEORC_SMOKE_ALLOW_REAL_DEVICES, '0')
  for (const step of steps) {
    assert.notEqual(step.env?.VIDEORC_SMOKE_ALLOW_REAL_DEVICES, '1', step.name)
  }
})

test('every pnpm script the GPUI Windows job calls exists', () => {
  const called = new Set()
  for (const step of steps) {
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
  for (const step of steps) {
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

test('the app-driven smokes run the GPUI debug build', () => {
  const smokes = steps.filter((step) => /^'?(Smoke|Proof):/.test(step.name))
  assert.equal(smokes.length, 5)
  for (const step of smokes) {
    assert.equal(step.env.VIDEORC_APP, 'gpui', step.name)
    assert.match(step.env.VIDEORC_GPUI_APP_BINARY, /target\\debug\\Videorc\.exe$/, step.name)
    assert.equal(step.if, "${{ !cancelled() && steps.debug-build.outcome == 'success' }}")
  }
})
