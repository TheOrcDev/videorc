import assert from 'node:assert/strict'
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { DEV_BACKEND_PREBUILD_TIMEOUT_MS } from './app-launcher.mjs'
import {
  prebuiltBackendTestArgs,
  preflightBackendTestBinary,
  requestedTests,
  runSmokeCargoTest
} from './smoke-cargo-test.mjs'

function harness() {
  const calls = []
  let inSlot = false
  return {
    calls,
    options: {
      log: () => {},
      buildSlot: async (fn, options) => {
        calls.push({ slot: options })
        inSlot = true
        try {
          return await fn()
        } finally {
          inSlot = false
        }
      },
      run: async (args, options) => {
        calls.push({ args, ...options, inSlot })
        return Buffer.from('cargo output')
      }
    }
  }
}

test('precompiles the same target/env in a slot, then runs with a separate 600s budget', async () => {
  const { calls, options } = harness()
  const args = [
    'test',
    '-p',
    'videorc-backend',
    '--bin',
    'videorc-backend',
    '--features',
    'fixture',
    '--profile',
    'release',
    '--target',
    'aarch64-apple-darwin',
    'fixture::test',
    '--',
    '--exact',
    '--nocapture'
  ]
  const original = [...args]
  const env = { CARGO_TARGET_DIR: '/owned/target', VIDEORC_FIXTURE_DIR: '/owned/fixture' }
  await runSmokeCargoTest(args, { ...options, cwd: '/owned', env })
  assert.deepEqual(calls[0].slot, { env, log: options.log })
  assert.deepEqual(calls[1], {
    args: [...args.slice(0, args.indexOf('--')), '--no-run', ...args.slice(args.indexOf('--'))],
    cwd: '/owned',
    env,
    capture: false,
    timeoutMs: DEV_BACKEND_PREBUILD_TIMEOUT_MS,
    inSlot: true
  })
  assert.deepEqual(calls[2], {
    args,
    cwd: '/owned',
    env,
    capture: false,
    timeoutMs: 600_000,
    inSlot: false
  })
  assert.equal(calls[1].env, calls[2].env)
  assert.deepEqual(args, original)
})

test('uses the prebuild override without changing the execution budget, even with SKIP_PREBUILD', async () => {
  const { calls, options } = harness()
  await runSmokeCargoTest(['test', '-p', 'videorc-backend'], {
    ...options,
    env: { VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS: '3600000', VIDEORC_SMOKE_SKIP_PREBUILD: '1' }
  })
  assert.deepEqual(calls[1].args, ['test', '-p', 'videorc-backend', '--no-run'])
  assert.equal(calls[1].inSlot, true)
  assert.equal(calls[1].timeoutMs, 3_600_000)
  assert.equal(calls[2].timeoutMs, 600_000)
})

test('an existing --no-run invocation builds once in a slot and returns Cargo JSON unchanged', async () => {
  const { calls, options } = harness()
  const args = ['test', '-p', 'videorc-backend', '--no-run', '--message-format=json']
  const output = Buffer.from('{"reason":"compiler-artifact","executable":"/owned/test"}\n')
  const run = options.run
  const result = await runSmokeCargoTest(args, {
    ...options,
    env: {},
    capture: true,
    run: async (...params) => {
      await run(...params)
      return output
    }
  })
  assert.equal(result, output)
  assert.equal(calls.length, 2)
  assert.deepEqual(calls[1].args, args)
  assert.equal(calls[1].capture, true)
  assert.equal(calls[1].inSlot, true)
  assert.equal(calls[1].timeoutMs, DEV_BACKEND_PREBUILD_TIMEOUT_MS)
})

test('invalid prebuild overrides fall back to the dev prebuild budget', async () => {
  for (const value of ['invalid', '0', '-1', 'Infinity', '']) {
    const { calls, options } = harness()
    await runSmokeCargoTest(['test'], {
      ...options,
      env: { VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS: value }
    })
    assert.equal(calls[1].timeoutMs, DEV_BACKEND_PREBUILD_TIMEOUT_MS)
  }
})

test('a prebuilt backend test binary runs with the same filter and flags, without Cargo or a slot', async () => {
  for (const [args, expected] of [
    [
      [
        'test',
        '-p',
        'videorc-backend',
        '--bin',
        'videorc-backend',
        'compositor::scene_switch_tests::scene_switch_artifact_fixture',
        '--',
        '--exact',
        '--nocapture'
      ],
      ['compositor::scene_switch_tests::scene_switch_artifact_fixture', '--exact', '--nocapture']
    ],
    [
      [
        'test',
        '-p',
        'videorc-backend',
        '--bin',
        'videorc-backend',
        '--',
        '--exact',
        'compositor::scene_switch_tests::source_iso_artifact_fixture',
        'session_audio::mix_tests::source_iso_audio_artifact_fixture',
        '--nocapture'
      ],
      [
        '--exact',
        'compositor::scene_switch_tests::source_iso_artifact_fixture',
        'session_audio::mix_tests::source_iso_audio_artifact_fixture',
        '--nocapture'
      ]
    ]
  ]) {
    const { calls, options } = harness()
    const executed = []
    const env = { VIDEORC_BACKEND_TEST_EXECUTABLE: '/admitted/videorc_backend-hash', X: '1' }
    const preflighted = []
    const result = await runSmokeCargoTest(args, {
      ...options,
      cwd: '/owned',
      env,
      preflight: async (executable, testArgs) => {
        preflighted.push({ executable, testArgs, executedBefore: executed.length })
        return 6094
      },
      execute: async (executable, executableArgs, executeOptions) => {
        executed.push({ executable, executableArgs, ...executeOptions })
        return Buffer.from('test output')
      }
    })
    assert.equal(result.toString(), 'test output')
    assert.deepEqual(calls, [], 'no slot and no Cargo')
    assert.deepEqual(preflighted, [
      { executable: '/admitted/videorc_backend-hash', testArgs: expected, executedBefore: 0 }
    ])
    assert.deepEqual(executed, [
      {
        executable: '/admitted/videorc_backend-hash',
        executableArgs: expected,
        cwd: '/owned',
        env,
        capture: false,
        timeoutMs: 600_000
      }
    ])
  }
})

test('a prebuilt backend test binary never stands in for another crate, target or build flag', async () => {
  for (const args of [
    ['test', '-p', 'videorc-app-core', '--bin', 'videorc-backend'],
    ['test', '-p', 'videorc-backend', '--bin', 'videorc-mcp'],
    ['test', '-p', 'videorc-backend'],
    ['test', '-p', 'videorc-backend', '--bin', 'videorc-backend', '--features', 'fixture'],
    ['test', '-p', 'videorc-backend', '--bin', 'videorc-backend', '--release'],
    ['test', '-p', 'videorc-backend', '--bin', 'videorc-backend', 'one', 'two']
  ]) {
    assert.throws(() => prebuiltBackendTestArgs(args), /VIDEORC_BACKEND_TEST_EXECUTABLE/)
    const { calls, options } = harness()
    await assert.rejects(
      runSmokeCargoTest(args, {
        ...options,
        env: { VIDEORC_BACKEND_TEST_EXECUTABLE: '/admitted/test' },
        execute: async () => {
          throw new Error('must not run')
        }
      }),
      /VIDEORC_BACKEND_TEST_EXECUTABLE/
    )
    assert.deepEqual(calls, [])
  }
})

test('a refused preflight never starts the prebuilt binary', async () => {
  const { calls, options } = harness()
  const refusal = new Error('VIDEORC_BACKEND_TEST_EXECUTABLE /plain is not a Rust test binary')
  await assert.rejects(
    runSmokeCargoTest(
      ['test', '-p', 'videorc-backend', '--bin', 'videorc-backend', 'scene::tests::'],
      {
        ...options,
        env: { VIDEORC_BACKEND_TEST_EXECUTABLE: '/plain' },
        preflight: async () => {
          throw refusal
        },
        execute: async () => {
          throw new Error('must not run')
        }
      }
    ),
    (error) => error === refusal
  )
  assert.deepEqual(calls, [])
})

test('preflight: libtest first, then listed tests that match the filter or the exact names', async () => {
  const listing = 'a::tests::one: test\na::tests::two: test\nb::bench_it: bench\n'
  const listed = async () => listing
  const preflight = (testArgs, overrides = {}) =>
    preflightBackendTestBinary('/bin/t', testArgs, {
      hasLibtest: async () => true,
      list: listed,
      ...overrides
    })
  assert.equal(await preflight(['a::tests::', '--nocapture']), 2)
  assert.equal(await preflight([]), 2, 'the whole suite needs only libtest test lines')
  assert.equal(await preflight(['--exact', 'a::tests::one', 'a::tests::two', '--nocapture']), 2)
  assert.equal(await preflight(['a::tests::one', '--ignored', '--exact', '--skip', 'zzz']), 2)
  await assert.rejects(preflight(['c::tests::']), /does not list a test matching c::tests::/)
  await assert.rejects(
    preflight(['--exact', 'a::tests::one', 'a::tests::on']),
    /does not list the exact tests a::tests::on/
  )
  await assert.rejects(
    preflight(['--exact', 'b::bench_it']),
    /does not list the exact tests b::bench_it/,
    'a bench line is not a test'
  )
  let listedCalls = 0
  await assert.rejects(
    preflight(['a::tests::'], {
      hasLibtest: async () => false,
      list: async () => {
        listedCalls += 1
        return listing
      }
    }),
    /is not a Rust test binary \(no libtest in it\); refusing to run it/
  )
  assert.equal(listedCalls, 0, 'a file without libtest is never started')
  await assert.rejects(
    preflight([], { list: async () => 'videorc-backend 0.1.0 listening on 127.0.0.1:0\n' }),
    /printed no libtest `<name>: test` lines/
  )
})

test('requestedTests reads names and --exact, and skips --skip values', () => {
  assert.deepEqual(requestedTests(['x', '--exact', '--skip', 'y', '--test-threads=1', 'z']), {
    names: ['x', 'z'],
    exact: true
  })
  assert.deepEqual(requestedTests(['--nocapture']), { names: [], exact: false })
})

test(
  'fake executors: a plain backend is never started; a test binary lists under a throwaway HOME',
  { skip: process.platform === 'win32' && 'POSIX shell fakes' },
  async () => {
    const directory = mkdtempSync(join(tmpdir(), 'smoke-cargo-test-'))
    try {
      const started = join(directory, 'started')
      const homeSeen = join(directory, 'home-seen')
      const plain = join(directory, 'videorc_backend-plain')
      writeFileSync(plain, `#!/bin/sh\necho "$@" > '${started}'\n`, { mode: 0o755 })
      await assert.rejects(
        preflightBackendTestBinary(plain, ['scene::tests::'], { env: process.env }),
        /is not a Rust test binary/
      )
      assert.equal(existsSync(started), false, 'the plain binary was never started')

      // A fake test binary: libtest's marker string, and a terse listing.
      const fake = join(directory, 'videorc_backend-test')
      writeFileSync(
        fake,
        [
          '#!/bin/sh',
          '# List all tests and benchmarks',
          `echo "$HOME" > '${homeSeen}'`,
          '[ "$1 $2 $3" = "--list --format terse" ] || exit 9',
          'echo "scene::tests::keeps_layers: test"',
          'echo "recording::tests::source_iso_runtime_artifacts: test"',
          ''
        ].join('\n'),
        { mode: 0o755 }
      )
      const env = { ...process.env, HOME: '/owner/home' }
      assert.equal(await preflightBackendTestBinary(fake, ['scene::tests::'], { env }), 2)
      assert.equal(
        await preflightBackendTestBinary(
          fake,
          ['recording::tests::source_iso_runtime_artifacts', '--ignored', '--exact'],
          { env }
        ),
        2
      )
      const home = readFileSync(homeSeen, 'utf8').trim()
      assert.notEqual(home, '/owner/home')
      assert.match(home, /videorc-test-list-/)
      assert.equal(existsSync(home), false, 'the throwaway HOME is removed')
      await assert.rejects(
        preflightBackendTestBinary(fake, ['--exact', 'scene::tests::keeps'], { env }),
        /does not list the exact tests scene::tests::keeps/
      )
      await assert.rejects(
        preflightBackendTestBinary(fake, ['audio::tests::'], { env }),
        /does not list a test matching audio::tests::/
      )
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  }
)

test('a --no-run build still uses Cargo when a prebuilt binary is named', async () => {
  const { calls, options } = harness()
  await runSmokeCargoTest(['test', '-p', 'videorc-backend', '--no-run'], {
    ...options,
    env: { VIDEORC_BACKEND_TEST_EXECUTABLE: '/admitted/test' },
    execute: async () => {
      throw new Error('must not run')
    }
  })
  assert.deepEqual(calls[1].args, ['test', '-p', 'videorc-backend', '--no-run'])
})

test('a failed precompile or slot acquisition prevents test execution', async () => {
  for (const stage of ['buildSlot', 'run']) {
    const { calls, options } = harness()
    const failure = new Error(`${stage} failed`)
    await assert.rejects(
      runSmokeCargoTest(['test'], {
        ...options,
        env: {},
        [stage]: async () => {
          throw failure
        }
      }),
      (error) => error === failure
    )
    assert.equal(calls.filter((call) => call.args).length, 0)
  }
})
