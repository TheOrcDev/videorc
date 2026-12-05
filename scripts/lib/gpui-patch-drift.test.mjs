import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

import {
  VENDORED_CRATES,
  checkVendoredCrate,
  compareTrees,
  packageVersion,
  patchTargets
} from './gpui-patch-drift.mjs'

const write = (path, text) => {
  mkdirSync(join(path, '..'), { recursive: true })
  writeFileSync(path, text)
}

const CARGO = '[package]\nname = "fake-gpui"\nversion = "0.1.0"\n\n[dependencies]\nversion = "9"\n'
const ORIGINAL = 'fn a() {}\nfn b() {}\nfn c() {}\n'
const PATCHED = 'fn a() {}\nfn b() { videorc(); }\nfn c() {}\n'
const PATCH = [
  '# fake-gpui 0.1.0, one Videorc patch.',
  '#',
  '--- a/src/lib.rs',
  '+++ b/src/lib.rs',
  '@@ -1,3 +1,3 @@',
  ' fn a() {}',
  '-fn b() {}',
  '+fn b() { videorc(); }',
  ' fn c() {}',
  ''
].join('\n')

/** A repo with patches/fake-gpui (+ .patch) and a CARGO_HOME holding the clean crate. */
function fixture({ vendoredLib = PATCHED, patch = PATCH, crateIn = 'src' } = {}) {
  const base = mkdtempSync(join(tmpdir(), 'gpui-patch-drift-test-'))
  const root = join(base, 'repo')
  write(join(root, 'patches/fake-gpui/Cargo.toml'), CARGO)
  write(join(root, 'patches/fake-gpui/src/lib.rs'), vendoredLib)
  write(join(root, 'patches/fake-gpui.patch'), patch)
  const cargoHome = join(base, 'cargo')
  const crate = join(base, 'crate', 'fake-gpui-0.1.0')
  write(join(crate, 'Cargo.toml'), CARGO)
  write(join(crate, 'Cargo.toml.orig'), CARGO)
  write(join(crate, '.cargo-ok'), '{"v":1}')
  write(join(crate, 'src/lib.rs'), ORIGINAL)
  write(join(crate, 'examples/demo.rs'), 'fn main() {}\n')
  const tarball = join(base, 'fake-gpui-0.1.0.crate')
  execFileSync('tar', ['-czf', tarball, '-C', join(base, 'crate'), 'fake-gpui-0.1.0'])
  if (crateIn === 'src') {
    cpSync(crate, join(cargoHome, 'registry/src/index.example/fake-gpui-0.1.0'), {
      recursive: true
    })
  }
  if (crateIn === 'cache') {
    write(
      join(cargoHome, 'registry/cache/index.example/fake-gpui-0.1.0.crate'),
      readFileSync(tarball)
    )
  }
  return { base, root, cargoHome, tarball }
}

const SPEC = { name: 'fake-gpui', tree: 'patches/fake-gpui', patch: 'patches/fake-gpui.patch' }

test('the repo checks both vendored GPUI crates, each beside its patch', () => {
  assert.deepEqual(
    VENDORED_CRATES.map((spec) => [spec.name, spec.tree, spec.patch]),
    [
      ['gpui-pre', 'patches/gpui-pre', 'patches/gpui-pre.patch'],
      ['gpui-pre-apple', 'patches/gpui-pre-apple', 'patches/gpui-pre-apple.patch']
    ]
  )
})

test('packageVersion reads [package] version, not a dependency version', () => {
  assert.equal(packageVersion(CARGO), '0.1.0')
  assert.throws(() => packageVersion('[dependencies]\nversion = "1"\n'), /no \[package\] version/)
})

test('patchTargets lists the files a diff changes, once each', () => {
  const text = `${PATCH}--- a/src/x.rs\n+++ b/src/x.rs\n@@ -1 +1 @@\n-a\n+b\n--- a/src/lib.rs\n+++ b/src/lib.rs\n`
  assert.deepEqual(patchTargets(text), ['src/lib.rs', 'src/x.rs'])
})

test('compareTrees allows left-out registry files and names every drift', () => {
  const buf = (text) => Buffer.from(text)
  const patched = new Map([
    ['src/lib.rs', buf(PATCHED)],
    ['examples/demo.rs', buf('x')],
    ['Cargo.toml.orig', buf('y')]
  ])
  assert.deepEqual(
    compareTrees({
      vendored: new Map([['src/lib.rs', buf(PATCHED)]]),
      patched,
      targets: ['src/lib.rs']
    }),
    []
  )
  assert.deepEqual(
    compareTrees({
      vendored: new Map([
        ['src/lib.rs', buf(ORIGINAL)],
        ['src/extra.rs', buf('z')]
      ]),
      patched,
      targets: ['src/lib.rs', 'src/gone.rs']
    }),
    [
      'src/lib.rs: differs from the patched crate',
      'src/extra.rs: in the vendored tree, not in the patched crate',
      'src/gone.rs: the patch changes it, the vendored tree lacks it'
    ]
  )
})

test('a vendored tree that is the registry crate plus its patch passes', async () => {
  const { base, root, cargoHome } = fixture()
  try {
    const result = await checkVendoredCrate(root, SPEC, { cargoHome })
    assert.deepEqual(result, { name: 'fake-gpui', version: '0.1.0', problems: [] })
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

test('a tree changed without its patch fails by file (the #2704 drift)', async () => {
  const { base, root, cargoHome } = fixture({ vendoredLib: `${PATCHED}fn disabled() {}\n` })
  try {
    const { problems } = await checkVendoredCrate(root, SPEC, { cargoHome })
    assert.deepEqual(problems, ['src/lib.rs: differs from the patched crate'])
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

test('a patch that no longer applies says so', async () => {
  const { base, root, cargoHome } = fixture({ patch: PATCH.replace(' fn c() {}', ' fn q() {}') })
  try {
    const { problems } = await checkVendoredCrate(root, SPEC, { cargoHome })
    assert.equal(problems.length, 1)
    assert.match(problems[0], /^patches\/fake-gpui\.patch does not apply: /)
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

test('the crate comes from cargo’s downloaded .crate when it is not unpacked', async () => {
  const { base, root, cargoHome } = fixture({ crateIn: 'cache' })
  try {
    const { problems } = await checkVendoredCrate(root, SPEC, { cargoHome })
    assert.deepEqual(problems, [])
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

test('with no cargo registry, the crate is downloaded from crates.io', async () => {
  const { base, root, cargoHome, tarball } = fixture({ crateIn: 'none' })
  const asked = []
  const fetchImpl = async (url) => {
    asked.push(url)
    const bytes = readFileSync(tarball)
    return { ok: true, status: 200, arrayBuffer: async () => bytes }
  }
  try {
    const { problems } = await checkVendoredCrate(root, SPEC, { cargoHome, fetchImpl })
    assert.deepEqual(problems, [])
    assert.deepEqual(asked, ['https://static.crates.io/crates/fake-gpui/fake-gpui-0.1.0.crate'])
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})
