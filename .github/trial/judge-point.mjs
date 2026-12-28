// Reads one run's report and says whether it ended as it had to.
// judge-point.mjs <clean|fault> <evidence folder> <exit code> <the run's lines>
import { existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const [want, dir, code, linesPath] = process.argv.slice(2)
const path = join(dir, 'point-report.json')
const report = existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : {}
const lines = existsSync(linesPath) ? readFileSync(linesPath, 'utf8') : ''
const problems = []
const passes = ['pattern', 'pieces', 'window', 'clips']
for (const name of passes) {
  const pass = report.passes?.[name]
  console.log(
    `  ${name}: ${!pass ? 'did not run' : pass.skipped ? `SKIPPED (${pass.skipped})` : pass.ok ? 'ok' : 'red'}`
  )
  for (const [output, { ok, frames, failures, marks }] of Object.entries(pass?.outputs ?? {})) {
    const seen = marks.map((mark) => `${mark.look} ${mark.seconds.toFixed(2)} s`).join(', ')
    console.log(`    ${output}: ${ok ? 'ok' : 'red'}, ${frames} pictures, ${seen || 'no marks'}`)
    for (const failure of failures) console.log(`      ${failure}`)
  }
  if (!pass || pass.skipped) problems.push(`${name} was not judged`)
  else if (want === 'clean' && !pass.ok) problems.push(`${name} is red`)
}
console.log(`  names said again after a slow read: ${report.slowReads ?? 0}`)
if (report.error) {
  console.log(`  ${String(report.error).slice(0, 600)}`)
  problems.push('it stopped before its end')
}
if (want === 'clean' && code !== '0') problems.push(`the smoke ended with ${code}`)
if (want === 'fault') {
  if (code === '0') problems.push('the smoke passed with a fault in it')
  if (!lines.includes('[trial] Point fault: true')) problems.push('the fault was not armed')
  // The phrase's ring is where the pointer went, and the key's is still right.
  for (const [pass, output, name] of [
    ['pattern', 'recording', 'look at this'],
    ['pattern', 'stream-horizontal', 'look at this'],
    ['pattern', 'stream-vertical', 'look at this'],
    ['pieces', 'recording', 'look at this, from a piece']
  ]) {
    const { failures = [], rows = [] } = report.passes?.[pass]?.outputs?.[output] ?? {}
    // The pointer went to the middle: 0.5.
    if (
      !failures.some((line) => line.startsWith(`${name}: x is `) && / x is 0\.(49|50)/.test(line))
    )
      problems.push(`${pass} ${output} does not name the wrong place`)
    if (pass === 'pattern' && !rows.find((row) => row.name === 'Point here')?.ok)
      problems.push(`${output}: the key's mark is red too`)
  }
  if (report.passes?.clips && !report.passes.clips.ok) problems.push('clips is red too')
}
console.log(problems.length ? `AS WANTED: NO (${problems.join('; ')})` : 'AS WANTED: yes')
process.exit(problems.length ? 1 : 0)
