#!/usr/bin/env node
// Gaps B1: checks a GPUI Windows candidate folder (the GPUI signing job's
// artifact, as `gh run download` unpacks it) against the GPUI layout:
// `release.json`, the installer it names and its `.sha256`, `latest.yml` against
// the installer's bytes, the signing job's Authenticode and updater record, and
// the build job's staging manifest. On Windows it also re-reads the installer's
// Authenticode signature. Electron's Windows layout is
// `release:validate:windows` (`validate-windows-release-artifact.mjs`).
//
//   pnpm release:validate:gpui:windows -- --dir <dir> [--release-id X.Y.Z-beta.N]
//        [--source-commit SHA] [--publisher NAME] [--json]
import { resolve } from 'node:path'

import { authenticodeReader, gpuiWindowsCandidateProblems } from './lib/gpui-windows-release.mjs'

const VALUE_FLAGS = ['--dir', '--release-id', '--source-commit', '--publisher']

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (arg === '--json') {
      options.json = true
      continue
    }
    if (!VALUE_FLAGS.includes(arg)) throw new Error(`unknown argument ${arg}`)
    if (index + 1 >= argv.length || !argv[index + 1].trim()) throw new Error(`${arg} needs a value`)
    options[arg.slice(2)] = argv[++index]
  }
  if (!options.dir) throw new Error('--dir is required')
  return options
}

try {
  const options = parseArgs(process.argv.slice(2))
  const readSignature = authenticodeReader()
  const { problems, manifest } = gpuiWindowsCandidateProblems(resolve(options.dir), {
    expect: {
      publisherName: options.publisher?.trim(),
      releaseId: options['release-id'],
      sourceCommit: options['source-commit']
    },
    readSignature
  })
  if (options.json) console.log(JSON.stringify({ problems, manifest: manifest ?? null }, null, 2))
  if (!readSignature) {
    console.log(
      '[release:validate:gpui:windows] not Windows: Authenticode is not re-read (the signing record, bound by SHA-256, is checked)'
    )
  }
  if (problems.length) {
    throw new Error(`\n  - ${problems.join('\n  - ')}`)
  }
  console.log(
    `[release:validate:gpui:windows] PASS: ${manifest.releaseId} ${manifest.filename} sha256 ${manifest.sha256} (${manifest.sizeBytes} bytes), source ${manifest.sourceCommit}`
  )
} catch (error) {
  console.error(
    `[release:validate:gpui:windows] FAIL (${error instanceof Error ? error.message : error})`
  )
  process.exitCode = 1
}
