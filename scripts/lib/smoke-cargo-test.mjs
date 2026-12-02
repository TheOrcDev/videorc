import { createReadStream, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { DEV_BACKEND_PREBUILD_TIMEOUT_MS } from './app-launcher.mjs'
import { withLiveAwareBuildSlot } from './host-lock.mjs'
import { spawnProcessGroup } from './process-group.mjs'

/**
 * Compile the exact test target under the shared build admission/budget, then
 * give execution its own 600s. An invocation already using --no-run returns
 * the build output (e.g. Cargo JSON containing the runtime test executable).
 * SKIP_PREBUILD applies to dev-app builds only: test targets always take a slot.
 *
 * VIDEORC_BACKEND_TEST_EXECUTABLE names a backend test binary that is already
 * built (the sentinel admission's, whose receipt records its SHA and hash): a
 * `test -p videorc-backend --bin videorc-backend [FILTER] [-- ...]` run then
 * starts that binary with the same filter and flags, and no Cargo runs. On a
 * Mac where backend test builds go only through the admission, this lets a
 * fixture smoke run without a second 12 GB build. The binary must be built
 * from this checkout's backend source; the helper logs which binary it ran.
 * Before it runs, `preflightBackendTestBinary` proves it is a test binary
 * that lists the requested tests (never the plain backend).
 */
export async function runSmokeCargoTest(
  args,
  {
    cwd,
    env = process.env,
    capture = false,
    log = console.log,
    buildSlot = withLiveAwareBuildSlot,
    run = runCargo,
    execute = runExecutable,
    preflight = preflightBackendTestBinary
  } = {}
) {
  if (args[0] !== 'test') throw new Error('Smoke Cargo helper requires cargo test arguments')
  const separator = args.indexOf('--')
  const cargoEnd = separator === -1 ? args.length : separator
  const buildOnly = args.slice(0, cargoEnd).includes('--no-run')
  const prebuilt = env.VIDEORC_BACKEND_TEST_EXECUTABLE
  if (prebuilt && !buildOnly) {
    const testArgs = prebuiltBackendTestArgs(args)
    const listed = await preflight(prebuilt, testArgs, { cwd, env })
    log(`[smoke:test] ${prebuilt} lists ${listed} libtest tests, including the requested ones`)
    log(
      `[smoke:test] prebuilt backend test binary ${prebuilt} (VIDEORC_BACKEND_TEST_EXECUTABLE, no Cargo): ${testArgs.join(' ')}`
    )
    return execute(prebuilt, testArgs, { cwd, env, capture, timeoutMs: 600_000 })
  }
  const buildArgs = buildOnly
    ? [...args]
    : [...args.slice(0, cargoEnd), '--no-run', ...args.slice(cargoEnd)]
  const configured = Number(
    env.VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS ?? DEV_BACKEND_PREBUILD_TIMEOUT_MS
  )
  const timeoutMs =
    Number.isFinite(configured) && configured > 0 ? configured : DEV_BACKEND_PREBUILD_TIMEOUT_MS
  const options = { cwd, env, capture }
  const built = await buildSlot(
    async () => {
      const startedAt = Date.now()
      log(
        `[smoke:prebuild] cargo ${buildArgs.join(' ')} (timeout ${Math.round(timeoutMs / 1000)}s)`
      )
      const output = await run(buildArgs, { ...options, timeoutMs })
      log(`[smoke:prebuild] test target built in ${Math.round((Date.now() - startedAt) / 1000)}s`)
      return output
    },
    { env, log }
  )
  if (buildOnly) return built
  log('[smoke:test] cargo test (timeout 600s; test target precompiled)')
  return run(args, { ...options, timeoutMs: 600_000 })
}

/**
 * The test binary's own arguments for a prebuilt backend run: the one optional
 * filter Cargo would pass on, then everything after `--`. Only the backend
 * binary's shape is accepted, so a prebuilt binary never stands in for another
 * crate, target, feature set or profile.
 */
export function prebuiltBackendTestArgs(args) {
  const separator = args.indexOf('--')
  const cargoArgs = args.slice(1, separator === -1 ? args.length : separator)
  const testArgs = separator === -1 ? [] : args.slice(separator + 1)
  const filters = []
  let crate = null
  let bin = null
  for (let index = 0; index < cargoArgs.length; index += 1) {
    const arg = cargoArgs[index]
    if (arg === '-p' || arg === '--package') crate = cargoArgs[++index]
    else if (arg === '--bin') bin = cargoArgs[++index]
    else if (arg.startsWith('-'))
      throw new Error(
        `VIDEORC_BACKEND_TEST_EXECUTABLE cannot stand in for cargo test ${arg}: build with Cargo instead`
      )
    else filters.push(arg)
  }
  if (crate !== 'videorc-backend' || bin !== 'videorc-backend' || filters.length > 1) {
    throw new Error(
      'VIDEORC_BACKEND_TEST_EXECUTABLE runs only `cargo test -p videorc-backend --bin videorc-backend [FILTER] [-- ...]`'
    )
  }
  return [...filters, ...testArgs]
}

// A string only libtest's option table carries: every Rust test binary has it,
// the plain backend never does.
const LIBTEST_MARKER = Buffer.from('List all tests and benchmarks')

/**
 * Before a prebuilt binary runs, prove it is a backend TEST binary that has the
 * requested tests. On 2026-11-25 a smoke picked the plain `videorc_backend-*`
 * binary, which started the real backend on the owner's data. So:
 * 1. the file must carry libtest (read, never started, when it does not);
 * 2. `<bin> --list --format terse` (under a throwaway HOME, 60 s) must print
 *    libtest `<name>: test` lines;
 * 3. the requested filter must match one of them (a substring, as libtest
 *    filters), or with `--exact` every requested name must be listed.
 * Returns how many tests the binary lists; throws a sentence otherwise.
 */
export async function preflightBackendTestBinary(
  executable,
  testArgs,
  { cwd, env = process.env, hasLibtest = fileHasLibtestMarker, list = listTests } = {}
) {
  const refuse = (why) =>
    new Error(
      `VIDEORC_BACKEND_TEST_EXECUTABLE ${executable} ${why}; refusing to run it. Name the backend test binary an admission receipt records (cargo test --no-run prints it), never the plain backend, which runs on real data.`
    )
  if (!(await hasLibtest(executable))) throw refuse('is not a Rust test binary (no libtest in it)')
  const output = String(await list(executable, { cwd, env }))
  const tests = new Set(
    output
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line.endsWith(': test'))
      .map((line) => line.slice(0, -': test'.length))
  )
  if (tests.size === 0) throw refuse('printed no libtest `<name>: test` lines for --list')
  const { names, exact } = requestedTests(testArgs)
  const missing = names.filter((name) =>
    exact ? !tests.has(name) : ![...tests].some((test) => test.includes(name))
  )
  if (missing.length > 0) {
    throw refuse(
      `does not list ${exact ? 'the exact tests' : 'a test matching'} ${missing.join(', ')}`
    )
  }
  return tests.size
}

/** The test names or filters a libtest argument list asks for, and whether they are exact. */
export function requestedTests(testArgs) {
  const names = []
  let exact = false
  for (let index = 0; index < testArgs.length; index += 1) {
    const arg = testArgs[index]
    if (arg === '--exact') exact = true
    else if (arg === '--skip') index += 1
    else if (!arg.startsWith('-')) names.push(arg)
  }
  return { names, exact }
}

async function fileHasLibtestMarker(path) {
  const stream = createReadStream(path, { highWaterMark: 1 << 20 })
  let tail = Buffer.alloc(0)
  for await (const chunk of stream) {
    const window = Buffer.concat([tail, chunk])
    if (window.includes(LIBTEST_MARKER)) {
      stream.destroy()
      return true
    }
    tail = window.subarray(Math.max(0, window.length - LIBTEST_MARKER.length + 1))
  }
  return false
}

async function listTests(executable, { cwd, env }) {
  // A throwaway HOME: should anything but libtest answer, it cannot reach the
  // owner's Videorc data.
  const home = mkdtempSync(join(tmpdir(), 'videorc-test-list-'))
  try {
    return await runProcess(
      executable,
      ['--list', '--format', 'terse'],
      { cwd, env: { ...env, HOME: home }, capture: true, timeoutMs: 60_000 },
      'backend test binary --list'
    )
  } finally {
    rmSync(home, { recursive: true, force: true })
  }
}

function runExecutable(executable, args, options) {
  return runProcess(executable, args, options, 'backend test binary')
}

function runCargo(args, options) {
  return runProcess('cargo', args, options, 'cargo test')
}

async function runProcess(command, args, { cwd, env, capture, timeoutMs }, label) {
  const { child, result } = spawnProcessGroup(command, args, {
    cwd,
    env,
    stdio: capture ? ['ignore', 'pipe', 'pipe'] : 'inherit',
    timeoutMs
  })
  const stdout = []
  const stderr = []
  if (capture) {
    child.stdout.on('data', (chunk) => stdout.push(chunk))
    child.stderr.on('data', (chunk) => stderr.push(chunk))
  }
  const { status, signal, error, timedOut, interrupted } = await result
  if (error) throw error
  if (interrupted) {
    const failure = new Error(`${label} interrupted`)
    failure.name = 'AbortError'
    throw failure
  }
  if (timedOut || status !== 0) {
    throw new Error(
      `${timedOut ? `${label} exceeded ${timeoutMs / 1000}s` : `${label} exited ${status ?? signal}`}\n` +
        Buffer.concat(stderr).toString() +
        Buffer.concat(stdout).toString()
    )
  }
  return Buffer.concat(stdout)
}
