// Trial only, never merged (W414): what one run says, in numbers.
// node w414-report.mjs <folder> <good|fault> : a planted fault must be seen.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const [folder, want] = process.argv.slice(2)
const summary = JSON.parse(readFileSync(join(folder, 'scene-window-switch-summary.json'), 'utf8'))
const lines = readFileSync(join(folder, 'dev-app.log'), 'utf8').split('\n')
const middle = (values) => {
  const sorted = values.filter((value) => value != null).sort((a, b) => a - b)
  if (!sorted.length) return 'none'
  const at = (part) => sorted[Math.min(sorted.length - 1, Math.floor(part * sorted.length))]
  return `half under ${at(0.5)}, 95 % under ${at(0.95)}, longest ${sorted.at(-1)} (${sorted.length})`
}
const problems = []
if (summary.skipped) problems.push(`skipped: ${summary.reason}`)
if (summary.error) problems.push(`error: ${summary.error.split('\n')[0]}`)
console.log(`windows: ${JSON.stringify(summary.trial ?? null)}`)
for (const [name, variant] of Object.entries(summary.variants ?? {})) {
  const from = variant.switches[0]?.requestedAtMs
  const to = variant.switches.at(-1)?.requestedAtMs + 3_000
  const own = lines.filter((line) => {
    const at = Date.parse(/(\d{4}-\d\d-\d\dT[\d:.]+Z)/.exec(line)?.[1] ?? '')
    return at >= from - 5 && at <= to
  })
  const inPlace = own.filter((line) => line.includes('reason=swap-in-place'))
  const still = inPlace.filter((line) => line.includes('still_picture=true'))
  const restarts = own.filter((line) => /reason=(swap-fallback|swap-unproven)/.test(line))
  const firstMs = inPlace.map((line) => Number(/first_frame_ms=(\d+)/.exec(line)?.[1]))
  console.log(`\n${name}: ${variant.switches.length} picks, ${variant.switches.filter((row) => !row.ok).length} failed`)
  console.log(`  in place ${inPlace.length}, of these by the still picture ${still.length}; restarts ${restarts.length}`)
  console.log(`  pick to the new window on the program, ms: ${middle(variant.switches.map((row) => row.programMs))}`)
  console.log(`  engine's own time to the first picture, ms: ${middle(firstMs)}`)
  const reasons = {}
  for (const line of restarts) {
    const reason = `${/reason=(\S+)/.exec(line)[1]} ${/detail=(.*)$/.exec(line)?.[1] ?? ''}`
    reasons[reason] = (reasons[reason] ?? 0) + 1
  }
  for (const [reason, count] of Object.entries(reasons)) console.log(`  restart x${count}: ${reason}`)
  if (variant.record) {
    const rows = variant.switches.map((row) => row.pixels).filter(Boolean)
    const sum = (key) => rows.reduce((total, row) => total + (row[key] ?? 0), 0)
    const cuts = rows.filter((row) => row.cutSeen).length
    console.log(
      `  recording: the new window seen after ${cuts} of ${variant.switches.length} picks, pick to picture ms: ${middle(rows.map((row) => row.latencyMs))}; old window again ${sum('afterCutOldWindowFrames')}, black ${sum('blackFrames')}, neither window ${sum('otherFrames')}`
    )
    if (cuts !== variant.switches.length) problems.push(`${name}: ${variant.switches.length - cuts} picks never showed the new window`)
    if (sum('afterCutOldWindowFrames')) problems.push(`${name}: the old window came back`)
    if (sum('blackFrames') || sum('otherFrames')) problems.push(`${name}: a picture of neither window`)
  }
  if (variant.switches.some((row) => !row.ok)) problems.push(`${name}: a pick failed`)
}
if (summary.offRuns) {
  const groups = {}
  for (const row of summary.offRuns) (groups[`${row.action}${row.trial ? ' during a slow restart' : ''}`] ??= []).push(row)
  for (const [name, rows] of Object.entries(groups)) {
    console.log(`\n${name}: ${rows.length} presses`)
    console.log(`  pictures of a dropped window after the answer: ${rows.reduce((total, row) => total + row.wrong, 0)}`)
    console.log(`  last window picture after the press, ms: ${middle(rows.map((row) => row.lastWindowMs))}`)
    console.log(`  old capture really ended after the press, ms: ${middle(rows.map((row) => row.captureEndedMs))}`)
    if (rows[0].action === 'third') console.log(`  third window there after, ms: ${middle(rows.map((row) => row.gammaMs))}`)
    if (rows[0].action === 'hide') console.log(`  back after Show, ms: ${middle(rows.map((row) => row.backAfterShowMs))}`)
    const bad = rows.filter(
      (row) =>
        row.error ||
        row.wrong ||
        (row.action === 'third' && row.gammaMs == null) ||
        (row.action === 'hide' && row.backAfterShowMs == null)
    )
    for (const row of bad) console.log(`  look: +${row.delayMs} ${row.order} wrong ${row.wrong} ${row.error ?? ''} ${row.screen}`)
    if (bad.length) problems.push(`${name}: ${bad.length} presses to look at`)
  }
}
console.log(`\n${problems.length ? problems.join('\n') : 'nothing wrong'}`)
// The judge itself is proven by the fault: pictures of the wrong window.
const seen = problems.some((problem) => /never showed the new window|old window came back/.test(problem))
if (want === 'fault') process.exit(seen && !summary.error && !summary.skipped ? 0 : 1)
process.exit(problems.length ? 1 : 0)
