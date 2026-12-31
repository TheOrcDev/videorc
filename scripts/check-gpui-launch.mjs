#!/usr/bin/env node
// check-gpui-launch: can the smokes start the GPUI app from this binary? Prints
// what is missing (the app, the backend beside it, the MCP bridge) and exits 1 on
// anything that would stop the launch. The Windows gate runner runs it after the
// build and before the first app-driven smoke (plan 260 WC-4.1).
//
//   node scripts/check-gpui-launch.mjs [--binary <Videorc.exe>] [--launch]
//
// Without --binary it checks what the launcher would start (`gpuiAppBinaryPath`:
// VIDEORC_GPUI_APP_BINARY, else target/<profile>/Videorc).
//
// --launch (W198b) also starts the app with an isolated profile, waits for its
// smoke handshake and its backend, and asks for the UI tree: the main window
// must be there with a size. Checking files alone passed a debug build that
// could not create its DirectX renderer on another machine.
import { existsSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import {
  gpuiAppBinaryPath,
  gpuiLaunchProblems,
  gpuiSiblingPaths,
  launchDevApp
} from './lib/app-launcher.mjs'
import { mainWindowProblem } from './lib/gpui-windows-launch.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'

const at = process.argv.indexOf('--binary')
const given = at >= 0 ? process.argv[at + 1] : undefined
if (at >= 0 && !given?.trim()) {
  console.error(
    '[gpui-launch] --binary needs a path: node scripts/check-gpui-launch.mjs --binary <Videorc.exe>'
  )
  process.exit(1)
}
const launch = process.argv.includes('--launch')
// The gate runner names the binary in VIDEORC_GPUI_APP_BINARY (never as an argument).
const binary = given ?? gpuiAppBinaryPath()
const { problems, warnings } = gpuiLaunchProblems({ binary, exists: existsSync })
const siblings = gpuiSiblingPaths({ binary })
console.log(`[gpui-launch] app ${siblings.app}`)
console.log(`[gpui-launch] backend ${siblings.backend}`)
console.log(`[gpui-launch] mcp ${siblings.mcp}`)
for (const warning of warnings) console.warn(`[gpui-launch] warning: ${warning}`)
for (const problem of problems) console.error(`[gpui-launch] ${problem}`)
if (problems.length > 0) process.exit(1)
if (!launch) {
  console.log('[gpui-launch] ok')
  process.exit(0)
}

const stateDir = mkdtempSync(join(tmpdir(), 'gpui-launch-check-'))
let app = null
try {
  app = await launchDevApp({
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_GPUI_APP_BINARY: binary,
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_SMOKE_OUTPUT_DIR: join(stateDir, 'out'),
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile')
    },
    timeoutMs: 180_000,
    requiredMarkers: ['preview-motion-ready', 'backend-ready']
  })
  // The window's accessibility tree can trail the handshake by a few seconds
  // (the parity sweep retries its first read too): ask for up to a minute.
  let tree = null
  let problem = 'no ui-tree answer yet'
  const deadline = Date.now() + 60_000
  while (Date.now() < deadline) {
    try {
      tree = await requestSmokeCommand(
        app.connections['preview-motion-ready'],
        'ui-tree',
        { depth: 1 },
        { timeoutMs: 15_000 }
      )
      problem = mainWindowProblem(tree)
    } catch (error) {
      problem = error?.message ?? String(error)
    }
    if (!problem) break
    await new Promise((resolveWait) => setTimeout(resolveWait, 1000))
  }
  if (problem) throw new Error(problem)
  const { width, height } = tree.bounds
  console.log(
    `[gpui-launch] started: main window "${tree.label ?? ''}" ${Math.round(width)}x${Math.round(height)}, backend up`
  )
} catch (error) {
  console.error(`[gpui-launch] the app did not start: ${error?.message ?? error}`)
  process.exitCode = 1
} finally {
  if (app) await app.stop().catch(() => {})
  // Windows may hold the folder a moment longer than the app runs.
  rmSync(stateDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 250 })
}
if (!process.exitCode) console.log('[gpui-launch] ok')
