#!/usr/bin/env node
// `pnpm check:gpui-patches`: each vendored crate (patches/gpui-pre, patches/gpui-pre-apple,
// patches/gpui-pre-linux, and patches/global-hotkey, which is not GPUI) is the crates.io crate with
// its patches/<crate>.patch applied, file for file. No build; the crate comes from cargo's registry,
// or from crates.io when this machine has none.

import { resolve } from 'node:path'

import { VENDORED_CRATES, checkVendoredCrate } from './lib/gpui-patch-drift.mjs'

const root = resolve(import.meta.dirname, '..')
let failed = false
for (const spec of VENDORED_CRATES) {
  const { name, version, problems } = await checkVendoredCrate(root, spec)
  if (problems.length === 0) {
    console.log(`${spec.tree} = ${name} ${version} + ${spec.patch}`)
    continue
  }
  failed = true
  console.error(
    `${spec.tree} is not ${name} ${version} + ${spec.patch}. Change both together: regenerate the patch with ` +
      `\`diff -u --label a/<file> --label b/<file> <registry crate>/<file> ${spec.tree}/<file>\`.\n` +
      problems.map((problem) => `  ${problem}`).join('\n')
  )
}
if (failed) process.exit(1)
