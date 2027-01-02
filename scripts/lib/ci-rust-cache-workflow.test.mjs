import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import test from 'node:test'
import { load } from 'js-yaml'

import { ffmpegAvailable } from './ffmpeg-available.mjs'

const workflowsDir = new URL('../../.github/workflows/', import.meta.url)
const MAIN_ONLY_SAVE_IF =
  "${{ github.ref == 'refs/heads/main' && github.event_name != 'pull_request' }}"

// release-linux-alpha.yml sets no save-if: it fails closed on
// GITHUB_REF != refs/heads/main before rust-cache, with cache-on-failure: false.

test('every Rust build cache only saves on main (or never saves)', () => {
  const checked = []
  for (const file of readdirSync(workflowsDir)
    .filter((name) => name.endsWith('.yml'))
    .sort()) {
    const raw = readFileSync(new URL(file, workflowsDir), 'utf8')
    const workflow = load(raw)
    for (const [jobId, job] of Object.entries(workflow.jobs ?? {})) {
      const steps = job.steps ?? []
      for (let i = 0; i < steps.length; i += 1) {
        const step = steps[i]
        if (!step.uses?.startsWith('Swatinem/rust-cache@')) continue
        checked.push(`${file}:${jobId}`)
        const saveIf = step.with?.['save-if']
        if (file === 'release-linux-alpha.yml' && saveIf === undefined) {
          const guardedBeforeCache = steps
            .slice(0, i)
            .some((prev) => prev.run?.includes('"${GITHUB_REF}" != "refs/heads/main"'))
          assert.ok(
            guardedBeforeCache && step.with?.['cache-on-failure'] === false,
            `${file} job "${jobId}" must fail closed on non-main before rust-cache with cache-on-failure: false`
          )
          continue
        }
        assert.ok(
          saveIf === false || saveIf === MAIN_ONLY_SAVE_IF,
          `${file} job "${jobId}" rust-cache step must set save-if to false or ${MAIN_ONLY_SAVE_IF}, got ${JSON.stringify(saveIf)}`
        )
      }
    }
  }
  assert.deepEqual(checked, [
    'ci.yml:rust',
    'ci.yml:sentinel',
    'gpui-compile.yml:compile',
    'gpui-compile.yml:compile-windows',
    'gpui-linux-appimage.yml:appimage',
    'gpui-windows.yml:gpui-windows',
    'linux.yml:gates',
    'point-smoke-macos.yml:point',
    'release-linux-alpha.yml:candidate',
    'release-windows-alpha.yml:source-rust',
    'release-windows-alpha.yml:unsigned',
    'release-windows-gates.yml:rust',
    'windows.yml:installer',
    'windows.yml:incident'
  ])
})

test('only main stores the pinned Linux FFmpeg of the Linux gates', () => {
  const { steps } = load(readFileSync(new URL('linux.yml', workflowsDir), 'utf8')).jobs.gates
  const holdsFfmpeg = (step) => step.with?.path?.includes('vendor/ffmpeg/linux-x64')
  assert.deepEqual(
    steps.filter(holdsFfmpeg).map((step) => step.uses.split('@')[0]),
    ['actions/cache/restore', 'actions/cache/save']
  )
  const save = steps.findLast(holdsFfmpeg)
  assert.ok(save.if.includes(MAIN_ONLY_SAVE_IF.slice(4, -3)), save.if)
})

test('the Linux gates and the Linux release run the backend tests with the pinned FFmpeg, and require it', () => {
  for (const [file, job] of [
    ['linux.yml', 'gates'],
    ['release-linux-alpha.yml', 'candidate']
  ]) {
    const { steps } = load(readFileSync(new URL(file, workflowsDir), 'utf8')).jobs[job]
    const fetched = steps.findIndex((step) => step.run === 'node scripts/fetch-ffmpeg-linux.mjs')
    const tested = steps.findIndex((step) => step.run?.includes('cargo test -p videorc-backend'))
    assert.ok(fetched >= 0 && fetched < tested, `${file}: FFmpeg is fetched before the tests`)
    const { env } = steps[tested]
    assert.equal(
      env.VIDEORC_BUNDLED_FFMPEG_PATH,
      '${{ github.workspace }}/vendor/ffmpeg/linux-x64/bin/ffmpeg'
    )
    assert.equal(env.VIDEORC_REQUIRE_FFMPEG, '1', file)
  }
})

test('the Linux gates run the long FFmpeg tests by name, each of them ignored in the suite', () => {
  const { steps } = load(readFileSync(new URL('linux.yml', workflowsDir), 'utf8')).jobs.gates
  const { env, run } = steps.find((step) => step.name === 'Long FFmpeg tests (run by name)')
  assert.equal(env.VIDEORC_REQUIRE_FFMPEG, '1')
  assert.ok(run.includes('PATH="$GITHUB_WORKSPACE/vendor/ffmpeg/linux-x64/bin:$PATH"'), run)
  const names = [...run.matchAll(/^ *(\w+)::\w+::(\w+)/gm)]
  assert.ok(run.includes(`ok\\. ${names.length} passed`), `${names.length} tests are named`)
  for (const [, module, name] of names) {
    const url = new URL(`../../crates/videorc-backend/src/${module}.rs`, import.meta.url)
    const source = readFileSync(url, 'utf8')
    assert.match(source, new RegExp(`#\\[ignore[^\\n]*\\n\\s*(async )?fn ${name}\\(`))
  }
})

test('the hosted Node tests run with the pinned FFmpeg, and require it', () => {
  const { steps } = load(readFileSync(new URL('ci.yml', workflowsDir), 'utf8')).jobs['js-node']
  const fetched = steps.findIndex((step) => step.run === 'node scripts/fetch-ffmpeg-linux.mjs')
  const tested = steps.findIndex((step) => step.run === 'pnpm test:scripts')
  assert.ok(fetched >= 0 && fetched < tested, 'FFmpeg is fetched before the tests')
  const bin = '${{ github.workspace }}/vendor/ffmpeg/linux-x64/bin'
  assert.deepEqual(steps[tested].env, {
    VIDEORC_SMOKE_FFMPEG_PATH: `${bin}/ffmpeg`,
    VIDEORC_SMOKE_FFPROBE_PATH: `${bin}/ffprobe`,
    VIDEORC_REQUIRE_FFMPEG: '1'
  })
  assert.equal(ffmpegAvailable('/no/such/ffmpeg', false), false)
  assert.throws(() => ffmpegAvailable('/no/such/ffmpeg', true), /VIDEORC_REQUIRE_FFMPEG is set/)
})

test('the Windows gates fetch the pinned FFmpeg before any backend test, and require it', () => {
  const { steps } = load(readFileSync(new URL('release-windows-gates.yml', workflowsDir), 'utf8'))
    .jobs.rust
  const fetched = steps.findIndex((step) => step.run?.includes('pnpm ffmpeg:fetch:windows'))
  const tested = steps.findIndex((step) => step.run?.includes('cargo test'))
  assert.ok(fetched >= 0 && fetched < tested, 'FFmpeg is fetched before the tests')
  const { run } = steps[fetched]
  assert.ok(run.includes("'vendor\\ffmpeg\\windows-x64\\bin\\ffmpeg.exe'"), run)
  assert.match(run, /GITHUB_ENV -Value "VIDEORC_BUNDLED_FFMPEG_PATH=\$ffmpeg"/)
  assert.match(run, /GITHUB_ENV -Value 'VIDEORC_REQUIRE_FFMPEG=1'/)
})

test('only main stores the pinned macOS FFmpeg of the macOS Rust job', () => {
  const { steps } = load(readFileSync(new URL('ci.yml', workflowsDir), 'utf8')).jobs.rust
  const holdsFfmpeg = (step) => step.with?.path?.includes('vendor/ffmpeg/current')
  assert.deepEqual(
    steps.filter(holdsFfmpeg).map((step) => step.uses.split('@')[0]),
    ['actions/cache/restore', 'actions/cache/save']
  )
  const save = steps.findLast(holdsFfmpeg)
  assert.ok(save.if.includes(MAIN_ONLY_SAVE_IF.slice(4, -3)), save.if)
})

test('the macOS Rust job builds the pinned FFmpeg before the tests, requires it, and runs the long FFmpeg tests', () => {
  const { steps } = load(readFileSync(new URL('ci.yml', workflowsDir), 'utf8')).jobs.rust
  const built = steps.findIndex((step) => step.run === 'pnpm ffmpeg:build:macos')
  const tested = steps.findIndex((step) => step.name === 'Test')
  const longStep = steps.find((step) => step.name === 'Long FFmpeg tests (run by name)')
  const stopTrap = steps.find((step) => step.name === 'Mac FFmpeg stop-hang-trap script test')
  assert.ok(built >= 0 && built < tested, 'FFmpeg is built before the tests')
  const pinnedBin = '${{ github.workspace }}/vendor/ffmpeg/current/bin/ffmpeg'
  assert.equal(steps[tested].env.VIDEORC_BUNDLED_FFMPEG_PATH, pinnedBin)
  assert.equal(steps[tested].env.VIDEORC_REQUIRE_FFMPEG, '1')
  assert.ok(longStep, 'macOS Rust job runs Long FFmpeg tests (run by name)')
  assert.equal(longStep.env.VIDEORC_BUNDLED_FFMPEG_PATH, pinnedBin)
  assert.equal(longStep.env.VIDEORC_REQUIRE_FFMPEG, '1')
  assert.ok(
    longStep.run.includes('PATH="$GITHUB_WORKSPACE/vendor/ffmpeg/current/bin:$PATH"'),
    longStep.run
  )
  const names = [...longStep.run.matchAll(/^ *(\w+)::\w+::(\w+)/gm)]
  assert.ok(longStep.run.includes(`ok\\. ${names.length} passed`), `${names.length} tests are named`)
  for (const [, module, name] of names) {
    const url = new URL(`../../crates/videorc-backend/src/${module}.rs`, import.meta.url)
    const source = readFileSync(url, 'utf8')
    assert.match(source, new RegExp(`#\\[ignore[^\\n]*\\n\\s*(async )?fn ${name}\\(`))
  }
  assert.ok(stopTrap, 'macOS Rust job runs the Mac FFmpeg stop-hang-trap test')
  assert.equal(stopTrap.env.VIDEORC_SMOKE_FFMPEG_PATH, pinnedBin)
  assert.equal(stopTrap.env.VIDEORC_REQUIRE_FFMPEG, '1')
  assert.ok(stopTrap.run.includes("grep -qx '# skipped 0'"), stopTrap.run)

  const buildScript = readFileSync(new URL('../build-ffmpeg-macos.sh', import.meta.url), 'utf8')
  assert.match(buildScript, /FFMPEG_SOURCE_SHA256="[0-9a-f]{64}"/)
})

test('Linux Rust gates job timeout leaves headroom for a cold build', () => {
  const linux = load(readFileSync(new URL('linux.yml', workflowsDir), 'utf8'))
  assert.equal(linux.jobs.gates['timeout-minutes'], 90)
})
