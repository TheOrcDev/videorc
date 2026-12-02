import { spawn } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { release } from 'node:os'
import { resolve } from 'node:path'

import {
  assertWindowsCandidateBindingUnchanged,
  assertWindowsCandidatePayloadIdentity,
  buildWindowsLocalGateSteps,
  classifyWindowsLocalGateStepExit,
  createWindowsLocalGateManifest,
  evaluateWindowsLocalGateHost,
  formatWindowsLocalGatePlan,
  revalidateInstalledWindowsCandidate,
  sanitizeWindowsLocalGateChildEnvironment,
  verifyInstalledWindowsCandidate,
  windowsCandidateBoundEnvironment,
  windowsLocalGateStepCandidateExecutable,
  windowsLocalGateOutputDir
} from './lib/windows-local-gates.mjs'
import { gpuiAppBinaryPath, smokeAppIsGpui } from './lib/app-launcher.mjs'
import {
  gpuiRunVerdict,
  gpuiStepDecision,
  gpuiWindowsGateSteps
} from './lib/gpui-windows-launch.mjs'
import { packagedAppPayloadIdentity } from './lib/performance-contract.mjs'
import { readWindowsPowerSource } from './lib/windows-power-source.mjs'
import { sha256File } from './lib/windows-alpha-release.mjs'

const repoRoot = resolve(import.meta.dirname, '..')
const dryRun = process.argv.includes('--dry-run') || process.argv.includes('--print-only')
const startedAt = new Date()
const installedCandidateExecutable = process.env.VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE?.trim()
const requireInstalledCandidate = process.env.VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED === '1'
// VIDEORC_APP=gpui (plan 260 WC-4.1): the same gates against the GPUI app. It is
// a rehearsal lane, never an acceptance run: the installed-candidate variables
// belong to the Electron release acceptance and are refused beside it.
const gpuiMode = smokeAppIsGpui(process.env)
const host = evaluateWindowsLocalGateHost({
  release: release(),
  // Same dev/lab escape hatch as the app's startup floor: lets Windows 10
  // boxes run the gates as an unsupported configuration.
  allowUnsupportedBuild:
    !requireInstalledCandidate && process.env.VIDEORC_ALLOW_UNSUPPORTED_WINDOWS === '1',
  requireKnownBuild: requireInstalledCandidate,
  powerSource: readWindowsPowerSource()
})
let candidateIdentity = null
let candidateBinding = null
if (gpuiMode && (requireInstalledCandidate || installedCandidateExecutable)) {
  host.ok = false
  host.failures.push(
    'VIDEORC_APP=gpui runs the GPUI rehearsal gates; the installed-candidate acceptance variables (VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE, VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED) are Electron release acceptance and cannot be combined with it'
  )
}
if (requireInstalledCandidate && !installedCandidateExecutable) {
  host.ok = false
  host.failures.push(
    'release acceptance requires VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE pointing at the installed signed candidate'
  )
}
if (installedCandidateExecutable && !requireInstalledCandidate) {
  host.ok = false
  host.failures.push(
    'VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE requires VIDEORC_WINDOWS_ACCEPTANCE_REQUIRE_INSTALLED=1'
  )
}
if (requireInstalledCandidate && installedCandidateExecutable) {
  try {
    candidateIdentity = await verifyInstalledWindowsCandidate({
      executablePath: installedCandidateExecutable,
      repoRoot,
      env: process.env
    })
    candidateBinding = {
      executablePath: candidateIdentity.executablePath,
      executableSha256: candidateIdentity.actualAppSha256,
      packagePayload: candidateIdentity.packagePayload
    }
  } catch (error) {
    host.ok = false
    host.failures.push(
      `installed candidate identity verification failed: ${error?.message ?? 'unexpected error'}`
    )
  }
}
const gpuiProfile = process.env.VIDEORC_DEV_BACKEND_PROFILE === 'release' ? 'release' : 'debug'
const gpuiBinary = gpuiAppBinaryPath({ env: process.env })
const steps = gpuiMode
  ? gpuiWindowsGateSteps({
      steps: buildWindowsLocalGateSteps({
        repoRoot,
        packagedAppExecutable: gpuiBinary,
        useExistingCandidate: true,
        // Evidence stays in the untracked output/ folder, never under docs/acceptance.
        acceptanceDir:
          process.env.VIDEORC_WINDOWS_ACCEPTANCE_DIR ?? 'output/windows-gpui-local-gates'
      }),
      binary: gpuiBinary,
      profile: gpuiProfile,
      platform: process.platform,
      ffmpegDir:
        process.env.VIDEORC_GPUI_FFMPEG_DIR ?? resolve(repoRoot, 'vendor/ffmpeg/windows-x64')
    })
  : buildWindowsLocalGateSteps({
      repoRoot,
      packagedAppExecutable: installedCandidateExecutable,
      useExistingCandidate: requireInstalledCandidate,
      acceptanceDir: process.env.VIDEORC_WINDOWS_ACCEPTANCE_DIR
    })
const outputDir = windowsLocalGateOutputDir(steps)
const manifest = createWindowsLocalGateManifest({
  host,
  steps,
  repoRoot,
  candidateIdentity,
  outputDir,
  platform: process.platform,
  arch: process.arch,
  release: release(),
  startedAt
})
if (gpuiMode) {
  // Not an acceptance record: a different kind, so nothing that reads
  // acceptance manifests can take it for one.
  manifest.kind = 'windows-local-gates-gpui'
  manifest.app = 'gpui'
  for (const [index, step] of steps.entries()) {
    if (step.skip) manifest.steps[index].skipReason = step.skip
  }
}
const childEnvironment = sanitizeWindowsLocalGateChildEnvironment(process.env)

console.log(formatWindowsLocalGatePlan({ host, steps }))
for (const [index, step] of steps.entries()) {
  if (step.skip) console.log(`[skip] ${index + 1}. ${step.label}: ${step.skip}`)
}

if (dryRun) {
  process.exit(0)
}

await mkdir(outputDir, { recursive: true })
await writeManifest()
console.log(`windows-local-gates: manifest ${manifest.evidence.runManifest}`)

if (!host.ok) {
  manifest.status = 'blocked'
  manifest.finishedAt = new Date().toISOString()
  await writeManifest()
  process.exit(1)
}

let blockedStep = null
let stoppedAt = null
for (const [index, step] of steps.entries()) {
  const manifestStep = manifest.steps[index]
  const stepStartedAt = Date.now()
  const decision = gpuiMode ? gpuiStepDecision(step, stoppedAt) : { action: 'run' }
  if (decision.action === 'skip') {
    manifestStep.status = 'skipped'
    manifestStep.skipReason = decision.reason
    console.log(`\n[windows-local-gates] ${step.label}: skipped (${decision.reason})`)
    await writeManifest()
    continue
  }
  manifestStep.status = 'running'
  manifestStep.startedAt = new Date(stepStartedAt).toISOString()
  await writeManifest()

  try {
    if (!gpuiMode) await bindCandidateStep(step, manifestStep)
    manifestStep.status = await runStep(step)
    if (manifestStep.status === 'blocked') {
      blockedStep = step
      manifest.status = 'blocked'
      manifestStep.error = { message: await blockedStepReason(step) }
    }
  } catch (error) {
    manifestStep.status = 'failed'
    manifestStep.error = {
      message: error?.message ?? String(error)
    }
    manifest.status = 'failed'
    manifest.finishedAt = new Date().toISOString()
    // The GPUI lane reports every smoke: a failed smoke is recorded and the run
    // goes on, except a failed build or launch check, which makes the rest moot.
    if (!gpuiMode) throw error
    console.error(`[windows-local-gates] ${step.label}: FAILED (${error?.message ?? error})`)
    if (step.stopOnFail) stoppedAt = step
  } finally {
    manifestStep.finishedAt = new Date().toISOString()
    manifestStep.durationMs = Date.now() - stepStartedAt
    await writeManifest()
  }
  if (blockedStep) break
}

if (gpuiMode) {
  const verdict = gpuiRunVerdict(manifest.steps)
  console.log('\n[windows-local-gates] GPUI app, per smoke:')
  for (const line of verdict.lines) console.log(`  ${line}`)
  console.log(
    `[windows-local-gates] GPUI: ${verdict.passed} passed, ${verdict.failed} failed, ${verdict.blocked} blocked, ${verdict.skipped} skipped`
  )
  if (verdict.status === 'failed') {
    manifest.status = 'failed'
    manifest.finishedAt = new Date().toISOString()
    await writeManifest()
    console.error('windows-local-gates (gpui): FAIL')
    process.exit(1)
  }
}
if (blockedStep) {
  manifest.finishedAt = new Date().toISOString()
  await writeManifest()
  console.error(`windows-local-gates: BLOCKED at ${blockedStep.label}`)
  process.exitCode = blockedStep.blockedExitCode
} else {
  manifest.status = 'passed'
  manifest.finishedAt = new Date().toISOString()
  if (requireInstalledCandidate) {
    try {
      await revalidateInstalledWindowsCandidate({
        expectedCandidate: candidateIdentity,
        repoRoot,
        env: process.env,
        platform: process.platform
      })
    } catch (error) {
      manifest.status = 'failed'
      manifest.error = {
        message: `final installed candidate revalidation failed: ${error?.message ?? String(error)}`
      }
      await writeManifest()
      throw error
    }
  }
  await writeManifest()
  console.log(gpuiMode ? 'windows-local-gates (gpui): PASS' : 'windows-local-gates: PASS')
}

function runStep(step) {
  return new Promise((resolveStep, rejectStep) => {
    console.log(`\n[windows-local-gates] ${step.label}`)
    const child = spawn(step.command, step.args, {
      cwd: repoRoot,
      env: {
        ...childEnvironment,
        ...step.env
      },
      shell: process.platform === 'win32',
      stdio: 'inherit'
    })

    child.on('error', rejectStep)
    child.on('exit', (code, signal) => {
      const outcome = classifyWindowsLocalGateStepExit(step, code)
      if (outcome === 'passed') {
        resolveStep('passed')
        return
      }
      if (outcome === 'blocked') {
        resolveStep('blocked')
        return
      }
      rejectStep(
        new Error(
          `${step.label} failed: ${step.command} ${step.args.join(' ')} exited with code=${code} signal=${signal}`
        )
      )
    })
  })
}

function writeManifest() {
  return writeFile(manifest.evidence.runManifest, `${JSON.stringify(manifest, null, 2)}\n`)
}

async function blockedStepReason(step) {
  if (step.blockedReportPath) {
    try {
      const report = JSON.parse(await readFile(step.blockedReportPath, 'utf8'))
      if (report?.status === 'blocked' && typeof report?.error?.message === 'string') {
        return report.error.message
      }
    } catch {
      // Fall through to the stable parent-level reason when evidence is unreadable.
    }
  }
  return `${step.label} reported a blocked physical-device prerequisite.`
}

async function bindCandidateStep(step, manifestStep) {
  const executablePath = windowsLocalGateStepCandidateExecutable(step)
  if (!executablePath) return

  const resolvedExecutable = resolve(executablePath)
  const observedBinding = await inspectPackagedCandidateBinding(resolvedExecutable)
  if (candidateBinding) {
    if (candidateBinding.executablePath !== resolvedExecutable) {
      throw new Error('Windows local gates cannot mix packaged candidate directories.')
    }
    assertWindowsCandidateBindingUnchanged(candidateBinding, observedBinding)
  } else {
    candidateBinding = observedBinding
    candidateIdentity = {
      payloadVerified: true,
      executablePath: resolvedExecutable,
      actualAppSha256: candidateBinding.executableSha256,
      packagePayload: candidateBinding.packagePayload
    }
  }
  const trustedEnvironment = windowsCandidateBoundEnvironment(candidateBinding)
  step.env = {
    ...step.env,
    ...trustedEnvironment
  }
  manifestStep.env = {
    ...manifestStep.env,
    ...trustedEnvironment
  }
  manifest.candidateIdentity = candidateIdentity
  await writeManifest()
}

async function inspectPackagedCandidateBinding(executablePath) {
  const [executableSha256, packagePayload] = await Promise.all([
    sha256File(executablePath),
    packagedAppPayloadIdentity(executablePath, { osPlatform: 'win32' })
  ])
  return {
    executablePath: resolve(executablePath),
    executableSha256,
    packagePayload: assertWindowsCandidatePayloadIdentity(packagePayload)
  }
}
