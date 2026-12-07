import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { isAbsolute, join } from 'node:path'
import { test } from 'node:test'

import {
  DOWNLOAD_TIMEOUT_MS,
  VENDORED_CRATES,
  checkVendoredCrate,
  compareTrees,
  lfBytes,
  sameContent,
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

test('the repo checks every vendored GPUI crate and global-hotkey, each beside its patch', () => {
  assert.deepEqual(
    VENDORED_CRATES.map((spec) => [spec.name, spec.tree, spec.patch]),
    [
      ['gpui-pre', 'patches/gpui-pre', 'patches/gpui-pre.patch'],
      ['gpui-pre-apple', 'patches/gpui-pre-apple', 'patches/gpui-pre-apple.patch'],
      ['gpui-pre-linux', 'patches/gpui-pre-linux', 'patches/gpui-pre-linux.patch'],
      ['global-hotkey', 'patches/global-hotkey', 'patches/global-hotkey.patch']
    ]
  )
  assert.deepEqual(VENDORED_CRATES.find((spec) => spec.name === 'gpui-pre-linux').copies, [
    {
      crate: 'gpui-pre-wgpu',
      from: 'src/cosmic_text_system.rs',
      to: 'src/linux/cosmic_text_system.rs'
    }
  ])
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

/** fixture() plus a sibling crate, fake-wgpu 0.1.0, whose src/text.rs the tree copies to src/copy.rs. */
function fixtureWithCopy({ vendoredCopy }) {
  const COPY_PATCH = [
    '--- a/src/copy.rs',
    '+++ b/src/copy.rs',
    '@@ -1,2 +1,2 @@',
    ' fn shape() {}',
    '-fn draw() {}',
    '+fn draw() { weight(); }',
    ''
  ].join('\n')
  const made = fixture({ patch: `${PATCH}${COPY_PATCH}` })
  const sibling = join(made.cargoHome, 'registry/src/index.example/fake-wgpu-0.1.0')
  write(join(sibling, 'Cargo.toml'), CARGO.replace('fake-gpui', 'fake-wgpu'))
  write(join(sibling, 'src/text.rs'), 'fn shape() {}\nfn draw() {}\n')
  if (vendoredCopy !== undefined)
    write(join(made.root, 'patches/fake-gpui/src/copy.rs'), vendoredCopy)
  return made
}

const COPY_SPEC = {
  ...SPEC,
  copies: [{ crate: 'fake-wgpu', from: 'src/text.rs', to: 'src/copy.rs' }]
}

test('a file copied from a sibling crate is checked against that crate plus the patch', async () => {
  const good = fixtureWithCopy({ vendoredCopy: 'fn shape() {}\nfn draw() { weight(); }\n' })
  const drifted = fixtureWithCopy({ vendoredCopy: 'fn shape() {}\nfn draw() { bold(); }\n' })
  const missing = fixtureWithCopy({})
  try {
    assert.deepEqual((await checkVendoredCrate(good.root, COPY_SPEC, good)).problems, [])
    assert.deepEqual((await checkVendoredCrate(drifted.root, COPY_SPEC, drifted)).problems, [
      'src/copy.rs: differs from the patched crate'
    ])
    assert.deepEqual((await checkVendoredCrate(missing.root, COPY_SPEC, missing)).problems, [
      'src/copy.rs: the patch changes it, the vendored tree lacks it'
    ])
    const wrongFile = { ...COPY_SPEC, copies: [{ ...COPY_SPEC.copies[0], from: 'src/gone.rs' }] }
    assert.deepEqual((await checkVendoredCrate(good.root, wrongFile, good)).problems, [
      'src/copy.rs: fake-wgpu 0.1.0 has no src/gone.rs to copy'
    ])
  } finally {
    for (const { base } of [good, drifted, missing]) rmSync(base, { recursive: true, force: true })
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

/** Records each tar run and runs it, so a test can read the argv tar was given. */
function recordingExec(calls) {
  return (command, args, options) => {
    calls.push({ command, args, cwd: options?.cwd })
    return execFileSync(command, args, options)
  }
}

/** No absolute path or drive letter in tar's argv, and it runs in the scratch folder. */
function assertTarGetsNoAbsolutePath(calls) {
  assert.equal(calls.length, 1)
  const [{ command, args, cwd }] = calls
  assert.equal(command, 'tar')
  assert.deepEqual(args, ['-xzf', 'fake-gpui-0.1.0.crate'])
  for (const arg of args) {
    assert.ok(!isAbsolute(arg) && !/^[A-Za-z]:/.test(arg), `tar argument ${arg} is a bare name`)
  }
  assert.ok(cwd && isAbsolute(cwd))
}

test('the crate comes from cargo’s downloaded .crate when it is not unpacked', async () => {
  const { base, root, cargoHome } = fixture({ crateIn: 'cache' })
  const calls = []
  try {
    const { problems } = await checkVendoredCrate(root, SPEC, {
      cargoHome,
      execFileImpl: recordingExec(calls)
    })
    assert.deepEqual(problems, [])
    // Windows: Git's GNU tar reads `C:` as a remote host, so tar never sees an absolute path.
    assertTarGetsNoAbsolutePath(calls)
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

test('with no cargo registry, the crate is downloaded from crates.io, with a timeout', async () => {
  const { base, root, cargoHome, tarball } = fixture({ crateIn: 'none' })
  const asked = []
  const calls = []
  const fetchImpl = async (url, init) => {
    asked.push({ url, signal: init?.signal })
    const bytes = readFileSync(tarball)
    return { ok: true, status: 200, arrayBuffer: async () => bytes }
  }
  try {
    const { problems } = await checkVendoredCrate(root, SPEC, {
      cargoHome,
      fetchImpl,
      execFileImpl: recordingExec(calls)
    })
    assert.deepEqual(problems, [])
    assert.deepEqual(
      asked.map((call) => call.url),
      ['https://static.crates.io/crates/fake-gpui/fake-gpui-0.1.0.crate']
    )
    assert.ok(asked[0].signal instanceof AbortSignal, 'the download can time out')
    assert.equal(DOWNLOAD_TIMEOUT_MS, 60_000)
    assertTarGetsNoAbsolutePath(calls)
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

/** Runs `body` with git configured as GitHub's Windows image is: `core.autocrlf=true`. */
async function withAutocrlf(body) {
  const saved = {}
  const set = {
    GIT_CONFIG_COUNT: '1',
    GIT_CONFIG_KEY_0: 'core.autocrlf',
    GIT_CONFIG_VALUE_0: 'true'
  }
  for (const [key, value] of Object.entries(set)) {
    saved[key] = process.env[key]
    process.env[key] = value
  }
  try {
    return await body()
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key]
      else process.env[key] = value
    }
  }
}

test('text compares with CRLF read as LF; binary and real changes still differ', () => {
  const crlf = Buffer.from(PATCHED.replace(/\n/g, '\r\n'))
  assert.ok(sameContent(Buffer.from(PATCHED), crlf))
  assert.equal(lfBytes(crlf).toString(), PATCHED)
  // A binary file (a NUL byte) is compared byte for byte.
  const binary = Buffer.from([0x00, 0x0d, 0x0a, 0x01])
  assert.ok(!sameContent(binary, Buffer.from([0x00, 0x0a, 0x01])))
  // A real change is still one under CRLF.
  assert.ok(!sameContent(Buffer.from(ORIGINAL), crlf))
  assert.deepEqual(
    compareTrees({
      vendored: new Map([['src/lib.rs', crlf]]),
      patched: new Map([['src/lib.rs', Buffer.from(PATCHED)]])
    }),
    []
  )
})

test('with git’s core.autocrlf=true (the Windows runner) the check still passes', async () => {
  const { base, root, cargoHome } = fixture()
  try {
    const { problems } = await withAutocrlf(() => checkVendoredCrate(root, SPEC, { cargoHome }))
    assert.deepEqual(problems, [])
  } finally {
    rmSync(base, { recursive: true, force: true })
  }
})

test('a vendored tree checked out with CRLF matches, and its drift is still named', async () => {
  const crlf = (text) => text.replace(/\n/g, '\r\n')
  const same = fixture({ vendoredLib: crlf(PATCHED) })
  const drifted = fixture({ vendoredLib: crlf(`${PATCHED}fn disabled() {}\n`) })
  try {
    await withAutocrlf(async () => {
      const ok = await checkVendoredCrate(same.root, SPEC, { cargoHome: same.cargoHome })
      assert.deepEqual(ok.problems, [])
      const bad = await checkVendoredCrate(drifted.root, SPEC, { cargoHome: drifted.cargoHome })
      assert.deepEqual(bad.problems, ['src/lib.rs: differs from the patched crate'])
    })
  } finally {
    rmSync(same.base, { recursive: true, force: true })
    rmSync(drifted.base, { recursive: true, force: true })
  }
})
