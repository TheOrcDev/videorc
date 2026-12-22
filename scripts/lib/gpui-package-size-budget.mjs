// Plan 280: pure package & binary size budget evaluator for GPUI packages
// across Linux, macOS and Windows. Used by `scripts/check-gpui-package-size.mjs`
// in CI so package size cannot silently creep back up.

import fs from 'node:fs'
import path from 'node:path'

export const SUPPORTED_PLATFORMS = Object.freeze(['linux', 'macos', 'windows'])

/**
 * Walks `dir` (without following symlinks) and returns total raw bytes plus a
 * `/`-separated relative-path map of regular file sizes.
 */
export function measureDirectorySizes(dir) {
  const files = {}
  let rawTotalBytes = 0
  function walk(current) {
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const full = path.join(current, entry.name)
      if (entry.isSymbolicLink()) continue
      if (entry.isDirectory()) {
        walk(full)
      } else if (entry.isFile()) {
        const size = fs.statSync(full).size
        const relative = path.relative(dir, full).split(path.sep).join('/')
        files[relative] = size
        rawTotalBytes += size
      }
    }
  }
  walk(dir)
  return { rawTotalBytes, files }
}

/** Formats bytes as decimal MB (1,000,000 B) for human-readable reports. */
export function formatMb(bytes) {
  return `${(bytes / 1_000_000).toFixed(2)} MB`
}

/**
 * Evaluates measured package/directory/file sizes against `budgets` (parsed
 * `config/package-size-budgets.json`). Pure: performs no filesystem I/O.
 */
export function evaluatePackageSizeBudget({
  platform,
  packageBytes = null,
  rawTotalBytes = null,
  files = null,
  budgets
}) {
  if (!SUPPORTED_PLATFORMS.includes(platform)) {
    throw new Error(
      `unsupported platform ${JSON.stringify(platform)} (expected ${SUPPORTED_PLATFORMS.join(', ')})`
    )
  }
  const spec = budgets?.platforms?.[platform]
  if (!spec) {
    throw new Error(`budget file has no entry for platform ${JSON.stringify(platform)}`)
  }
  if (packageBytes === null && rawTotalBytes === null && files === null) {
    throw new Error('pass at least one of packageBytes, rawTotalBytes or files to evaluate')
  }

  const rows = []
  const problems = []

  const record = (metric, actual, ceiling) => {
    const delta = actual - ceiling
    const ok = actual <= ceiling
    rows.push({ metric, actualBytes: actual, ceilingBytes: ceiling, deltaBytes: delta, ok })
    if (!ok) {
      problems.push(
        `${platform} ${metric} is ${formatMb(actual)} (${actual} B), exceeding ceiling ${formatMb(ceiling)} (${ceiling} B) by +${formatMb(delta)}`
      )
    }
  }

  if (packageBytes !== null && typeof spec.packageBytes === 'number') {
    record('package', packageBytes, spec.packageBytes)
  }
  if (rawTotalBytes !== null && typeof spec.rawTotalBytes === 'number') {
    record('installed-raw', rawTotalBytes, spec.rawTotalBytes)
  }
  if (files !== null && spec.files && typeof spec.files === 'object') {
    for (const [relative, ceiling] of Object.entries(spec.files)) {
      if (!(relative in files)) {
        rows.push({
          metric: relative,
          actualBytes: null,
          ceilingBytes: ceiling,
          deltaBytes: null,
          missing: true,
          ok: false
        })
        problems.push(
          `${platform} ${relative} is MISSING (budgeted <= ${formatMb(ceiling)}; update config/package-size-budgets.json if the file was intentionally renamed or removed)`
        )
        continue
      }
      record(relative, files[relative], ceiling)
    }
  }

  return {
    platform,
    ok: problems.length === 0,
    rows,
    problems
  }
}

/** Formats an evaluation into a plain aligned table for CI logs. */
export function formatPackageSizeReport(evaluation) {
  const header = `Package size budget (${evaluation.platform}): ${evaluation.ok ? 'PASS' : 'FAIL'}`
  const lines = [header]
  for (const row of evaluation.rows) {
    if (row.missing) {
      lines.push(
        `  [MISS] ${row.metric.padEnd(48)} ${'MISSING'.padStart(10)} / ${formatMb(row.ceilingBytes).padStart(10)}`
      )
      continue
    }
    const sign = row.deltaBytes > 0 ? '+' : ''
    const status = row.ok ? 'OK  ' : 'OVER'
    lines.push(
      `  [${status}] ${row.metric.padEnd(48)} ${formatMb(row.actualBytes).padStart(10)} / ${formatMb(row.ceilingBytes).padStart(10)} (${sign}${formatMb(row.deltaBytes)})`
    )
  }
  return lines.join('\n')
}
