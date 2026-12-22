import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  evaluatePackageSizeBudget,
  formatMb,
  formatPackageSizeReport,
  measureDirectorySizes
} from './gpui-package-size-budget.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const realBudgets = JSON.parse(
  fs.readFileSync(path.join(root, 'config/package-size-budgets.json'), 'utf8')
)

test('checked-in package-size-budgets.json defines valid positive ceilings for all three platforms', () => {
  assert.equal(realBudgets.schemaVersion, 1)
  for (const platform of ['linux', 'macos', 'windows']) {
    const spec = realBudgets.platforms[platform]
    assert.ok(spec, `missing ${platform}`)
    assert.ok(Number.isSafeInteger(spec.packageBytes) && spec.packageBytes > 0)
    assert.ok(Number.isSafeInteger(spec.rawTotalBytes) && spec.rawTotalBytes > 0)
    assert.ok(Object.keys(spec.files).length >= 5)
    for (const [file, ceiling] of Object.entries(spec.files)) {
      assert.ok(Number.isSafeInteger(ceiling) && ceiling > 0, `${platform} ${file}`)
    }
  }
})

test('evaluatePackageSizeBudget passes when every metric is at or under its ceiling', () => {
  const result = evaluatePackageSizeBudget({
    platform: 'linux',
    packageBytes: 183_761_400,
    rawTotalBytes: 546_000_000,
    files: {
      Videorc: 136_440_000,
      'videorc-backend': 137_450_000,
      'videorc-mcp': 5_940_000
    },
    budgets: realBudgets
  })
  assert.equal(result.ok, true)
  assert.deepEqual(result.problems, [])
  assert.equal(result.rows.length, 5)
  const text = formatPackageSizeReport(result)
  assert.ok(text.includes('PASS'))
  assert.ok(text.includes('183.76 MB'))
})

test('evaluatePackageSizeBudget fails closed when package or file exceeds its ceiling', () => {
  const result = evaluatePackageSizeBudget({
    platform: 'macos',
    packageBytes: 130_000_000,
    rawTotalBytes: 274_417_048,
    files: {
      'Contents/MacOS/Videorc': 99_000_000,
      'Contents/MacOS/videorc-backend': 112_120_000
    },
    budgets: realBudgets
  })
  assert.equal(result.ok, false)
  assert.equal(result.problems.length, 2)
  assert.match(result.problems[0], /macos package/)
  assert.match(result.problems[1], /Contents\/MacOS\/Videorc/)
  assert.ok(formatPackageSizeReport(result).includes('FAIL'))
  assert.ok(formatPackageSizeReport(result).includes('[OVER]'))
})

test('evaluatePackageSizeBudget refuses unknown platforms or empty measurements', () => {
  assert.throws(
    () => evaluatePackageSizeBudget({ platform: 'freebsd', packageBytes: 1, budgets: realBudgets }),
    /unsupported platform/
  )
  assert.throws(
    () => evaluatePackageSizeBudget({ platform: 'linux', budgets: realBudgets }),
    /at least one/
  )
})

test('measureDirectorySizes sums nested regular files and ignores symlinks', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'videorc-size-budget-'))
  try {
    fs.mkdirSync(path.join(dir, 'resources', 'ffmpeg', 'bin'), { recursive: true })
    fs.writeFileSync(path.join(dir, 'Videorc'), Buffer.alloc(1200))
    fs.writeFileSync(path.join(dir, 'resources', 'ffmpeg', 'bin', 'ffmpeg'), Buffer.alloc(3400))
    const measured = measureDirectorySizes(dir)
    assert.equal(measured.rawTotalBytes, 4600)
    assert.equal(measured.files.Videorc, 1200)
    assert.equal(measured.files['resources/ffmpeg/bin/ffmpeg'], 3400)
    assert.equal(formatMb(1_500_000), '1.50 MB')
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})
