#!/usr/bin/env node
// The input harness's proof runner (plan 260, Linux switch step 2): runs a
// scenario file's states against the GPUI app and writes one record per
// parity line.
//
//   pnpm proof:linux-input -- --scenarios <file.mjs> --out <dir> [--mitm]
//
// VIDEORC_GPUI_APP_BINARY names the built app (its videorc-backend beside
// it). On Linux run it inside `scripts/linux-headless-lab.sh`, the sweeps'
// private headless Sway: no real input device and no real display, so it
// never touches the desktop session; window shots come from `grim` there.
// `--mitm` starts the app behind `scripts/backend-mitm.mjs` so a scenario
// can force backend replies and events.
//
// A scenario file exports `scenarios`: `{ id, rows, setup?, act, restore?,
// cleanup?, window? }` (`restore` sets a transient state up again after each
// look change), and optionally `setup({ profileDir })` (seed the profile before
// launch) and `launch: { initOverrides }` (backend overrides in place from the
// first frame, for what the app reads once at start). `setup` and `cleanup` are `force` steps
// (`lib/input-harness.mjs`); `act(harness, context)` drives the inputs and
// answers `{ checks: [{ row, pass, detail }] }`. Per state the runner keeps
// the tree, dark, light and Increase Contrast shots and `act`'s answer;
// a line passes when its check passes and its three shots exist.

import { execFileSync } from 'node:child_process'
import { createWriteStream, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'

import { gpuiAppBinaryPath, launchDevApp, repoRoot } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { createMitmControl } from './lib/backend-mitm.mjs'
import { createInputHarness } from './lib/input-harness.mjs'
import { labOnlyProblem } from './lib/linux-headless-lab-guard.mjs'
import { PROOF_LOOKS, flatTree, lookParams, selectSwayWindow } from './lib/parity-proof.mjs'
import { renderInputSummary, verdictsFor } from './lib/input-proof.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'

const { values } = parseArgs({
  options: {
    scenarios: { type: 'string' },
    out: { type: 'string' },
    only: { type: 'string' },
    mitm: { type: 'boolean', default: false },
    title: { type: 'string', default: 'Linux input harness proof' }
  }
})
if (!values.scenarios || !values.out) {
  console.error(
    'usage: proof-linux-input.mjs --scenarios <file.mjs> --out <dir> [--mitm] [--only id,id]'
  )
  process.exit(2)
}
const outDir = resolve(values.out)
mkdirSync(outDir, { recursive: true })
const {
  scenarios: allScenarios,
  setup: runSetup,
  launch: launchOptions = {}
} = await import(pathToFileURL(resolve(values.scenarios)).href)
const only = values.only ? new Set(values.only.split(',')) : null
const scenarios = allScenarios.filter((scenario) => !only || only.has(scenario.id))
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const log = (line) => console.log(`[proof-linux-input] ${line}`)

async function freePort() {
  return new Promise((resolvePort, rejectPort) => {
    const server = net.createServer()
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => resolvePort(port))
    })
    server.on('error', rejectPort)
  })
}

/** The app window's picture: grim on the lab's Sway, else the app's own capture. */
async function shoot(path, { pid, window, smoke }) {
  if (process.env.SWAYSOCK) {
    // Fail closed: grim only on the lab's Sway, never a host session's.
    const problem = labOnlyProblem(process.env)
    if (problem) {
      log(`grim refused: ${problem}`)
      return false
    }
    try {
      const tree = JSON.parse(
        execFileSync('swaymsg', ['-t', 'get_tree', '-r'], { encoding: 'utf8', timeout: 10_000 })
      )
      const found = selectSwayWindow(tree, { pid, role: window ?? null })
      if (found) {
        const { x, y, width, height } = found.rect
        execFileSync('grim', ['-g', `${x},${y} ${width}x${height}`, path], { timeout: 10_000 })
        return true
      }
    } catch (error) {
      log(`grim: ${error.message}`)
    }
    return false
  }
  try {
    const params = {
      name: path
        .split('/')
        .pop()
        .replace(/\.png$/, '')
    }
    if (window) params.window = window
    await requestSmokeCommand(smoke, 'capture-page', params, { timeoutMs: 30_000 })
    return true
  } catch (error) {
    log(`capture-page: ${error.message}`)
    return false
  }
}

const binary = gpuiAppBinaryPath()
const lock = await requireAppRunLock({ lane: 'proof-linux-input' })
const tempRoot = mkdtempSync(join(tmpdir(), 'proof-linux-input-'))
const states = []
let app = null
try {
  const env = {
    VIDEORC_APP: 'gpui',
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    VIDEORC_SMOKE_STATE_DIR: join(tempRoot, 'state'),
    VIDEORC_SMOKE_OUTPUT_DIR: outDir,
    VIDEORC_USER_DATA_DIR: join(tempRoot, 'profile'),
    VIDEORC_DATABASE_PATH: join(tempRoot, 'profile', 'videorc.sqlite3')
  }
  let mitm = null
  let spawnSpec
  if (values.mitm) {
    const controlPort = await freePort()
    Object.assign(env, {
      VIDEORC_REAL_BACKEND: join(dirname(binary), 'videorc-backend'),
      VIDEORC_MITM_CONTROL_PORT: String(controlPort)
    })
    spawnSpec = {
      command: binary,
      args: ['--backend', join(repoRoot, 'scripts', 'backend-mitm.mjs'), '--workspace', repoRoot],
      cwd: repoRoot
    }
    // Overrides the app's launch reads (a list read once at start).
    if (launchOptions.initOverrides) {
      env.VIDEORC_MITM_INIT_OVERRIDES = JSON.stringify(launchOptions.initOverrides)
    }
    mitm = createMitmControl(controlPort)
  } else if (launchOptions.initOverrides) {
    throw new Error('The scenario file has launch overrides: run it with --mitm.')
  }
  mkdirSync(env.VIDEORC_USER_DATA_DIR, { recursive: true })
  await runSetup?.({ profileDir: env.VIDEORC_USER_DATA_DIR, env })
  // The app's own output, kept beside the evidence (a panic or a refused
  // reply is read there, not guessed from the tree).
  const appLog = createWriteStream(join(outDir, 'app.log'), { flags: 'a' })
  app = await launchDevApp({
    env,
    spawnSpec,
    onLine: (line) => appLog.write(`${line}\n`),
    timeoutMs: 90_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })
  const smoke = app.connections['preview-motion-ready']
  const pid = app.process.pid
  const ui = createUiDriver(smoke, { app: 'gpui' })
  const command = (name, params = {}, timeoutMs = 20_000) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs })
  log(`app pid ${pid} (${binary})`)
  await sleep(2000)
  await ui.click({ name: 'Skip setup', role: 'button' }, { timeoutMs: 4000 }).catch(() => {})
  await ui.setAppearance(lookParams('dark'))

  for (const scenario of scenarios) {
    const harness = createInputHarness({ ui, command, mitm, window: scenario.window ?? null })
    // `shoot(path)`: the app window only (the runner's own shot), for a
    // state that is gone before the runner's shots.
    const context = {
      ui,
      command,
      mitm,
      sleep,
      shoot: (path) => shoot(path, { pid, window: scenario.window, smoke })
    }
    const state = { id: scenario.id, rows: scenario.rows, shots: {}, result: null, error: null }
    try {
      if (scenario.setup) await harness.force(scenario.setup)
      state.result = await scenario.act(harness, context)
      const tree = await harness.readTree()
      writeFileSync(join(outDir, `${scenario.id}-tree.json`), JSON.stringify(tree, null, 2))
      writeFileSync(join(outDir, `${scenario.id}-tree.txt`), `${flatTree(tree).join('\n')}\n`)
      for (const look of PROOF_LOOKS) {
        await ui.setAppearance(lookParams(look))
        await sleep(300)
        // A transient state (a hover tooltip, an open menu) set up again.
        if (scenario.restore) {
          await scenario.restore(harness, context)
          await sleep(200)
        }
        const file = `${scenario.id}-${look}.png`
        state.shots[look] = (await shoot(join(outDir, file), {
          pid,
          window: scenario.window,
          smoke
        }))
          ? file
          : null
      }
      await ui.setAppearance(lookParams('dark'))
    } catch (error) {
      state.error = String(error?.message ?? error)
    } finally {
      if (scenario.cleanup) await harness.force(scenario.cleanup).catch(() => {})
      if (mitm) await mitm.clear().catch(() => {})
      await ui.press('Escape').catch(() => {})
      await sleep(300)
    }
    states.push(state)
    log(`${scenario.id}: ${state.error ? `ERROR ${state.error}` : 'ok'}`)
  }
} finally {
  if (app) await app.stop?.().catch(() => {})
  rmSync(tempRoot, { recursive: true, force: true })
  const verdicts = verdictsFor(states)
  writeFileSync(join(outDir, 'results.json'), JSON.stringify({ states, verdicts }, null, 2))
  writeFileSync(
    join(outDir, 'summary.md'),
    renderInputSummary({ title: values.title, verdicts, binary })
  )
  await lock?.release?.()
  const failed = verdicts.filter((verdict) => !verdict.pass)
  log(`PASS ${verdicts.length - failed.length} / FAIL ${failed.length} -> ${outDir}`)
  process.exitCode = failed.length === 0 && verdicts.length > 0 ? 0 : 1
}
