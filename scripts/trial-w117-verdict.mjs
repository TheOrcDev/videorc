// Trial W117, never merged. trial-w117-verdict.mjs <fix|control> <resize-result.json>
// The fix must fill the picture after every resize. The control must be seen
// with the empty strip, or a pass of the fix would prove nothing.
import { existsSync, readFileSync } from 'node:fs'

const [what, file] = process.argv.slice(2)
if (!existsSync(file)) {
  console.log('NO VERDICT: the smoke never reached the resize step')
  process.exit(2)
}
const result = JSON.parse(readFileSync(file, 'utf8'))
for (const row of result.rows ?? []) console.log(JSON.stringify(row))
for (const failure of result.failures ?? []) console.log(`- ${failure}`)
if (result.rows?.length !== 3) {
  console.log('NO VERDICT: the resize step did not read three sizes')
  process.exit(2)
}
const good = what === 'fix' ? result.ok === true : result.ok === false
console.log(
  `VERDICT ${what}: ${good ? 'as it must be' : 'WRONG'} (resize ${result.ok ? 'fills' : 'fails'})`
)
process.exit(good ? 0 : 1)
