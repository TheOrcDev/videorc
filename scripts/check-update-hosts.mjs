#!/usr/bin/env node
// `pnpm release:check:update-hosts [--feeds-only]`: videorc.app and
// videorc.com serve the same updates. Public GETs; publishes nothing.
import { compareUpdateHosts } from './lib/update-hosts.mjs'

const rows = await compareUpdateHosts({ files: !process.argv.includes('--feeds-only') })
for (const row of rows) {
  console.log(
    `${row.ok ? 'same' : 'FAIL'}  ${row.status}  ${row.bytes} bytes  ${row.path}  ${row.why}`.trimEnd()
  )
}
if (rows.some((row) => !row.ok)) {
  console.error('The two update hosts do not serve the same updates.')
  process.exitCode = 1
}
