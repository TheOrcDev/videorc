#!/usr/bin/env node
// check-gpui-launch: can the smokes start the GPUI app from this binary? Prints
// what is missing (the app, the backend beside it, the MCP bridge) and exits 1 on
// anything that would stop the launch. The Windows gate runner runs it after the
// build and before the first app-driven smoke (plan 260 WC-4.1).
//
//   node scripts/check-gpui-launch.mjs [--binary <Videorc.exe>]
//
// Without --binary it checks what the launcher would start (`gpuiAppBinaryPath`:
// VIDEORC_GPUI_APP_BINARY, else target/<profile>/Videorc).
import { existsSync } from 'node:fs'

import { gpuiAppBinaryPath, gpuiLaunchProblems, gpuiSiblingPaths } from './lib/app-launcher.mjs'

const at = process.argv.indexOf('--binary')
const given = at >= 0 ? process.argv[at + 1] : undefined
if (at >= 0 && !given?.trim()) {
  console.error(
    '[gpui-launch] --binary needs a path: node scripts/check-gpui-launch.mjs --binary <Videorc.exe>'
  )
  process.exit(1)
}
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
console.log('[gpui-launch] ok')
