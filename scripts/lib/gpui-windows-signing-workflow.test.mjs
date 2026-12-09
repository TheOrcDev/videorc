// Plan 260 S6: sign-windows-alpha.yml's GPUI path (`app: gpui`). The release
// controller never passes `app`, so its runs keep the Electron jobs; the GPUI
// jobs run only on an owner dispatch, reuse the existing secret and variable
// names, and never upload, register or promote anything.
import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { load } from 'js-yaml'

const repo = new URL('../../', import.meta.url)
const read = (file) => readFile(new URL(file, repo), 'utf8')
const signText = await read('.github/workflows/sign-windows-alpha.yml')
const sign = load(signText)
const releaseText = await read('.github/workflows/release-windows-alpha.yml')
const gpuiJobs = ['gpui-build', 'gpui-sign']
const electronJobs = ['verify', 'sign']

const secretNames = (text) => new Set([...text.matchAll(/secrets\.([A-Z0-9_]+)/g)].map((m) => m[1]))

test('the app input defaults to electron, and the controller inputs are unchanged', () => {
  const inputs = sign.on.workflow_dispatch.inputs
  assert.deepEqual(Object.keys(inputs), [
    'request_id',
    'source_commit',
    'release_id',
    'correlation',
    'app'
  ])
  for (const name of ['request_id', 'source_commit', 'release_id', 'correlation']) {
    assert.deepEqual(inputs[name], { required: true, type: 'string' }, name)
  }
  assert.equal(inputs.app.required, false)
  assert.equal(inputs.app.default, 'electron')
  assert.deepEqual(inputs.app.options, ['electron', 'gpui'])
})

test('the Electron jobs skip a gpui dispatch and the GPUI jobs skip everything else', () => {
  assert.deepEqual(Object.keys(sign.jobs), [...electronJobs, ...gpuiJobs])
  assert.equal(
    sign.jobs.verify.if,
    "${{ inputs.app != 'gpui' && github.ref == 'refs/heads/main' && vars.VIDEORC_RELEASE_CONTROLLER_ENABLED == 'true' }}"
  )
  // The Electron sign job needs verify, so it is skipped with it.
  assert.equal(sign.jobs.sign.needs, 'verify')
  assert.equal(sign.jobs.sign.if, undefined)
  assert.equal(
    sign.jobs['gpui-build'].if,
    "${{ inputs.app == 'gpui' && github.ref == 'refs/heads/main' }}"
  )
  assert.equal(sign.jobs['gpui-sign'].needs, 'gpui-build')
})

test('only the GPUI signing job gets the protected environment and an OIDC token', () => {
  assert.equal(sign.jobs['gpui-build'].environment, undefined)
  assert.deepEqual(sign.jobs['gpui-build'].permissions, { contents: 'read' })
  assert.equal(sign.jobs['gpui-sign'].environment, 'windows-alpha-release')
  assert.equal(sign.jobs['gpui-sign'].permissions['id-token'], 'write')
})

test('the GPUI jobs never upload, register, promote or touch release control', () => {
  for (const name of gpuiJobs) {
    const text = JSON.stringify(sign.jobs[name])
    assert.doesNotMatch(
      text,
      /release-worker|release:candidate|release:upload|release:staging|candidate-receipt|_S3_|promote/,
      name
    )
  }
})

test('the GPUI jobs use no secret the Electron release jobs do not already use', () => {
  const known = new Set([...secretNames(signText), ...secretNames(releaseText)])
  for (const name of gpuiJobs) {
    for (const secret of secretNames(JSON.stringify(sign.jobs[name]))) {
      assert.ok(known.has(secret), `${name} uses a new secret name ${secret}`)
    }
  }
  // The signing job itself holds no secret at all: OIDC and variables only.
  assert.equal(secretNames(JSON.stringify(sign.jobs['gpui-sign'])).size, 0)
})

test('the GPUI installer is signed with the same Trusted Signing profile and checked like the updater', () => {
  const steps = sign.jobs['gpui-sign'].steps
  const signStep = steps.find((step) => /^Sign staged GPUI/.test(step.name))
  assert.equal(
    signStep.env.VIDEORC_WINDOWS_CERTIFICATE_PROFILE_NAME,
    '${{ vars.VIDEORC_WINDOWS_CERTIFICATE_PROFILE_NAME }}'
  )
  assert.match(signStep.run, /\$payloadParams\.FilesFolderRecurse = \$true/)
  assert.match(signStep.run, /videorc_wer_helper\.dll/)
  assert.match(signStep.run, /\$installerParams\.Files = \$installer/)
  const check = steps.find((step) => /the way the GPUI updater will/.test(step.name))
  // Byte-for-byte the updater's SIGNATURE_CHECK_SCRIPT (crates/videorc-updater).
  assert.ok(
    check.run.includes(
      "$script = '[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $sig = Get-AuthenticodeSignature -LiteralPath $env:VIDEORC_SIG_PATH; $ver = (Get-Item -LiteralPath $env:VIDEORC_SIG_PATH).VersionInfo.ProductVersion; [PSCustomObject]@{Status=[int]$sig.Status;Path=$sig.Path;Subject=$sig.SignerCertificate.Subject;ProductVersion=$ver} | ConvertTo-Json -Compress'"
    )
  )
})

test('the workflow check script matches the updater source', async () => {
  const rust = await read('crates/videorc-updater/src/windows_signature.rs')
  const constant = rust.match(/pub const SIGNATURE_CHECK_SCRIPT: &str = "\\\n([\s\S]*?)";/)[1]
  const script = constant
    .split('\\\n')
    .map((part) => part.trimStart())
    .join('')
  const check = sign.jobs['gpui-sign'].steps.find((step) =>
    /the way the GPUI updater will/.test(step.name)
  )
  assert.ok(check.run.includes(`$script = '${script}'`), script)
})
