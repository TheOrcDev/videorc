// global-hotkey's X11 thread polled for (un)register requests every 50 ms
// while each request blocks the app's main thread: about 450 ms of X11
// start-up and a freeze on every shortcut change. Our copy
// (patches/global-hotkey) waits on the channel instead. A bump that pulls
// another global-hotkey from crates.io would drop the fix with nothing but a
// cargo "patch was not used" warning; these tests fail instead.

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import { VENDORED_CRATES } from './gpui-patch-drift.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const read = (file) => readFileSync(path.join(root, file), 'utf8')

/** `[[package]]` blocks of Cargo.lock as `{ name, version, source }`. */
function lockPackages(text) {
  return text
    .split('[[package]]')
    .slice(1)
    .map((block) => ({
      name: /^name = "([^"]+)"/m.exec(block)?.[1],
      version: /^version = "([^"]+)"/m.exec(block)?.[1],
      source: /^source = "([^"]+)"/m.exec(block)?.[1] ?? null
    }))
}

describe('global-hotkey is our patched copy (X11 waits on its channel)', () => {
  const patchedVersion = /^version = "([^"]+)"/m.exec(read('patches/global-hotkey/Cargo.toml'))?.[1]
  const x11 = read('patches/global-hotkey/src/platform_impl/x11/mod.rs')

  it('every global-hotkey in Cargo.lock is our copy, at its version', () => {
    const copies = lockPackages(read('Cargo.lock')).filter(
      (entry) => entry.name === 'global-hotkey'
    )
    assert.ok(copies.length > 0, 'Cargo.lock has no global-hotkey')
    for (const entry of copies) {
      assert.equal(
        entry.source,
        null,
        `global-hotkey ${entry.version} comes from ${entry.source}: re-cut patches/global-hotkey for it`
      )
      assert.equal(entry.version, patchedVersion)
    }
  })

  it('the root manifest patches it in', () => {
    assert.match(
      read('Cargo.toml'),
      /^\[patch\.crates-io\][^[]*^global-hotkey = \{ path = "patches\/global-hotkey" \}$/m
    )
  })

  it('the X11 thread waits for messages instead of sleeping', () => {
    assert.match(x11, /thread_rx\.recv_timeout\(/)
    assert.doesNotMatch(x11, /thread_rx\.try_recv\(\)/)
    assert.doesNotMatch(x11, /thread::sleep/)
  })

  it('the drift check covers it', () => {
    assert.ok(
      VENDORED_CRATES.some(
        (spec) =>
          spec.name === 'global-hotkey' &&
          spec.tree === 'patches/global-hotkey' &&
          spec.patch === 'patches/global-hotkey.patch'
      )
    )
  })
})
