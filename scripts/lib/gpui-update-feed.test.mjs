import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  archSuffixFromLipo,
  buildMacUpdate,
  buildWindowsUpdate,
  fileDigest,
  isPlainVersion,
  macUpdateFileName,
  sha512Base64,
  macosKernelVersion,
  updateInfoYaml,
  updateInfoYamlFromDigests,
  windowsUpdateFileName
} from './gpui-update-feed.mjs'
import { formatLatestYml } from './gpui-windows-bundle.mjs'

const FIXTURES = new URL('../../protocol-fixtures/gpui-update-feed/', import.meta.url)
const fixture = (name) => readFileSync(new URL(name, FIXTURES), 'utf8')
const RELEASE_DATE = '2026-11-29T12:00:00.000Z'
const scratch = () => mkdtempSync(join(tmpdir(), 'videorc-gpui-feed-test-'))

/** The smallest file `isWindowsPe` accepts: a DOS header, e_lfanew at 0x40, then `PE\0\0`. */
function fakePe(extra = 'installer') {
  const head = Buffer.alloc(0x44)
  head.write('MZ', 0)
  head.writeUInt32LE(0x40, 0x3c)
  head.write('PE\0\0', 0x40, 'latin1')
  return Buffer.concat([head, Buffer.from(extra)])
}

test('the generator writes the checked-in goldens the Rust updater parses (feed.rs)', () => {
  // crates/videorc-updater/src/feed.rs `reads_what_the_release_generator_writes`
  // include_str!s these same two files and parses them with the app's reader.
  assert.equal(
    updateInfoYaml({
      version: '9.9.9',
      files: [{ name: 'Videorc-9.9.9-mac-arm64.zip', bytes: Buffer.from('gpui golden zip') }],
      releaseDate: RELEASE_DATE,
      minimumMacos: '13.0'
    }),
    fixture('latest-mac.yml')
  )
  assert.equal(
    updateInfoYaml({
      version: '9.9.9',
      files: [{ name: 'Videorc-9.9.9-win-x64.exe', bytes: Buffer.from('gpui golden installer') }],
      releaseDate: RELEASE_DATE
    }),
    fixture('latest.yml')
  )
  const rust = readFileSync(
    new URL('../../crates/videorc-updater/src/feed.rs', import.meta.url),
    'utf8'
  )
  for (const name of ['latest-mac.yml', 'latest.yml']) {
    assert.ok(rust.includes(`protocol-fixtures/gpui-update-feed/${name}`), name)
  }
})

test('the oldest macOS is written as its kernel, which is what the updaters compare', () => {
  for (const [macos, kernel] of [
    ['12.0', '21.0.0'],
    ['13.0', '22.0.0'],
    ['15', '24.0.0'],
    ['26.0', '25.0.0']
  ]) {
    assert.equal(macosKernelVersion(macos), kernel, macos)
  }
  for (const bad of ['', '10.15', '13.1', '15.6.1', '19.0', 'macOS 13', undefined]) {
    assert.throws(() => macosKernelVersion(bad), /not a whole macOS version/, String(bad))
  }
})

test('the version is a plain x.y.z: no tag and no metadata carries the hand-over (I7)', () => {
  for (const good of ['0.39.0', '1.2.3', '10.20.30']) assert.equal(isPlainVersion(good), true, good)
  for (const bad of ['1.2', '1.2.3-beta.1', '1.2.3+build.5', 'v1.2.3', '1.2.3.4', '', null]) {
    assert.equal(isPlainVersion(bad), false, String(bad))
    assert.throws(() => windowsUpdateFileName(bad), /plain x\.y\.z/)
    assert.throws(() => macUpdateFileName(bad, 'arm64'), /plain x\.y\.z/)
  }
})

test('the file names are the ones the web route serves and the updater asks for', () => {
  assert.equal(macUpdateFileName('0.39.0', 'arm64'), 'Videorc-0.39.0-mac-arm64.zip')
  assert.equal(macUpdateFileName('0.39.0', 'universal'), 'Videorc-0.39.0-mac-universal.zip')
  assert.equal(windowsUpdateFileName('0.39.0'), 'Videorc-0.39.0-win-x64.exe')
  assert.throws(() => macUpdateFileName('0.39.0', 'ppc'), /unknown architecture/)
  // The web route's classifier (videorc-web lib/updates-route.ts).
  assert.match(
    macUpdateFileName('0.39.0', 'arm64'),
    /^Videorc-[A-Za-z0-9][A-Za-z0-9.+-]*-mac-(?:arm64|x64|universal)\.zip$/
  )
  assert.match(windowsUpdateFileName('0.39.0'), /^Videorc-\d+\.\d+\.\d+-win-x64\.exe$/)
})

test('lipo’s architectures become the name’s suffix', () => {
  assert.equal(archSuffixFromLipo('arm64\n'), 'arm64')
  assert.equal(archSuffixFromLipo('x86_64'), 'x64')
  assert.equal(archSuffixFromLipo('x86_64 arm64'), 'universal')
  assert.throws(() => archSuffixFromLipo('arm64e'), /unsupported/)
  assert.throws(() => archSuffixFromLipo(''), /unsupported/)
})

test('a feed that would be refused is not written', () => {
  const good = { name: 'a.zip', size: 10, sha512: sha512Base64(Buffer.from('x')) }
  const make = (overrides = {}, release = {}) =>
    updateInfoYamlFromDigests({
      version: '1.0.0',
      files: [{ ...good, ...overrides }],
      releaseDate: RELEASE_DATE,
      ...release
    })
  assert.match(make(), /^version: 1\.0\.0\n/)
  assert.throws(() => make({ size: 0 }), /positive integer/)
  assert.throws(() => make({ size: 1.5 }), /positive integer/)
  assert.throws(() => make({ sha512: 'abcd' }), /not a base64 SHA-512/)
  assert.throws(() => make({}, { path: 'b.zip' }), /not one of the files/)
  assert.throws(() => make({}, { files: [] }), /at least one file/)
})

test('a streamed digest is the digest of the bytes, across many chunks', async () => {
  const dir = scratch()
  try {
    const bytes = Buffer.alloc(300_000, 7)
    bytes[12_345] = 9
    const file = join(dir, 'big.bin')
    writeFileSync(file, bytes)
    assert.deepEqual(await fileDigest(file), { size: bytes.length, sha512: sha512Base64(bytes) })
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the Windows generator copies the installer in under its feed name and writes latest.yml', async () => {
  const dir = scratch()
  try {
    const bytes = fakePe('the signed installer')
    const installer = join(dir, 'in', 'Videorc-0.40.0-win-x64.exe')
    mkdirSync(join(dir, 'in'))
    writeFileSync(installer, bytes)
    const result = await buildWindowsUpdate({
      installer,
      out: join(dir, 'out'),
      releaseDate: RELEASE_DATE
    })
    assert.equal(result.version, '0.40.0')
    assert.deepEqual(readFileSync(result.installer), bytes)
    assert.equal(
      readFileSync(result.feed, 'utf8'),
      updateInfoYaml({
        version: '0.40.0',
        files: [{ name: 'Videorc-0.40.0-win-x64.exe', bytes }],
        releaseDate: RELEASE_DATE
      })
    )
    // The package script's own formatter writes the same file (no second format).
    assert.equal(
      readFileSync(result.feed, 'utf8'),
      formatLatestYml({
        version: '0.40.0',
        filename: 'Videorc-0.40.0-win-x64.exe',
        sha512: sha512Base64(bytes),
        size: bytes.length,
        releaseDate: RELEASE_DATE
      })
    )
    // A release's bytes are never overwritten.
    await assert.rejects(
      buildWindowsUpdate({ installer, out: join(dir, 'out'), releaseDate: RELEASE_DATE }),
      /never overwritten/
    )
    await buildWindowsUpdate({
      installer,
      out: join(dir, 'out'),
      releaseDate: RELEASE_DATE,
      force: true
    })
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the Windows generator refuses what is not a release installer', async () => {
  const dir = scratch()
  try {
    const write = (name, bytes) => {
      const file = join(dir, name)
      writeFileSync(file, bytes)
      return file
    }
    const out = join(dir, 'out')
    await assert.rejects(
      buildWindowsUpdate({
        installer: write('Videorc-1.0.0-win-x64.exe', Buffer.from('not a PE')),
        out
      }),
      /no PE header/
    )
    await assert.rejects(
      buildWindowsUpdate({ installer: write('setup.exe', fakePe()), out }),
      /not named Videorc-<x\.y\.z>-win-x64\.exe/
    )
    await assert.rejects(
      buildWindowsUpdate({
        installer: write('Videorc-1.0.0-win-x64.exe', fakePe()),
        out,
        version: '1.0.1'
      }),
      /not the installer's own version/
    )
    await assert.rejects(
      buildWindowsUpdate({
        installer: write('setup.exe', fakePe()),
        out,
        version: '1.0.0-alpha.1'
      }),
      /plain x\.y\.z/
    )
    await assert.rejects(
      buildWindowsUpdate({ installer: join(dir, 'missing.exe'), out }),
      /does not exist/
    )
    assert.equal(existsSync(join(out, 'latest.yml')), false)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

const onMac = { skip: process.platform !== 'darwin' && 'macOS only (ditto, plutil, lipo)' }

/** A minimal app whose executable is a symlink to node (a real Mach-O, so lipo can read it). */
function fakeApp(dir, version) {
  const app = join(dir, 'Videorc.app')
  mkdirSync(join(app, 'Contents', 'MacOS'), { recursive: true })
  writeFileSync(
    join(app, 'Contents', 'Info.plist'),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Videorc</string>
<key>CFBundleIdentifier</key><string>dev.example.videorc</string>
<key>CFBundleShortVersionString</key><string>${version}</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>CFBundleVersion</key><string>${version}</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
`
  )
  symlinkSync(process.execPath, join(app, 'Contents', 'MacOS', 'Videorc'))
  return app
}

test(
  'the macOS generator zips the app and writes latest-mac.yml that checks the zip',
  onMac,
  async () => {
    const dir = scratch()
    try {
      const app = fakeApp(dir, '0.40.0')
      const archs = execFileSync('lipo', ['-archs', process.execPath], { encoding: 'utf8' })
      const suffix = archSuffixFromLipo(archs)
      const result = await buildMacUpdate({ app, out: join(dir, 'out'), releaseDate: RELEASE_DATE })
      assert.equal(result.version, '0.40.0')
      assert.equal(result.zip, join(dir, 'out', `Videorc-0.40.0-mac-${suffix}.zip`))
      const zipBytes = readFileSync(result.zip)
      assert.equal(
        readFileSync(result.feed, 'utf8'),
        updateInfoYaml({
          version: '0.40.0',
          files: [{ name: `Videorc-0.40.0-mac-${suffix}.zip`, bytes: zipBytes }],
          releaseDate: RELEASE_DATE,
          minimumMacos: '12.0'
        })
      )
      // The archive is what Squirrel unpacks: the app, under its own name, at the top.
      const listing = execFileSync('unzip', ['-Z1', result.zip], { encoding: 'utf8' })
      assert.match(listing, /^Videorc\.app\/Contents\/Info\.plist$/m)
      await assert.rejects(buildMacUpdate({ app, out: join(dir, 'out') }), /never overwritten/)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
)

test(
  'the macOS generator refuses a version that is not the app’s, or not plain',
  onMac,
  async () => {
    const dir = scratch()
    try {
      const out = join(dir, 'out')
      await assert.rejects(
        buildMacUpdate({ app: fakeApp(dir, '0.40.0'), out, version: '0.41.0' }),
        /not the app's own version/
      )
      rmSync(join(dir, 'Videorc.app'), { recursive: true })
      await assert.rejects(
        buildMacUpdate({ app: fakeApp(dir, '0.40.0-beta.1'), out }),
        /plain x\.y\.z/
      )
      await assert.rejects(buildMacUpdate({ app: join(dir, 'nope.app'), out }), /not an app bundle/)
      assert.equal(existsSync(out), false)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
)

test('the CLI makes the same files and says how to use it when asked wrong', async () => {
  const dir = scratch()
  try {
    const cli = fileURLToPath(new URL('../make-gpui-update-feed.mjs', import.meta.url))
    const installer = join(dir, 'Videorc-0.41.0-win-x64.exe')
    writeFileSync(installer, fakePe('cli'))
    const out = join(dir, 'out')
    const ok = spawnSync(
      process.execPath,
      [cli, '--installer', installer, '--out', out, '--release-date', RELEASE_DATE],
      { encoding: 'utf8' }
    )
    assert.equal(ok.status, 0, ok.stderr)
    assert.match(readFileSync(join(out, 'latest.yml'), 'utf8'), /^version: 0\.41\.0\n/)
    assert.match(
      readFileSync(join(out, 'latest.yml'), 'utf8'),
      /releaseDate: '2026-11-29T12:00:00.000Z'/
    )
    const wrong = spawnSync(process.execPath, [cli, '--out', out], { encoding: 'utf8' })
    assert.equal(wrong.status, 2)
    assert.match(wrong.stderr, /usage: pnpm feed:gpui/)
    const both = spawnSync(
      process.execPath,
      [cli, '--app', 'a', '--installer', 'b', '--out', out],
      {
        encoding: 'utf8'
      }
    )
    assert.equal(both.status, 2)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
