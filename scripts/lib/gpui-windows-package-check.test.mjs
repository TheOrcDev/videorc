// Gaps B6: the GPUI Windows package check fails a package with FFmpeg removed
// or with one unsigned PE, through the library and through
// `pnpm check:gpui-packaged-app -- --windows`.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { FFMPEG_DIR, FFMPEG_REQUIRED_FILES } from './gpui-windows-bundle.mjs'
import {
  GPUI_WINDOWS_REQUIRED_FILES,
  authenticodeStatuses,
  checkGpuiWindowsPackage,
  embeddedSignature,
  findPeFiles,
  looksLikePe
} from './gpui-windows-package-check.mjs'
import { SUBSYSTEM_WINDOWS_CUI, SUBSYSTEM_WINDOWS_GUI } from './windows-pe-imports.mjs'
import { defaultAuthenticode } from '../check-gpui-packaged-app-windows.mjs'

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const VERSION = '0.39.2'
const PUBLISHER = 'TheOrcDev'
/** A signed check: it must name the signer. */
const SIGNED = { version: VERSION, publisher: PUBLISHER }

/**
 * A minimal PE32+ image with no sections and no imports; `signed` appends a
 * WIN_CERTIFICATE (revision 2.0, PKCS_SIGNED_DATA) and points the security
 * directory at it, the way signtool lays out an Authenticode signature.
 */
function buildPe({ signed = true, subsystem = SUBSYSTEM_WINDOWS_CUI, dll = false } = {}) {
  const peOffset = 0x80
  const coff = peOffset + 4
  const optional = coff + 20
  const optionalSize = 240
  const headerEnd = optional + optionalSize
  const certOffset = Math.ceil(headerEnd / 8) * 8
  const cert = Buffer.alloc(16)
  cert.writeUInt32LE(16, 0)
  cert.writeUInt16LE(0x0200, 4)
  cert.writeUInt16LE(0x0002, 6)
  const buffer = Buffer.alloc(signed ? certOffset + cert.length : headerEnd)
  buffer.write('MZ', 0, 'latin1')
  buffer.writeUInt32LE(peOffset, 0x3c)
  buffer.write('PE\0\0', peOffset, 'latin1')
  buffer.writeUInt16LE(0x8664, coff)
  buffer.writeUInt16LE(0, coff + 2)
  buffer.writeUInt16LE(optionalSize, coff + 16)
  buffer.writeUInt16LE(0x22 | (dll ? 0x2000 : 0), coff + 18)
  buffer.writeUInt16LE(0x20b, optional)
  buffer.writeBigUInt64LE(0x140000000n, optional + 24)
  buffer.writeUInt16LE(subsystem, optional + 68)
  buffer.writeUInt32LE(16, optional + 108)
  if (signed) {
    buffer.writeUInt32LE(certOffset, optional + 112 + 4 * 8)
    buffer.writeUInt32LE(cert.length, optional + 112 + 4 * 8 + 4)
    cert.copy(buffer, certOffset)
  }
  return buffer
}

/** A whole, signed GPUI Windows staging folder. */
function makeStage(t, { signed = true } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'gpui-win-check-'))
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  const write = (relative, contents) => {
    const file = path.join(dir, ...relative.split('/'))
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, contents)
  }
  write('Videorc.exe', buildPe({ signed, subsystem: SUBSYSTEM_WINDOWS_GUI }))
  write('videorc-backend.exe', buildPe({ signed }))
  write('videorc-mcp.exe', buildPe({ signed }))
  write('videorc_wer_helper.dll', buildPe({ signed, dll: true }))
  write('resources/version.txt', `${VERSION}\n`)
  write('resources/icon.ico', Buffer.from([0, 0, 1, 0]))
  write(`${FFMPEG_DIR}/bin/ffmpeg.exe`, buildPe({ signed }))
  write(`${FFMPEG_DIR}/bin/ffprobe.exe`, buildPe({ signed }))
  write(`${FFMPEG_DIR}/bin/ffmpeg-capture.exe`, buildPe({ signed }))
  write(`${FFMPEG_DIR}/LICENSE.txt`, 'GNU GENERAL PUBLIC LICENSE\n')
  write(`${FFMPEG_DIR}/capture/MANIFEST.json`, '{}\n')
  return dir
}

const runCli = (args) =>
  spawnSync(process.execPath, [path.join(repo, 'scripts/check-gpui-packaged-app.mjs'), ...args], {
    encoding: 'utf8'
  })

/**
 * The Windows CLI with a stub for Get-AuthenticodeSignature that answers
 * Valid, by PUBLISHER, timestamped, for every file it is asked about: the
 * synthetic PEs carry a certificate table Windows can't verify (it answers
 * UnknownError), so the real check can't pass them. Runs on every OS.
 */
const runCliWithAuthenticodeStub = (args) =>
  spawnSync(
    process.execPath,
    [
      '--input-type=module',
      '-e',
      `const { run } = await import(${JSON.stringify(
        pathToFileURL(path.join(repo, 'scripts/check-gpui-packaged-app-windows.mjs')).href
      )})
run(${JSON.stringify(args)}, {
  authenticode: (_root, relatives) =>
    new Map(relatives.map((relative) => [relative, { status: 'Valid', publisher: ${JSON.stringify(
      PUBLISHER
    )}, timestamped: true }]))
})`
    ],
    { encoding: 'utf8' }
  )

test('the synthetic PE images read as signed and unsigned', () => {
  assert.ok(looksLikePe(buildPe()))
  assert.deepEqual(embeddedSignature(buildPe()), { embedded: true })
  assert.equal(embeddedSignature(buildPe({ signed: false })).embedded, false)
  assert.equal(embeddedSignature(Buffer.from('not a binary')).embedded, false)
})

test('a certificate table that is not Authenticode, or runs past the file, is not a signature', () => {
  const wrongType = buildPe()
  const at = wrongType.readUInt32LE(0x80 + 24 + 112 + 32)
  wrongType.writeUInt16LE(0x0001, at + 6)
  assert.equal(embeddedSignature(wrongType).reason, 'not an Authenticode certificate')
  const pastEnd = buildPe()
  pastEnd.writeUInt32LE(4096, 0x80 + 24 + 112 + 36)
  assert.equal(embeddedSignature(pastEnd).reason, 'certificate table outside the file')
})

test('the required files are the app binaries, the version file and the bundled FFmpeg', () => {
  for (const file of FFMPEG_REQUIRED_FILES) {
    assert.ok(GPUI_WINDOWS_REQUIRED_FILES.includes(`${FFMPEG_DIR}/${file}`), file)
  }
  for (const file of ['Videorc.exe', 'videorc-backend.exe', 'resources/version.txt']) {
    assert.ok(GPUI_WINDOWS_REQUIRED_FILES.includes(file), file)
  }
})

test('a whole signed package passes', (t) => {
  const dir = makeStage(t)
  const { problems, report } = checkGpuiWindowsPackage(dir, SIGNED)
  assert.deepEqual(problems, [])
  assert.equal(report.peFiles, 7)
  assert.equal(report.ffmpeg, true)
})

test('a package with FFmpeg removed fails', (t) => {
  const dir = makeStage(t)
  fs.rmSync(path.join(dir, ...FFMPEG_DIR.split('/')), { recursive: true })
  const { problems, report } = checkGpuiWindowsPackage(dir, SIGNED)
  assert.equal(report.ffmpeg, false)
  for (const file of FFMPEG_REQUIRED_FILES) {
    assert.ok(
      problems.some((problem) => problem.startsWith(`${FFMPEG_DIR}/${file} is missing`)),
      file
    )
  }
  assert.match(problems.join('\n'), /cannot record/)
})

test('a package missing only ffprobe fails, even unsigned', (t) => {
  const dir = makeStage(t, { signed: false })
  fs.rmSync(path.join(dir, ...`${FFMPEG_DIR}/bin/ffprobe.exe`.split('/')))
  const { problems } = checkGpuiWindowsPackage(dir, { version: VERSION, allowUnsigned: true })
  assert.deepEqual(problems, [
    `${FFMPEG_DIR}/bin/ffprobe.exe is missing: without the bundled FFmpeg the app cannot record`
  ])
})

test('one unsigned PE fails the package, whatever its extension', (t) => {
  const dir = makeStage(t)
  fs.writeFileSync(
    path.join(dir, ...`${FFMPEG_DIR}/bin/ffmpeg-capture.exe`.split('/')),
    buildPe({ signed: false })
  )
  const { problems, report } = checkGpuiWindowsPackage(dir, SIGNED)
  assert.deepEqual(problems, [
    `${FFMPEG_DIR}/bin/ffmpeg-capture.exe is not signed (no certificate table)`
  ])
  assert.deepEqual(report.unsigned, [`${FFMPEG_DIR}/bin/ffmpeg-capture.exe`])

  // A PE hiding under another name is still found and must be signed.
  const other = makeStage(t)
  fs.writeFileSync(path.join(other, 'resources', 'helper.bin'), buildPe({ signed: false }))
  assert.ok(findPeFiles(other).includes('resources/helper.bin'))
  assert.deepEqual(checkGpuiWindowsPackage(other, SIGNED).problems, [
    'resources/helper.bin is not signed (no certificate table)'
  ])
})

test('--allow-unsigned passes an unsigned package but still checks the version', (t) => {
  const dir = makeStage(t, { signed: false })
  assert.deepEqual(
    checkGpuiWindowsPackage(dir, { version: VERSION, allowUnsigned: true }).problems,
    []
  )
  assert.deepEqual(
    checkGpuiWindowsPackage(dir, { version: '0.40.0', allowUnsigned: true }).problems,
    [`resources/version.txt says ${VERSION}, expected 0.40.0`]
  )
})

test('on Windows the Authenticode answer must be Valid, timestamped, by the publisher', (t) => {
  const dir = makeStage(t)
  const answer = (overrides) => (root, relatives) =>
    new Map(
      relatives.map((relative) => [
        relative,
        {
          status: 'Valid',
          publisher: 'TheOrcDev',
          timestamped: true,
          ...(relative === 'videorc-mcp.exe' ? overrides : {})
        }
      ])
    )
  const check = (overrides, publisher = 'TheOrcDev') =>
    checkGpuiWindowsPackage(dir, { version: VERSION, publisher, authenticode: answer(overrides) })
      .problems
  assert.deepEqual(check({}), [])
  assert.deepEqual(check({ status: 'HashMismatch' }), [
    'videorc-mcp.exe: Authenticode HashMismatch, not Valid'
  ])
  assert.deepEqual(check({ publisher: 'Someone Else' }), [
    'videorc-mcp.exe: signed by Someone Else, expected TheOrcDev'
  ])
  assert.deepEqual(check({ timestamped: false }), [
    'videorc-mcp.exe: the signature has no timestamp'
  ])
})

test('a placeholder .exe or .dll is refused, signed check or not', (t) => {
  for (const name of [
    'videorc-backend.exe',
    `${FFMPEG_DIR}/bin/ffprobe.exe`,
    'videorc_wer_helper.dll'
  ]) {
    const dir = makeStage(t, { signed: false })
    fs.writeFileSync(path.join(dir, ...name.split('/')), '')
    const unsigned = checkGpuiWindowsPackage(dir, { version: VERSION, allowUnsigned: true })
    assert.deepEqual(unsigned.problems, [`${name} is not a Windows PE binary`], name)
    const signedDir = makeStage(t)
    fs.writeFileSync(path.join(signedDir, ...name.split('/')), 'not a binary\n')
    assert.deepEqual(
      checkGpuiWindowsPackage(signedDir, SIGNED).problems,
      [`${name} is not a Windows PE binary`],
      name
    )
  }
  // An extra stub anywhere in the tree is refused too.
  const dir = makeStage(t, { signed: false })
  fs.writeFileSync(path.join(dir, 'resources', 'stub.dll'), 'MZ')
  assert.deepEqual(
    checkGpuiWindowsPackage(dir, { version: VERSION, allowUnsigned: true }).problems,
    ['resources/stub.dll is not a Windows PE binary']
  )
})

test('the signed check refuses to run without a publisher', (t) => {
  const dir = makeStage(t)
  const problem =
    'the signed check needs --publisher (the expected Authenticode signer); pass --allow-unsigned for an unsigned build'
  assert.deepEqual(checkGpuiWindowsPackage(dir, { version: VERSION }).problems, [problem])
  // Also with the Windows Authenticode answer present: any valid signer
  // would otherwise pass.
  const anySigner = (root, relatives) =>
    new Map(relatives.map((r) => [r, { status: 'Valid', publisher: 'Anyone', timestamped: true }]))
  let asked = false
  const ask = (root, relatives) => {
    asked = true
    return anySigner(root, relatives)
  }
  assert.deepEqual(checkGpuiWindowsPackage(dir, { version: VERSION, authenticode: ask }).problems, [
    problem
  ])
  assert.equal(asked, false)
  assert.equal(
    checkGpuiWindowsPackage(dir, { version: VERSION, allowUnsigned: true }).problems.length,
    0
  )
  const cli = runCli(['--windows', '--app', dir, '--version', VERSION])
  assert.equal(cli.status, 1)
  assert.match(cli.stderr, /the signed check needs --publisher/)
})

test('the W199 import rules apply: the app must be a GUI binary', (t) => {
  const dir = makeStage(t)
  fs.writeFileSync(path.join(dir, 'Videorc.exe'), buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI }))
  assert.match(checkGpuiWindowsPackage(dir, SIGNED).problems.join('\n'), /WINDOWS_GUI/)
})

test('pnpm check:gpui-packaged-app -- --windows exits 1 without FFmpeg or with an unsigned PE', (t) => {
  const whole = makeStage(t)
  const ok = runCliWithAuthenticodeStub([
    '--windows',
    '--app',
    whole,
    '--version',
    VERSION,
    '--publisher',
    PUBLISHER
  ])
  assert.equal(ok.status, 0, ok.stderr)
  assert.match(
    ok.stdout,
    /check:gpui-packaged-app: OK \(Windows, 7 PE files, embedded \+ Authenticode\)/
  )

  const noFfmpeg = makeStage(t)
  fs.rmSync(path.join(noFfmpeg, ...FFMPEG_DIR.split('/')), { recursive: true })
  const missing = runCli(['--windows', '--app', noFfmpeg, '--version', VERSION, '--allow-unsigned'])
  assert.equal(missing.status, 1)
  assert.match(missing.stderr, /resources\/ffmpeg\/bin\/ffmpeg\.exe is missing/)

  const oneUnsigned = makeStage(t)
  fs.writeFileSync(path.join(oneUnsigned, 'videorc-backend.exe'), buildPe({ signed: false }))
  const unsigned = runCliWithAuthenticodeStub([
    '--windows',
    '--app',
    oneUnsigned,
    '--version',
    VERSION,
    '--publisher',
    PUBLISHER
  ])
  assert.equal(unsigned.status, 1)
  assert.match(unsigned.stderr, /videorc-backend\.exe is not signed/)
  // The other six are signed: the unsigned one is the only problem.
  assert.equal(unsigned.stderr.trim().split('\n').length, 1, unsigned.stderr)
})

test('a run reads Authenticode on Windows only, unless a test passes a stub', () => {
  assert.equal(defaultAuthenticode('win32'), authenticodeStatuses)
  assert.equal(defaultAuthenticode('linux'), undefined)
  assert.equal(defaultAuthenticode('darwin'), undefined)
})

test('the Authenticode probe asks PowerShell about every file in one call, in order', () => {
  const calls = []
  const run = (command, args, options) => {
    calls.push({ command, args, options })
    const paths = JSON.parse(options.env.VIDEORC_PACKAGE_CHECK_PATHS)
    return {
      status: 0,
      stdout: JSON.stringify(
        paths.map((file, index) => ({
          path: file,
          status: index === 0 ? 'Valid' : 'NotSigned',
          publisher: index === 0 ? 'TheOrcDev' : null,
          timestamped: index === 0
        }))
      )
    }
  }
  const statuses = authenticodeStatuses(
    'C:\\stage',
    ['Videorc.exe', 'resources/ffmpeg/bin/ffmpeg.exe'],
    run
  )
  assert.equal(calls.length, 1)
  assert.equal(calls[0].command, 'pwsh')
  assert.match(calls[0].args.at(-1), /Get-AuthenticodeSignature -LiteralPath \$_/)
  assert.deepEqual(statuses.get('Videorc.exe'), {
    status: 'Valid',
    publisher: 'TheOrcDev',
    timestamped: true
  })
  assert.equal(statuses.get('resources/ffmpeg/bin/ffmpeg.exe').status, 'NotSigned')
  // One file: ConvertTo-Json prints an object, not an array.
  const single = authenticodeStatuses('C:\\stage', ['Videorc.exe'], () => ({
    status: 0,
    stdout: JSON.stringify({
      path: 'x',
      status: 'Valid',
      publisher: 'TheOrcDev',
      timestamped: true
    })
  }))
  assert.equal(single.get('Videorc.exe').status, 'Valid')
  assert.throws(
    () =>
      authenticodeStatuses('C:\\stage', ['Videorc.exe'], () => ({
        status: 1,
        stdout: '',
        stderr: 'boom'
      })),
    /Get-AuthenticodeSignature failed: boom/
  )
})

test('both GPUI Windows workflows run the package check; only the signing job requires signatures', async () => {
  const { load } = await import('js-yaml')
  const read = (file) => fs.readFileSync(path.join(repo, file), 'utf8')
  const sign = load(read('.github/workflows/sign-windows-alpha.yml'))
  const handoff = sign.jobs['gpui-build'].steps.find((step) => step.id === 'handoff')
  for (const file of ['ffmpeg.exe', 'ffprobe.exe', 'ffmpeg-capture.exe']) {
    assert.ok(handoff.run.includes(`'resources/ffmpeg/bin/${file}'`), file)
  }
  assert.match(
    handoff.run,
    /node scripts\/check-gpui-packaged-app\.mjs --windows --app \$stageRoot --version \$env:VERSION --allow-unsigned\n\s*if \(\$LASTEXITCODE -ne 0\) \{ throw/
  )

  const steps = sign.jobs['gpui-sign'].steps
  const names = steps.map((step) => step.name)
  const check = steps.find((step) => /^Check the signed GPUI staging folder/.test(step.name))
  assert.ok(check, 'the signing job has no signed staging check')
  assert.match(
    check.run,
    /node scripts\/check-gpui-packaged-app\.mjs --windows --app \$stageRoot --version \$env:VERSION --publisher \$env:VIDEORC_WINDOWS_PUBLISHER_NAME\n\s*if \(\$LASTEXITCODE -ne 0\) \{ throw/
  )
  assert.doesNotMatch(check.run, /--allow-unsigned/)
  assert.equal(check.if, undefined)
  const signStep = names.findIndex((name) => /^Sign staged GPUI/.test(name))
  const upload = names.findIndex((name) => /^Upload the signed GPUI installer/.test(name))
  assert.ok(signStep < names.indexOf(check.name) && names.indexOf(check.name) < upload)

  const gpuiWindows = load(read('.github/workflows/gpui-windows.yml'))
  const smokeSteps = gpuiWindows.jobs['gpui-windows'].steps
  const packageCheck = smokeSteps.find((step) => step.id === 'package-check')
  assert.match(
    packageCheck.run,
    /node scripts\/check-gpui-packaged-app\.mjs --windows --app target\/gpui-package\/windows\/win-unpacked --allow-unsigned\n\s*exit \$LASTEXITCODE/
  )
  const ids = smokeSteps.map((step) => step.id)
  assert.ok(ids.indexOf('package') < ids.indexOf('package-check'))
  assert.ok(ids.indexOf('package-check') < ids.indexOf('install'))
  const install = smokeSteps.find((step) => step.id === 'install')
  assert.match(install.run, /resources\\ffmpeg\\bin\\ffmpeg\.exe/)
})
