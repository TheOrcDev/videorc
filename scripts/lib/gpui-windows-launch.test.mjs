import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  gpuiAppBinaryPath,
  launchDevApp,
  processGroupExists,
  signalProcessGroup
} from './app-launcher.mjs'
import { ancestorPids, parentLookup, parseWindowsProcessTable } from './app-run-lock.mjs'
import {
  gpuiBinaryNames,
  gpuiFfmpegPaths,
  gpuiGateSkipReason,
  gpuiLaunchProblems,
  gpuiRunVerdict,
  gpuiSiblingPaths,
  gpuiStepDecision,
  gpuiWindowsGateSteps
} from './gpui-windows-launch.mjs'
import { buildWindowsLocalGateSteps } from './windows-local-gates.mjs'

const WIN_BINARY = 'C:\\work\\videorc\\target\\debug\\Videorc.exe'

test('the three executables carry .exe on Windows and nothing elsewhere', () => {
  assert.deepEqual(gpuiBinaryNames('win32'), {
    app: 'Videorc.exe',
    backend: 'videorc-backend.exe',
    mcp: 'videorc-mcp.exe'
  })
  assert.deepEqual(gpuiBinaryNames('darwin'), {
    app: 'Videorc',
    backend: 'videorc-backend',
    mcp: 'videorc-mcp'
  })
})

test('the launcher’s default binary on Windows is Videorc.exe in the profile’s folder', () => {
  const debug = gpuiAppBinaryPath({ env: {}, platform: 'win32' })
  assert.match(debug, /[\\/]target[\\/]debug[\\/]Videorc\.exe$/)
  const release = gpuiAppBinaryPath({
    env: { VIDEORC_DEV_BACKEND_PROFILE: 'release' },
    platform: 'win32'
  })
  assert.match(release, /[\\/]target[\\/]release[\\/]Videorc\.exe$/)
  assert.equal(
    gpuiAppBinaryPath({ env: { VIDEORC_GPUI_APP_BINARY: WIN_BINARY }, platform: 'win32' }),
    WIN_BINARY
  )
})

test('the backend and the MCP bridge are looked for beside the app, with Windows paths', () => {
  assert.deepEqual(gpuiSiblingPaths({ binary: WIN_BINARY, platform: 'win32' }), {
    app: WIN_BINARY,
    backend: 'C:\\work\\videorc\\target\\debug\\videorc-backend.exe',
    mcp: 'C:\\work\\videorc\\target\\debug\\videorc-mcp.exe'
  })
  // A folder with a space (an installed copy) stays one path.
  assert.equal(
    gpuiSiblingPaths({
      binary: 'C:\\Program Files\\Videorc\\Videorc.exe',
      platform: 'win32'
    }).backend,
    'C:\\Program Files\\Videorc\\videorc-backend.exe'
  )
  assert.equal(
    gpuiSiblingPaths({ binary: '/x/target/debug/Videorc', platform: 'darwin' }).backend,
    '/x/target/debug/videorc-backend'
  )
})

const existsIn =
  (...present) =>
  (path) =>
    present.includes(path)

test('a launch with everything beside the app has no problem and no warning', () => {
  const siblings = gpuiSiblingPaths({ binary: WIN_BINARY, platform: 'win32' })
  assert.deepEqual(
    gpuiLaunchProblems({
      binary: WIN_BINARY,
      platform: 'win32',
      exists: existsIn(WIN_BINARY, siblings.backend, siblings.mcp)
    }),
    { problems: [], warnings: [] }
  )
})

test('each missing piece is named, and only a missing app or backend stops the launch', () => {
  const siblings = gpuiSiblingPaths({ binary: WIN_BINARY, platform: 'win32' })
  const noApp = gpuiLaunchProblems({ binary: WIN_BINARY, platform: 'win32', exists: existsIn() })
  assert.equal(noApp.problems.length, 1)
  assert.match(noApp.problems[0], /does not exist: build it with `cargo build -p videorc-app`/)

  const noBackend = gpuiLaunchProblems({
    binary: WIN_BINARY,
    platform: 'win32',
    exists: existsIn(WIN_BINARY, siblings.mcp)
  })
  assert.equal(noBackend.problems.length, 1)
  assert.match(noBackend.problems[0], /videorc-backend\.exe is missing beside the app/)

  // --backend names it: the sibling is not needed.
  assert.deepEqual(
    gpuiLaunchProblems({
      binary: WIN_BINARY,
      platform: 'win32',
      exists: existsIn(WIN_BINARY, siblings.mcp),
      backendGiven: true
    }).problems,
    []
  )

  const noMcp = gpuiLaunchProblems({
    binary: WIN_BINARY,
    platform: 'win32',
    exists: existsIn(WIN_BINARY, siblings.backend)
  })
  assert.deepEqual(noMcp.problems, [])
  assert.match(noMcp.warnings[0], /videorc-mcp\.exe is missing/)
})

test('a Windows binary without .exe is refused before Node fails to find it', () => {
  const bare = 'C:\\work\\videorc\\target\\debug\\Videorc'
  const { problems } = gpuiLaunchProblems({
    binary: bare,
    platform: 'win32',
    exists: existsIn(bare)
  })
  assert.match(problems.join('\n'), /must end in \.exe on Windows/)
})

test('the bundled FFmpeg tools are bin\\ffmpeg.exe and bin\\ffprobe.exe', () => {
  assert.deepEqual(
    gpuiFfmpegPaths({
      ffmpegDir: 'C:\\work\\videorc\\vendor\\ffmpeg\\windows-x64',
      platform: 'win32'
    }),
    {
      ffmpeg: 'C:\\work\\videorc\\vendor\\ffmpeg\\windows-x64\\bin\\ffmpeg.exe',
      ffprobe: 'C:\\work\\videorc\\vendor\\ffmpeg\\windows-x64\\bin\\ffprobe.exe'
    }
  )
})

test('the Windows process table (PowerShell CSV) gives each process its parent', () => {
  const csv = '"ProcessId","ParentProcessId"\r\n"4","0"\r\n"812","4"\r\n"5120","812"\r\n"junk"\r\n'
  const table = parseWindowsProcessTable(csv)
  assert.equal(table.get(5120), 812)
  assert.equal(table.get(812), 4)
  assert.equal(table.size, 3)
  assert.equal(parseWindowsProcessTable('').size, 0)
})

test('on Windows the lock finds the lane shell above this process without ps', () => {
  const calls = []
  const lookup = parentLookup({
    platform: 'win32',
    execFile: (command, args) => {
      calls.push([command, args[0]])
      return '"ProcessId","ParentProcessId"\r\n"300","200"\r\n"200","100"\r\n"100","1"\r\n'
    }
  })
  // The whole chain from one snapshot; nothing POSIX is run.
  assert.deepEqual(ancestorPids(300, lookup), [200, 100])
  assert.equal(calls.length, 1)
  assert.equal(calls[0][0], 'powershell.exe')
  assert.ok(!calls.some(([command]) => command === 'ps'))
})

test('a PowerShell that fails is no ancestor, and the lock then waits for the holder', () => {
  const lookup = parentLookup({
    platform: 'win32',
    execFile: () => {
      throw new Error('powershell is not available')
    }
  })
  assert.deepEqual(ancestorPids(300, lookup), [])
})

test('on POSIX the lookup is still ps', () => {
  const seen = []
  const lookup = parentLookup({
    platform: 'darwin',
    execFile: (command, args) => {
      seen.push([command, ...args])
      return '42\n'
    }
  })
  assert.equal(lookup(7), 42)
  assert.deepEqual(seen[0], ['ps', '-p', '7', '-o', 'ppid='])
})

test('Windows stops a recorded pid’s whole tree with taskkill /T /F, never by name', () => {
  const calls = []
  const result = signalProcessGroup(4321, { kill() {} }, 'SIGTERM', {
    platform: 'win32',
    execFile: (command, args) => calls.push([command, ...args])
  })
  assert.deepEqual(calls, [['taskkill', '/PID', '4321', '/T', '/F']])
  assert.deepEqual(result, { forced: true })
})

test('when taskkill finds nothing, the child handle is signalled as a last resort', () => {
  const killed = []
  const result = signalProcessGroup(4321, { kill: (signal) => killed.push(signal) }, 'SIGKILL', {
    platform: 'win32',
    execFile: () => {
      throw new Error('process not found')
    }
  })
  assert.deepEqual(killed, ['SIGKILL'])
  assert.deepEqual(result, { forced: false })
})

test('a recorded pid on Windows is checked as itself, on POSIX as its group', () => {
  const checked = []
  const kill = (target, signal) => checked.push([target, signal])
  assert.equal(processGroupExists(4321, { platform: 'win32', kill }), true)
  assert.equal(processGroupExists(4321, { platform: 'linux', kill }), true)
  assert.deepEqual(checked, [
    [4321, 0],
    [-4321, 0]
  ])
  const gone = () => {
    throw Object.assign(new Error('no such process'), { code: 'ESRCH' })
  }
  assert.equal(processGroupExists(4321, { platform: 'win32', kill: gone }), false)
})

const electronSteps = () =>
  buildWindowsLocalGateSteps({
    repoRoot: 'C:\\work\\videorc',
    useExistingCandidate: true,
    packagedAppExecutable: 'C:\\x\\Videorc.exe'
  })

test('the GPUI gates skip the Electron-only steps by name and say why', () => {
  const steps = gpuiWindowsGateSteps({
    steps: electronSteps(),
    binary: WIN_BINARY,
    ffmpegDir: 'C:\\work\\videorc\\vendor\\ffmpeg\\windows-x64'
  })
  const protectedRtmpLabels = [
    'protected physical Windows RTMP matrix (forced D3D11/MF)',
    'protected physical Windows RTMP matrix (automatic default)'
  ]
  const skipped = steps.filter((step) => step.skip).map((step) => step.label)
  assert.deepEqual(skipped, [
    'desktop unit tests',
    'verify packaged capture worker and source manifests',
    'packaged recording and bundled-background smoke',
    'native Windows ScreenOnly D3D11 background-scene smoke',
    ...protectedRtmpLabels,
    'strict Windows support-bundle verification'
  ])
  for (const step of steps.filter((candidate) => candidate.skip)) {
    assert.ok(step.skip.length > 10, step.label)
  }
  for (const label of protectedRtmpLabels) {
    assert.match(gpuiGateSkipReason(label), /signed Electron NSIS candidate.*--gate/, label)
  }
  assert.match(
    gpuiGateSkipReason('native Windows ScreenOnly D3D11 background-scene smoke'),
    /packaged GPUI app/
  )
  // Only the background variant needs the package: its siblings still run.
  assert.equal(gpuiGateSkipReason('native Windows ScreenOnly D3D11 zero-copy smoke'), null)
  assert.equal(gpuiGateSkipReason('native Windows ScreenOnly D3D11 scene-edit smoke'), null)
  assert.equal(gpuiGateSkipReason('physical Windows live microphone controls smoke'), null)
})

test('the app-driven smokes run the GPUI binary with the GPUI app’s environment', () => {
  const steps = gpuiWindowsGateSteps({
    steps: electronSteps(),
    binary: WIN_BINARY,
    ffmpegDir: 'C:\\work\\videorc\\vendor\\ffmpeg\\windows-x64'
  })
  const driven = steps.filter((step) => !step.skip && step.env?.VIDEORC_APP === 'gpui')
  assert.ok(driven.length >= 9, `app-driven steps: ${driven.length}`)
  for (const step of driven) {
    assert.equal(step.env.VIDEORC_GPUI_APP_BINARY, WIN_BINARY, step.label)
    if ('VIDEORC_PERF_APP_EXECUTABLE' in step.env) {
      assert.equal(step.env.VIDEORC_PERF_APP_EXECUTABLE, WIN_BINARY, step.label)
      assert.equal(
        step.env.VIDEORC_SMOKE_FFMPEG_PATH,
        'C:\\work\\videorc\\vendor\\ffmpeg\\windows-x64\\bin\\ffmpeg.exe',
        step.label
      )
    }
  }
  assert.ok(driven.some((step) => /process lifecycle/.test(step.label)))
  assert.ok(driven.some((step) => /native Windows ScreenOnly/.test(step.label)))
  // Nothing in a GPUI step still points at Electron's packaged resources.
  assert.ok(
    !JSON.stringify(steps.filter((step) => !step.skip)).includes('C:\\\\x\\\\'),
    'no step names the Electron candidate'
  )
})

test('the backend-only steps run first, then the build and the launch check, then the app-driven ones', () => {
  const steps = gpuiWindowsGateSteps({
    steps: electronSteps(),
    binary: WIN_BINARY,
    ffmpegDir: 'D:\\ffmpeg',
    profile: 'release'
  })
  const labels = steps.map((step) => step.label)
  const build = labels.indexOf('build the GPUI app and its backend')
  const check = labels.indexOf('check the GPUI app and the files beside it')
  // The check is itself an app step (it carries the app's environment), so it is
  // the first of them; the first real smoke follows it.
  const firstApp = steps.findIndex((step) => !step.skip && step.env?.VIDEORC_APP === 'gpui')
  const firstSmoke = steps.findIndex(
    (step, index) => index > check && !step.skip && step.env?.VIDEORC_APP === 'gpui'
  )
  assert.ok(build > 0 && check === build + 1 && firstApp === check && firstSmoke === check + 1)
  assert.deepEqual(steps[build].args, [
    'build',
    '--release',
    '-p',
    'videorc-backend',
    '-p',
    'videorc-app'
  ])
  assert.deepEqual(steps[check].args, ['scripts/check-gpui-launch.mjs'])
  assert.equal(steps[check].env.VIDEORC_GPUI_APP_BINARY, WIN_BINARY)
  assert.equal(steps[firstSmoke].env.VIDEORC_DEV_BACKEND_PROFILE, 'release')
  // The Rust tests stay before the build, as in Electron's list.
  assert.ok(labels.indexOf('complete Windows backend test suite') < build)
})

test('a step the GPUI app cannot take is skipped by name; after a failed build every app step is moot', () => {
  const steps = gpuiWindowsGateSteps({
    steps: electronSteps(),
    binary: WIN_BINARY,
    ffmpegDir: 'D:\\ffmpeg'
  })
  const byLabel = (label) => steps.find((step) => step.label === label)
  assert.deepEqual(gpuiStepDecision(byLabel('desktop unit tests')), {
    action: 'skip',
    reason: 'tests Electron’s renderer and main process (apps/desktop)'
  })
  assert.deepEqual(gpuiStepDecision(byLabel('complete Windows backend test suite')), {
    action: 'run'
  })
  const smoke = byLabel('native Windows ScreenOnly D3D11 zero-copy smoke')
  assert.deepEqual(gpuiStepDecision(smoke), { action: 'run' })
  const build = byLabel('build the GPUI app and its backend')
  assert.equal(build.stopOnFail, true)
  assert.equal(byLabel('check the GPUI app and the files beside it').stopOnFail, true)
  assert.deepEqual(gpuiStepDecision(smoke, build), {
    action: 'skip',
    reason: 'not run: build the GPUI app and its backend failed'
  })
  // Backend-only steps are not app-driven: a failed build does not make them moot.
  assert.deepEqual(gpuiStepDecision(byLabel('complete Windows backend clippy'), build), {
    action: 'run'
  })
})

test('the verdict reports each smoke and fails only on a failure, never counting skips as passes', () => {
  const steps = [
    { label: 'a', status: 'passed' },
    { label: 'b', status: 'failed', error: { message: 'exited with code=1' } },
    { label: 'c', status: 'skipped', skipReason: 'Electron only' },
    { label: 'd', status: 'passed' }
  ]
  const verdict = gpuiRunVerdict(steps)
  assert.equal(verdict.status, 'failed')
  assert.deepEqual([verdict.passed, verdict.failed, verdict.skipped, verdict.blocked], [2, 1, 1, 0])
  assert.match(verdict.lines[1], /^failed\s+b \(exited with code=1\)$/)
  assert.match(verdict.lines[2], /^skipped\s+c \(Electron only\)$/)
  assert.equal(gpuiRunVerdict(steps.filter((step) => step.status !== 'failed')).status, 'passed')
  assert.equal(gpuiRunVerdict([{ label: 'x', status: 'blocked' }]).status, 'blocked')
  assert.equal(
    gpuiRunVerdict([{ label: 'x', status: 'skipped', skipReason: 'r' }]).status,
    'passed'
  )
})

const runner = fileURLToPath(new URL('../smoke-local-gates-windows.mjs', import.meta.url))
const dryRun = (env) =>
  spawnSync(process.execPath, [runner, '--dry-run'], {
    encoding: 'utf8',
    env: { ...process.env, VIDEORC_APP: '', VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE: '', ...env }
  })

test('the Windows gate runner’s GPUI plan: skips named, evidence outside docs/acceptance', () => {
  const run = dryRun({ VIDEORC_APP: 'gpui' })
  assert.equal(run.status, 0, run.stderr)
  assert.match(run.stdout, /build the GPUI app and its backend: cargo build/)
  assert.match(
    run.stdout,
    /check the GPUI app and the files beside it: node scripts[\\/]check-gpui-launch\.mjs/
  )
  assert.match(run.stdout, /\[skip\] 1\. desktop unit tests: tests Electron/)
  assert.match(run.stdout, /VIDEORC_APP=gpui/)
  assert.match(run.stdout, /output[\\/]windows-gpui-local-gates/)
  assert.doesNotMatch(run.stdout, /docs[\\/]acceptance[\\/]artifacts/)
})

test('the Windows gate runner’s Electron plan is unchanged: no GPUI step, no skip', () => {
  const run = dryRun({})
  assert.equal(run.status, 0, run.stderr)
  assert.doesNotMatch(run.stdout, /GPUI|VIDEORC_APP=gpui|\[skip\]/)
  assert.match(run.stdout, /1\. desktop unit tests: pnpm --filter @videorc\/desktop test/)
})

test('the GPUI gates refuse to run beside the installed-candidate acceptance variables', () => {
  const run = dryRun({
    VIDEORC_APP: 'gpui',
    VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE: 'C:\\Videorc\\Videorc.exe'
  })
  assert.equal(run.status, 0, run.stderr)
  assert.match(run.stdout, /\[blocked\] host: .*VIDEORC_APP=gpui runs the GPUI rehearsal gates/)
})

function fakeGpuiFolder({ backend = true, mcp = true } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'videorc-gpui-launch-test-'))
  const names = gpuiBinaryNames(process.platform)
  mkdirSync(dir, { recursive: true })
  writeFileSync(join(dir, names.app), 'app')
  if (backend) writeFileSync(join(dir, names.backend), 'backend')
  if (mcp) writeFileSync(join(dir, names.mcp), 'mcp')
  return { dir, binary: join(dir, names.app) }
}

const checkScript = fileURLToPath(new URL('../check-gpui-launch.mjs', import.meta.url))

test('check-gpui-launch passes a folder with the app and its backend, and fails one without', () => {
  const whole = fakeGpuiFolder()
  const noBackend = fakeGpuiFolder({ backend: false })
  const noMcp = fakeGpuiFolder({ mcp: false })
  try {
    const run = (binary) =>
      spawnSync(process.execPath, [checkScript, '--binary', binary], { encoding: 'utf8' })
    const ok = run(whole.binary)
    assert.equal(ok.status, 0, ok.stderr)
    assert.match(ok.stdout, /\[gpui-launch\] ok/)
    const bad = run(noBackend.binary)
    assert.equal(bad.status, 1)
    assert.match(bad.stderr, /videorc-backend(\.exe)? is missing beside the app/)
    // The bridge is optional: a warning, exit 0.
    const warned = run(noMcp.binary)
    assert.equal(warned.status, 0)
    assert.match(warned.stderr, /videorc-mcp(\.exe)? is missing/)
    assert.equal(run(join(whole.dir, 'nope')).status, 1)
  } finally {
    for (const { dir } of [whole, noBackend, noMcp]) rmSync(dir, { recursive: true, force: true })
  }
})

test('launchDevApp says what is missing before it spawns the GPUI app', async () => {
  const { dir, binary } = fakeGpuiFolder({ backend: false })
  try {
    await assert.rejects(
      launchDevApp({
        env: {
          VIDEORC_APP: 'gpui',
          VIDEORC_GPUI_APP_BINARY: binary,
          VIDEORC_APP_RUN_LOCK: 'off',
          VIDEORC_SMOKE_HOST_LOCK: '0'
        },
        timeoutMs: 2_000
      }),
      /The GPUI app cannot start:\n- .*videorc-backend(\.exe)? is missing beside the app/s
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the binary never travels on a command line: cmd.exe would split its spaces and run its metacharacters', () => {
  const hostile = 'C:\\Program Files\\Videorc & calc\\Videorc.exe'
  const steps = gpuiWindowsGateSteps({
    steps: electronSteps(),
    binary: hostile,
    ffmpegDir: 'C:\\Program Files\\ffmpeg'
  })
  for (const step of steps.filter((candidate) => !candidate.skip)) {
    assert.ok(!step.args.some((arg) => arg.includes(hostile)), `${step.label}: binary in args`)
  }
  const check = steps.find((step) => step.label === 'check the GPUI app and the files beside it')
  assert.equal(check.env.VIDEORC_GPUI_APP_BINARY, hostile)
  // And the check reads it from there.
  assert.equal(gpuiAppBinaryPath({ env: check.env, platform: 'win32' }), hostile)
})

test('after a failed build the launch check is moot, and does not replace the build as the reason', () => {
  const steps = gpuiWindowsGateSteps({
    steps: electronSteps(),
    binary: WIN_BINARY,
    ffmpegDir: 'D:\\ffmpeg'
  })
  const build = steps.find((step) => step.label === 'build the GPUI app and its backend')
  const check = steps.find((step) => step.label === 'check the GPUI app and the files beside it')
  assert.deepEqual(gpuiStepDecision(check, build), {
    action: 'skip',
    reason: 'not run: build the GPUI app and its backend failed'
  })
  assert.deepEqual(gpuiStepDecision(check), { action: 'run' })
})

test('check-gpui-launch with --binary and no value is a usage error, not a crash', () => {
  for (const args of [['--binary'], ['--binary', ''], ['--binary', '  ']]) {
    const run = spawnSync(process.execPath, [checkScript, ...args], { encoding: 'utf8' })
    assert.equal(run.status, 1, args.join(' '))
    assert.match(run.stderr, /--binary needs a path/)
    assert.doesNotMatch(run.stderr, /TypeError/)
  }
})

test('check-gpui-launch reads the binary from the environment, as the gate runner gives it', () => {
  const whole = fakeGpuiFolder()
  try {
    const run = spawnSync(process.execPath, [checkScript], {
      encoding: 'utf8',
      env: { ...process.env, VIDEORC_APP: 'gpui', VIDEORC_GPUI_APP_BINARY: whole.binary }
    })
    assert.equal(run.status, 0, run.stderr)
    assert.ok(run.stdout.includes(whole.binary))
  } finally {
    rmSync(whole.dir, { recursive: true, force: true })
  }
})

test('no runnable GPUI step carries a path in its arguments (every path goes by environment)', () => {
  const steps = gpuiWindowsGateSteps({
    steps: buildWindowsLocalGateSteps({
      repoRoot: 'C:\\Program Files\\work',
      useExistingCandidate: true,
      packagedAppExecutable: 'C:\\Program Files\\V\\Videorc.exe',
      acceptanceDir: 'output/x'
    }),
    binary: 'C:\\Program Files\\V\\Videorc.exe',
    ffmpegDir: 'C:\\ff'
  })
  for (const step of steps.filter((candidate) => !candidate.skip)) {
    const paths = step.args.filter(
      (arg) => /[\\/]/.test(arg) && !arg.startsWith('scripts/') && !arg.startsWith('--')
    )
    assert.deepEqual(paths, [], step.label)
    assert.ok(!step.args.some((arg) => /\s/.test(arg) && !arg.startsWith('--')), step.label)
  }
})

test('mainWindowProblem accepts a sized window root and names everything else (W198b)', async () => {
  const { mainWindowProblem } = await import('./gpui-windows-launch.mjs')
  assert.equal(
    mainWindowProblem({
      role: 'window',
      label: 'Studio',
      bounds: { x: 0, y: 0, width: 1650, height: 962 }
    }),
    null
  )
  assert.match(mainWindowProblem(null), /no tree/)
  assert.match(
    mainWindowProblem({ role: 'group', bounds: { width: 10, height: 10 } }),
    /not a window/
  )
  assert.match(mainWindowProblem({ role: 'window', bounds: { width: 0, height: 962 } }), /no size/)
  assert.match(mainWindowProblem({ role: 'window' }), /no size/)
})
