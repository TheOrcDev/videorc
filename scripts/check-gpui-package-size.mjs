#!/usr/bin/env node
// Plan 280: CI size budget check for GPUI packages across Linux, macOS and Windows.
//
//   pnpm check:package-size -- --platform linux|macos|windows
//                              [--package <AppImage|dmg|installer.exe>]
//                              [--dir <AppDir|Videorc.app|win-unpacked>]
//                              [--budget <config/package-size-budgets.json>]
//                              [--report-only]

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  evaluatePackageSizeBudget,
  formatPackageSizeReport,
  measureDirectorySizes
} from './lib/gpui-package-size-budget.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

function parseArgs(argv) {
  const options = { reportOnly: false }
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    const [flag, inline] = arg.split('=', 2)
    const value = () => {
      if (inline !== undefined) return inline
      index += 1
      if (index >= argv.length) throw new Error(`${flag} needs a value`)
      return argv[index]
    }
    switch (flag) {
      case '--platform':
      case '--package':
      case '--dir':
      case '--budget':
        options[flag.slice(2)] = value()
        break
      case '--report-only':
        options.reportOnly = true
        break
      case '-h':
      case '--help':
        options.help = true
        break
      default:
        throw new Error(`unknown argument ${arg}`)
    }
  }
  return options
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm check:package-size -- --platform linux|macos|windows [--package FILE] [--dir DIR] [--budget FILE] [--report-only]'
    )
    return
  }
  if (!options.platform) {
    throw new Error('--platform is required (linux, macos or windows)')
  }
  const budgetPath = path.resolve(
    options.budget ?? path.join(root, 'config/package-size-budgets.json')
  )
  const budgets = JSON.parse(fs.readFileSync(budgetPath, 'utf8'))

  let packageBytes = null
  if (options.package) {
    const pkgPath = path.resolve(options.package)
    if (!fs.existsSync(pkgPath)) throw new Error(`package file not found: ${pkgPath}`)
    packageBytes = fs.statSync(pkgPath).size
  }

  let rawTotalBytes = null
  let files = null
  if (options.dir) {
    const dirPath = path.resolve(options.dir)
    if (!fs.existsSync(dirPath)) throw new Error(`package directory not found: ${dirPath}`)
    const measured = measureDirectorySizes(dirPath)
    rawTotalBytes = measured.rawTotalBytes
    files = measured.files
  }

  const evaluation = evaluatePackageSizeBudget({
    platform: options.platform,
    packageBytes,
    rawTotalBytes,
    files,
    budgets
  })
  console.log(formatPackageSizeReport(evaluation))
  if (!evaluation.ok) {
    for (const problem of evaluation.problems) {
      console.error(`[check-package-size] ${problem}`)
    }
    if (!options.reportOnly) {
      process.exitCode = 1
    }
  }
}

try {
  main()
} catch (error) {
  console.error(`[check-package-size] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
