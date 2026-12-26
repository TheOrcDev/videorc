// Reads one run's summary and says whether it ended as it had to.
// judge.mjs <clean|a|b> <evidence folder> <exit code>
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'

const [want, dir, code] = process.argv.slice(2)
const path = join(dir, 'smart-scenes-summary.json')
const summary = existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : {}
const log = existsSync(join(dir, 'dev-app.log'))
  ? readFileSync(join(dir, 'dev-app.log'), 'utf8')
  : ''
const outputs = summary.steps?.hide?.outputs ?? {}
const problems = []
for (const name of ['recording', 'stream', 'screenFile', 'clip']) {
  const output = outputs[name]
  const leak = (output?.failures ?? []).some((line) =>
    /show the screen while it was hidden/.test(line)
  )
  const pace = output?.pace
  console.log(
    `    ${name}: ${output ? (output.skipped || output.shed ? 'NOT JUDGED' : output.ok ? 'ok' : 'red') : 'missing'}` +
      ` leaks ${output?.content?.leaks?.length ?? 'n/a'}, pictures a second ${pace?.before?.perSecond ?? 'n/a'} before, ${pace?.after?.perSecond ?? 'n/a'} after, placed by ${output?.anchor?.by ?? 'n/a'}`
  )
  for (const line of output?.failures ?? []) console.log(`      ${line}`)
  if (output?.skipped) console.log(`      ${output.reason}`)
  if (want === 'clean' && (!output?.ok || output.skipped || output.shed))
    problems.push(`${name} is not green and judged`)
  if (want !== 'clean' && !leak) problems.push(`${name} does not name the leak`)
  // Fault b leaks at the Show only: the hidden span itself must hold.
  if (want === 'b' && output?.hidden?.leaks?.length !== 0)
    problems.push(`${name} is not hidden all the way to the Show`)
}
if (want === 'clean' && code !== '0') problems.push(`the smoke ended with ${code}`)
if (want !== 'clean') {
  if (code === '0') problems.push('the smoke passed with a fault in it')
  if (!log.includes(`[trial] Hide screen fault: ${want}`)) problems.push('the fault was not armed')
  if (want === 'a') {
    const count = (text) => log.split(text).length - 1
    const stored = count('a live picture went into the store while hidden')
    const drawn = count('the compositor draws live pictures while hidden')
    console.log(`    fault a: ${stored} live pictures into the store, ${drawn} hides drawn live`)
    if (!stored || !drawn) problems.push('the fault never fired')
  }
  if (want === 'b' && !log.includes('a picture from the hidden span went out: true'))
    problems.push('the fault never fired')
}
// The pictures after every switch, per recording.
for (const file of readdirSync(dir).filter((name) => name.endsWith('-recording.json'))) {
  const { pace = [] } = JSON.parse(readFileSync(join(dir, file), 'utf8'))
  if (!pace.length) continue
  const of = (key) => pace.map((row) => row[key]).filter((value) => value != null)
  const max = (key) => (of(key).length ? Math.max(...of(key)) : 'n/a')
  console.log(
    `    ${file.replace('-recording.json', '')}: ${pace.length} switches, new picture after at most ${max('cutAfterMs')} ms, the next at most ${max('nextPictureMs')} ms later, slowest ${of('perSecond').length ? Math.min(...of('perSecond')) : 'n/a'} a second, longest gap ${max('longestGapMs')} ms, never came ${pace.filter((row) => row.cutAfterMs == null).length}`
  )
}
for (const line of summary.verdict?.failures ?? [summary.error ?? 'no summary'])
  console.log(`    smoke: ${String(line).split('\n')[0].slice(0, 400)}`)
console.log(problems.length ? `AS WANTED: NO (${problems.join('; ')})` : 'AS WANTED: yes')
process.exit(problems.length ? 1 : 0)
