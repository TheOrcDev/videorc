#!/usr/bin/env node
// Gaps B1: the GPUI Windows signing job's last write. Beside the signed installer
// in <dir> it writes `latest.yml` (the GPUI feed file), `release.json` (the
// download manifest) and `<installer>.sha256`, then checks the whole folder the
// way every later step will (`scripts/lib/gpui-windows-release.mjs`). It sends
// nothing anywhere and never overwrites a file.
//
//   node scripts/write-gpui-windows-candidate.mjs --dir <dir> --release-id X.Y.Z-beta.N
//        --source-commit <sha> --publisher <name> [--staged <win-unpacked>] [--released-at ISO]
import { resolve } from 'node:path'

import {
  authenticodeReader,
  readGpuiWindowsCandidate,
  writeGpuiWindowsCandidate
} from './lib/gpui-windows-release.mjs'

const log = (line) => console.log(`[gpui-windows-candidate] ${line}`)
const VALUE_FLAGS = [
  '--dir',
  '--release-id',
  '--source-commit',
  '--publisher',
  '--staged',
  '--released-at'
]

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (!VALUE_FLAGS.includes(arg)) throw new Error(`unknown argument ${arg}`)
    if (index + 1 >= argv.length || !argv[index + 1].trim()) throw new Error(`${arg} needs a value`)
    options[arg.slice(2)] = argv[++index]
  }
  for (const flag of VALUE_FLAGS.slice(0, 4)) {
    if (!options[flag.slice(2)]) throw new Error(`${flag} is required`)
  }
  return options
}

try {
  const options = parseArgs(process.argv.slice(2))
  const dir = resolve(options.dir)
  await writeGpuiWindowsCandidate({
    dir,
    log,
    publisherName: options.publisher,
    releaseId: options['release-id'],
    sourceCommit: options['source-commit'],
    ...(options.staged ? { stagedDir: resolve(options.staged) } : {}),
    ...(options['released-at'] ? { releasedAt: options['released-at'] } : {})
  })
  const candidate = readGpuiWindowsCandidate(dir, {
    expect: {
      publisherName: options.publisher.trim(),
      releaseId: options['release-id'],
      sourceCommit: options['source-commit']
    },
    readSignature: authenticodeReader()
  })
  log(
    `PASS: ${candidate.manifest.releaseId} ${candidate.manifest.filename} sha256 ${candidate.manifest.sha256} (${candidate.manifest.sizeBytes} bytes)`
  )
  process.stdout.write(candidate.manifestText)
} catch (error) {
  console.error(`[gpui-windows-candidate] FAIL (${error instanceof Error ? error.message : error})`)
  process.exitCode = 1
}
