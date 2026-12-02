#!/usr/bin/env node
// Issue #2700: the job's verdict for the Windows startup incident diagnostics,
// from the controlled-audio case's report and the same run's FFmpeg-tone
// control (`lib/windows-incident-judge.mjs` says what is forgiven).
//
//   node scripts/judge-windows-incident.mjs --case <incident-report.json> --control <incident-report.json>

import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'

import { judgeIncident } from './lib/windows-incident-judge.mjs'

const args = process.argv.slice(2).filter((arg) => arg !== '--')
const value = (flag) => {
  const at = args.indexOf(flag)
  return at >= 0 ? args[at + 1] : undefined
}
const read = (file) => (file && existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : null)
const casePath = value('--case')
const controlPath = value('--control')
if (!casePath) {
  console.error('usage: judge-windows-incident.mjs --case <report> --control <report>')
  process.exit(2)
}
const decision = judgeIncident(read(casePath), read(controlPath))
for (const line of decision.lines) console.log(`[incident-judge] ${line}`)
const out = path.join(path.dirname(path.resolve(casePath)), 'incident-judgement.json')
writeFileSync(out, `${JSON.stringify(decision, null, 2)}\n`)
console.log(`Incident judgement ${decision.verdict}: ${out}`)
process.exitCode = decision.verdict === 'PASS' ? 0 : decision.verdict === 'BLOCKED' ? 2 : 1
