// Plan 260 S6: sign-windows-alpha.yml's GPUI path (`app: gpui`). The release
// controller never passes `app`, so its runs keep the Electron jobs; the GPUI
// jobs run only on an owner dispatch, reuse the existing secret and variable
// names, and never upload, register or promote anything.
import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import { load } from 'js-yaml'

import { GPUI_WINDOWS_RELEASE_ID } from './gpui-windows-release.mjs'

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

test('the uninstaller is generated, signed and checked before makensis packs it into the installer (W199)', () => {
  const signStep = sign.jobs['gpui-sign'].steps.find((step) => /^Sign staged GPUI/.test(step.name))
  const run = signStep.run
  const order = [
    /mode: 'generate', outFile: uninstaller/,
    /mode: 'prebuilt', file: uninstaller/,
    /& \$env:MAKENSIS \/V3 \(Join-Path \$packageRoot 'uninstaller-generator\.nsi'\)/,
    /\[System\.Diagnostics\.Process\]::Start\(\(Join-Path \$packageRoot 'uninstaller-generator\.exe'\)\); try \{ if \(-not \$generator\.WaitForExit\(60000\)\) \{ if \(-not \$generator\.HasExited\) \{ \$generator\.Kill\(\$true\) \}; throw '[^']+' \}; \$generator\.WaitForExit\(\); \$generatorExit = \$generator\.ExitCode \} finally \{ \$generator\.Dispose\(\) \}/,
    /if \(\$generatorExit -ne 0\) \{ throw /,
    /\$uninstallerParams\.Files = \$uninstaller/,
    /Assert-VideorcSignature \$uninstaller/,
    /& \$env:MAKENSIS \/V3 \(Join-Path \$packageRoot 'installer\.nsi'\)/,
    /\$installerParams\.Files = \$installer/
  ].map((pattern) => {
    const match = pattern.exec(run)
    assert.ok(match, `missing ${pattern}`)
    return match.index
  })
  assert.deepEqual(
    [...order].sort((a, b) => a - b),
    order,
    'steps out of order'
  )
  // The same Trusted Signing parameters as every other file it signs.
  assert.match(run, /\$uninstallerParams = \$credentialParams\.Clone\(\)/)
})

test('W199: the GPUI build job takes the static CRT from .cargo/config.toml and stages through the PE check', () => {
  const build = sign.jobs['gpui-build']
  assert.doesNotMatch(JSON.stringify(build), /RUSTFLAGS/)
  const step = build.steps.find((candidate) =>
    /^Build unsigned GPUI staging payload/.test(candidate.name)
  )
  assert.match(step.run, /pnpm package:backend:gpui:windows/)
  assert.match(step.run, /cargo build --release --locked -p videorc-app --bin Videorc/)
  assert.match(step.run, /pnpm package:gpui:windows -- --stage-only/)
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

// Neon review of #3006: no package manager or runner-image NSIS inside the
// protected OIDC job; makensis comes only from the hash-verified archive
// Electron's electron-builder uses.
const gpuiSign = sign.jobs['gpui-sign']
const nsisStep = gpuiSign.steps.find(
  (step) => step.name === 'Install hash-pinned NSIS before Azure login'
)

// electron-builder's own files, resolved the way apps/desktop resolves them.
const electronBuilderFile = async () => {
  const { createRequire } = await import('node:module')
  const fromDesktop = createRequire(new URL('apps/desktop/package.json', repo))
  const fromBuilder = createRequire(fromDesktop.resolve('electron-builder/package.json'))
  const fromLib = createRequire(fromBuilder.resolve('app-builder-lib/package.json'))
  return { fromLib, read: (file) => readFile(fromLib.resolve(file), 'utf8') }
}

test('the GPUI signing job installs nothing through a package manager or the runner image', () => {
  const text = JSON.stringify(gpuiSign)
  assert.doesNotMatch(text, /choco|chocolatey|winget|scoop|Get-Command makensis|Program Files/i)
  assert.ok(nsisStep, 'missing the hash-pinned NSIS step')
  const names = gpuiSign.steps.map((step) => step.name)
  assert.ok(
    names.indexOf(nsisStep.name) < names.indexOf('Log in to Azure with GitHub OIDC'),
    'NSIS must be installed before Azure login'
  )
  // makensis is only ever the pinned one.
  const signStep = gpuiSign.steps.find((step) => /^Sign staged GPUI/.test(step.name))
  assert.match(signStep.run, /& \$env:MAKENSIS \/V3/)
  assert.match(nsisStep.run, /"MAKENSIS=\$makensis"/)
  assert.match(nsisStep.run, /\$makensis = Join-Path \$nsisRoot 'Bin\\makensis\.exe'/)
})

test('makensis comes from electron-builder’s own NSIS archive, verified by SHA-256 and SHA-512', async () => {
  const { read } = await electronBuilderFile()
  const nsisUtil = await read('app-builder-lib/out/targets/nsis/nsisUtil.js')
  const pin = nsisUtil.match(
    /getBinFromUrl\)\("nsis-([\d.]+)", "(nsis-[\d.]+\.7z)", "([A-Za-z0-9+/=]+)"\)/
  )
  assert.ok(pin, 'electron-builder no longer pins NSIS the way this test reads it')
  const [, version, file, sha512] = pin
  assert.match(
    nsisStep.run,
    new RegExp(
      `\\$nsisUri = 'https://github\\.com/electron-userland/electron-builder-binaries/releases/download/nsis-${version.replaceAll('.', '\\.')}/${file.replaceAll('.', '\\.')}'`
    )
  )
  assert.ok(
    nsisStep.run.includes(`$nsisSha512Base64 = '${sha512}'`),
    'SHA-512 differs from electron-builder’s pin'
  )
  assert.match(nsisStep.run, /\$nsisSha256 = '[a-f0-9]{64}'/)
  assert.match(nsisStep.run, /if \(\$actual -ne \$nsisSha256\) \{ throw/)
  assert.match(nsisStep.run, /if \(\$actual -ne \$nsisSha512Base64\) \{ throw/)
})

test('NSIS is unpacked only with the lockfile’s 7zip-bin, itself hash-checked', async () => {
  const { fromLib } = await electronBuilderFile()
  const sevenZip = JSON.parse(
    await readFile(fromLib.resolve('7zip-bin/package.json'), 'utf8')
  ).version
  assert.ok(
    nsisStep.run.includes(
      `node_modules\\.pnpm\\7zip-bin@${sevenZip}\\node_modules\\7zip-bin\\win\\x64\\7za.exe`
    ),
    `the step must use the lockfile's 7zip-bin ${sevenZip}`
  )
  assert.match(nsisStep.run, /\$sevenZipSha256 = '[a-f0-9]{64}'/)
  assert.match(nsisStep.run, /if \(\$actual -ne \$sevenZipSha256\) \{ throw/)
  // The step runs after the frozen-lockfile install that provides 7za.exe.
  const names = gpuiSign.steps.map((step) => step.name)
  assert.ok(
    names.indexOf('Install signing-job dependencies without lifecycle scripts') <
      names.indexOf(nsisStep.name)
  )
})

test('Plan 280: gpui-build checks public key up front, secret-scans, encrypts, deletes plain zip, and uploads only encrypted PDB symbols for 1 day', () => {
  const build = sign.jobs['gpui-build']
  const names = build.steps.map((step) => step.name)
  const sourceStep = build.steps.find((step) =>
    /^Verify the source is on protected main/.test(step.name)
  )
  assert.match(sourceStep.run, /config\/release-windows-symbols-public\.pem/)
  assert.match(sourceStep.run, /PRIVATE\\s\+KEY/)
  const checkKeyStep = build.steps.find((step) =>
    /^Validate Windows symbols encryption public key/.test(step.name)
  )
  assert.ok(checkKeyStep, 'missing early public key validation step')
  assert.ok(
    names.indexOf(checkKeyStep.name) <
      names.findIndex((name) => /^Build unsigned GPUI staging payload/.test(name)),
    'public key validation must run before the Rust/FFmpeg build'
  )
  assert.match(
    checkKeyStep.run,
    /encrypt-gpui-symbols\.mjs --check-key --public-key config\/release-windows-symbols-public\.pem/
  )
  const buildStep = build.steps.find((step) =>
    /^Build unsigned GPUI staging payload/.test(step.name)
  )
  assert.match(buildStep.run, /Videorc-\$\(\$env:VERSION\)-win-x64-symbols\.zip/)
  // Cargo writes underscore PDB filenames for hyphenated binaries on MSVC.
  assert.match(buildStep.run, /target\/release\/Videorc\.pdb/)
  assert.match(buildStep.run, /target\/release\/videorc_backend\.pdb/)
  assert.match(buildStep.run, /target\/release\/videorc_mcp\.pdb/)
  assert.doesNotMatch(buildStep.run, /videorc-backend\.pdb|videorc-mcp\.pdb/)
  assert.match(
    buildStep.run,
    /build-windows-symbols-manifest\.mjs.*--source-commit \$env:SOURCE_SHA --require-oauth-env/
  )
  assert.match(
    buildStep.run,
    /encrypt-gpui-symbols\.mjs --input \$symbolsZip --output \$symbolsEnc --public-key config\/release-windows-symbols-public\.pem --delete-input/
  )
  assert.match(buildStep.run, /Plaintext symbols zip still exists after encryption/)
  const symUpload = build.steps.find((step) =>
    /^Upload one-day encrypted Windows GPUI PDB symbols handoff/.test(step.name)
  )
  assert.ok(symUpload, 'missing encrypted PDB symbols handoff upload step')
  assert.equal(symUpload.with['retention-days'], 1)
  assert.equal(symUpload.with['if-no-files-found'], 'error')
  const uploadedPaths = symUpload.with.path.trim().split('\n')
  assert.deepEqual(uploadedPaths, [
    'target/gpui-package/windows/Videorc-${{ steps.source.outputs.version }}-win-x64-symbols.zip.enc',
    'target/gpui-package/windows/symbols-manifest.json'
  ])
  for (const entry of uploadedPaths) {
    assert.doesNotMatch(entry, /\.pdb$/i, 'must never upload raw .pdb files')
    assert.doesNotMatch(entry, /\.zip$/i, 'must never upload unencrypted .zip files')
  }
})

test('the signed upload names the exact installer, and no GPUI run block holds an expression', () => {
  const upload = gpuiSign.steps.find((step) => /^Upload the signed GPUI installer/.test(step.name))
  const paths = upload.with.path.trim().split('\n')
  assert.ok(
    paths.includes(
      'target/gpui-package/windows/Videorc-${{ needs.gpui-build.outputs.version }}-win-x64.exe'
    )
  )
  assert.ok(!paths.some((entry) => entry.includes('*')), 'no wildcard in the signed upload')
  for (const job of ['gpui-build', 'gpui-sign']) {
    for (const step of sign.jobs[job].steps) {
      assert.doesNotMatch(step.run ?? '', /\$\{\{/, `${job}: ${step.name}`)
    }
  }
})

// Gaps B1: the GPUI candidate files are written from the signed bytes after the
// updater's check, checked as the publish scripts check them, and uploaded with
// the installer in the same workflow artifact. Nothing reaches release storage.
test('B1: the signing job writes and checks latest.yml, release.json and the .sha256 before the upload', () => {
  const names = gpuiSign.steps.map((step) => step.name)
  const write = gpuiSign.steps.find((step) =>
    /^Write and check the GPUI candidate files/.test(step.name)
  )
  assert.ok(write, 'missing the GPUI candidate-files step')
  const at = names.indexOf(write.name)
  assert.ok(at > names.findIndex((name) => /the way the GPUI updater will/.test(name)))
  assert.ok(at < names.findIndex((name) => /^Upload the signed GPUI installer/.test(name)))
  assert.deepEqual(write.env, {
    RELEASE_ID: '${{ inputs.release_id }}',
    SOURCE_SHA: '${{ needs.gpui-build.outputs.source_sha }}',
    VIDEORC_WINDOWS_PUBLISHER_NAME: '${{ vars.VIDEORC_WINDOWS_PUBLISHER_NAME }}'
  })
  assert.match(
    write.run,
    /node scripts\/write-gpui-windows-candidate\.mjs --dir \$env:GPUI_PACKAGE_ROOT --release-id \$env:RELEASE_ID --source-commit \$env:SOURCE_SHA --publisher \$env:VIDEORC_WINDOWS_PUBLISHER_NAME --staged \$stageRoot\n\s*if \(\$LASTEXITCODE -ne 0\) \{ throw/
  )
  assert.match(
    write.run,
    /node scripts\/validate-gpui-windows-release\.mjs --dir \$env:GPUI_PACKAGE_ROOT --release-id \$env:RELEASE_ID --source-commit \$env:SOURCE_SHA --publisher \$env:VIDEORC_WINDOWS_PUBLISHER_NAME\n\s*if \(\$LASTEXITCODE -ne 0\) \{ throw/
  )
  const upload = gpuiSign.steps.find((step) => /^Upload the signed GPUI installer/.test(step.name))
  assert.deepEqual(upload.with.path.trim().split('\n'), [
    'target/gpui-package/windows/Videorc-${{ needs.gpui-build.outputs.version }}-win-x64.exe',
    'target/gpui-package/windows/Videorc-${{ needs.gpui-build.outputs.version }}-win-x64.exe.sha256',
    'target/gpui-package/windows/latest.yml',
    'target/gpui-package/windows/release.json',
    'target/gpui-package/windows/gpui-signed-installer.json',
    'target/gpui-package/windows/gpui-unsigned-staging.json'
  ])
  assert.equal(upload.with['if-no-files-found'], 'error')
})

test('B1: a GPUI dispatch names a Beta release id (X.Y.Z-beta.N), checked before the build', () => {
  const step = sign.jobs['gpui-build'].steps.find((candidate) =>
    /^Verify the source is on protected main/.test(candidate.name)
  )
  // -cnotmatch: PowerShell's -notmatch ignores case, and the publish scripts do
  // not, so -BETA.1 must stop here rather than after a signing run (#3177 review).
  assert.ok(step.run.includes('-cnotmatch "^$escaped-beta\\.[1-9][0-9]*$"'))
  assert.doesNotMatch(step.run, /VIDEORC_RELEASE_ID -i?notmatch/)
  assert.doesNotMatch(step.run, /alpha/)
  // The gate's pattern, matched case-sensitively as -cnotmatch does.
  const pattern = (version, id) =>
    new RegExp(`^${version.replaceAll('.', '\\.')}-beta\\.[1-9][0-9]*$`).test(id)
  assert.ok(pattern('0.39.4', '0.39.4-beta.1'))
  for (const id of [
    '0.39.4',
    '0.39.4-alpha.1',
    '0.39.4-beta.0',
    '0.39.5-beta.1',
    '0.39.4-BETA.1',
    '0.39.4-Beta.1'
  ]) {
    assert.ok(!pattern('0.39.4', id), id)
  }
  // Every id the gate lets through, the publish scripts take, and the other way.
  for (const id of ['0.39.4-beta.1', '0.39.4-beta.12', '0.39.4-BETA.1', '0.39.4-Beta.1']) {
    assert.equal(pattern('0.39.4', id), GPUI_WINDOWS_RELEASE_ID.test(id), id)
  }
})

const pwsh = ['pwsh', 'powershell'].find(
  (shell) => spawnSync(shell, ['-NoProfile', '-Command', 'exit 0']).status === 0
)

test(
  'B1: PowerShell itself refuses -BETA.1 with the gate as written',
  { skip: pwsh ? false : 'no PowerShell on this host' },
  () => {
    const step = sign.jobs['gpui-build'].steps.find((candidate) =>
      /^Verify the source is on protected main/.test(candidate.name)
    )
    const condition = /if \((\$env:VIDEORC_RELEASE_ID -cnotmatch "[^"]+")\)/.exec(step.run)[1]
    const script = `$escaped = [regex]::Escape('0.39.4'); foreach ($id in @('0.39.4-beta.1', '0.39.4-BETA.1', '0.39.4-Beta.1', '0.39.4-alpha.1')) { $env:VIDEORC_RELEASE_ID = $id; if (${condition}) { "$id refused" } else { "$id accepted" } }`
    const result = spawnSync(pwsh, ['-NoProfile', '-NonInteractive', '-Command', script], {
      encoding: 'utf8'
    })
    assert.equal(result.status, 0, result.stderr)
    assert.deepEqual(result.stdout.trim().split(/\r?\n/), [
      '0.39.4-beta.1 accepted',
      '0.39.4-BETA.1 refused',
      '0.39.4-Beta.1 refused',
      '0.39.4-alpha.1 refused'
    ])
  }
)
