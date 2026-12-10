#!/usr/bin/env node
// W198b: carry a debug GPUI app's run-time shader sources to another machine
// (scripts/lib/gpui-debug-shaders.mjs says why).
//
//   node scripts/gpui-windows-debug-shaders.mjs stage --binary target/debug/Videorc.exe --out <dir>
//   node scripts/gpui-windows-debug-shaders.mjs restore --binary target/debug/Videorc.exe --from <dir>
import { execFileSync } from 'node:child_process'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { parseArgs } from 'node:util'

import { MANIFEST_FILE, restoreShaders, stageShaders } from './lib/gpui-debug-shaders.mjs'

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    binary: { type: 'string' },
    out: { type: 'string' },
    from: { type: 'string' },
    target: { type: 'string', default: 'x86_64-pc-windows-msvc' }
  }
})
const [mode] = positionals
const log = (line) => console.log(`[gpui-debug-shaders] ${line}`)
if (!values.binary) throw new Error('--binary <Videorc.exe> is required')

if (mode === 'stage') {
  if (!values.out) throw new Error('stage needs --out <dir>')
  const metadata = JSON.parse(
    execFileSync(
      'cargo',
      ['metadata', '--locked', '--format-version', '1', '--filter-platform', values.target],
      { encoding: 'utf8', maxBuffer: 256 * 1024 * 1024, timeout: 300_000 }
    )
  )
  const manifest = stageShaders({ binary: values.binary, out: values.out, metadata })
  writeFileSync(join(values.out, MANIFEST_FILE), `${JSON.stringify(manifest, null, 2)}\n`)
  log(
    `staged ${manifest.files.join(', ')} from ${manifest.dir} (the folder ${values.binary} opens)`
  )
} else if (mode === 'restore') {
  if (!values.from) throw new Error('restore needs --from <dir>')
  const { dir, written } = restoreShaders({ from: values.from, binary: values.binary })
  log(
    written.length > 0
      ? `restored ${written.length} file(s) to ${join(dir, 'src')}`
      : `${join(dir, 'src')} already has the shaders`
  )
} else {
  throw new Error('usage: gpui-windows-debug-shaders.mjs stage|restore --binary <exe> ...')
}
