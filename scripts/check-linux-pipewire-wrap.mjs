#!/usr/bin/env node
// Plan 260 review 2026-11-28, I10: a post-link check of a Linux backend.
// Every pw_* function libwebrtc stubs into the binary must be wrapped by
// build.rs's PIPEWIRE_STUBBED, and every wrapped one must have its forwarder
// (`scripts/lib/linux-pipewire-wrap.mjs` says why).
//
//   pnpm check:linux-pipewire-wrap -- --binary target/debug/videorc-backend
//
// Linux (ogre, or a linux.yml step after the backend links); it needs binutils'
// `nm` (VIDEORC_NM names another, e.g. llvm-nm). Read an unstripped build.

import { spawnSync } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  definedPipewireFunctions,
  definedSymbols,
  pipewireWrapProblems,
  stubbedListFromBuildRs,
  wrapsWithNoStubLeft
} from './lib/linux-pipewire-wrap.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

function main() {
  const args = process.argv.slice(2).filter((arg) => arg !== '--')
  const at = args.indexOf('--binary')
  if (at < 0 || !args[at + 1]) {
    throw new Error('usage: pnpm check:linux-pipewire-wrap -- --binary <linked videorc-backend>')
  }
  const binary = path.resolve(args[at + 1])
  if (!existsSync(binary)) throw new Error(`no binary at ${binary}`)
  const nm = process.env.VIDEORC_NM ?? 'nm'
  const listed = spawnSync(nm, ['--defined-only', binary], {
    encoding: 'utf8',
    maxBuffer: 1024 * 1024 * 1024
  })
  if (listed.error || listed.status !== 0) {
    throw new Error(
      `${nm} --defined-only failed: ${listed.error?.message ?? listed.stderr.trim() ?? listed.status}`
    )
  }
  const stubbed = stubbedListFromBuildRs(
    readFileSync(path.join(root, 'crates/videorc-backend/build.rs'), 'utf8')
  )
  const symbols = definedSymbols(listed.stdout)
  const problems = pipewireWrapProblems({ symbols, stubbed })
  const functions = definedPipewireFunctions(symbols)
  console.log(
    JSON.stringify(
      {
        binary,
        stubbed: stubbed.length,
        forwarders: stubbed.filter((name) =>
          symbols.some((symbol) => symbol.name === `__wrap_${name}`)
        ).length,
        // A pw_* function here is a libwebrtc stub that survived the link.
        pipewireFunctionsDefined: functions,
        pipewireDataSymbols: symbols.filter((s) => /^pw_/.test(s.name)).length - functions.length,
        // Expected: all of them (the linker drops a stub nothing references).
        wrapsWithNoStubLeft: wrapsWithNoStubLeft({ symbols, stubbed }).length
      },
      null,
      2
    )
  )
  if (problems.length > 0) {
    for (const problem of problems) console.error(`check:linux-pipewire-wrap: ${problem}`)
    process.exitCode = 1
    return
  }
  console.log(
    `check:linux-pipewire-wrap: OK (no unwrapped pw_* stub in the binary; all ${stubbed.length} wrapped names have their forwarder)`
  )
}

try {
  main()
} catch (error) {
  console.error(`check:linux-pipewire-wrap: ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
