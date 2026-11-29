// Plan 260 review 2026-11-28, I10: the prebuilt libwebrtc the backend links is
// downloaded by webrtc-sys-build's build script, and only our patched copy
// (patches/webrtc-sys-build) checks it against a pinned SHA-256. A LiveKit bump
// that pulls another webrtc-sys-build from crates.io would leave the download
// unchecked with nothing but a cargo "patch was not used" warning; these tests
// fail instead.

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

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

describe('the libwebrtc download is pinned (I10)', () => {
  const patched = read('patches/webrtc-sys-build/Cargo.toml')
  const patchedVersion = /^version = "([^"]+)"/m.exec(patched)?.[1]
  const lib = read('patches/webrtc-sys-build/src/lib.rs')

  it('every webrtc-sys-build in Cargo.lock is our patched copy, at its version', () => {
    const builds = lockPackages(read('Cargo.lock')).filter(
      (entry) => entry.name === 'webrtc-sys-build'
    )
    assert.ok(builds.length > 0, 'Cargo.lock has no webrtc-sys-build')
    for (const entry of builds) {
      assert.equal(
        entry.source,
        null,
        `webrtc-sys-build ${entry.version} comes from ${entry.source}: its libwebrtc download is not checked; re-cut patches/webrtc-sys-build for it`
      )
      assert.equal(entry.version, patchedVersion)
    }
  })

  it('the root manifest patches it in', () => {
    assert.match(
      read('Cargo.toml'),
      /^\[patch\.crates-io\][^[]*^webrtc-sys-build = \{ path = "patches\/webrtc-sys-build" \}$/m
    )
  })

  it('pins every desktop platform with a SHA-256, for the tag it downloads', () => {
    assert.match(lib, /pub const WEBRTC_TAG: &str = "webrtc-a545de4";/)
    const pins = [...lib.matchAll(/\("([a-z0-9-]+-release)", "([0-9a-f]{64})"\)/g)].map(
      ([, triple, sha]) => [triple, sha]
    )
    assert.deepEqual(pins.map(([triple]) => triple).sort(), [
      'linux-arm64-release',
      'linux-x64-release',
      'mac-arm64-release',
      'mac-x64-release',
      'win-arm64-release',
      'win-x64-release'
    ])
  })

  it('verifies the archive before unpacking it, and names the pin in the cache folder', () => {
    const download = lib.slice(lib.indexOf('pub fn download_webrtc()'))
    const verify = download.indexOf('verify_archive(&mut file')
    const unpack = download.indexOf('zip::ZipArchive::new(')
    assert.ok(verify > 0 && unpack > verify, 'verify_archive must run before the zip is opened')
    assert.match(lib, /"livekit\/\{\}-\{\}-sha256-\{\}\/\{\}"/)
  })
})
