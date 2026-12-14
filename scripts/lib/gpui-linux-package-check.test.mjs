import assert from 'node:assert/strict'
import test from 'node:test'

import {
  GLIBC_FLOOR,
  REQUIRED_FILES,
  appImageFileProblems,
  appRunProblems,
  desktopEntryKeys,
  elfFacts,
  elfProblems,
  extractRefusal,
  glibcProblems,
  glibcVersions,
  layoutProblems,
  linuxReleaseProblems,
  packageDesktopEntryProblems,
  packageVersionFromDesktopEntry
} from './gpui-linux-package-check.mjs'
import { APPIMAGE_TOOLSET, appRunScript, desktopEntryText } from './gpui-linux-package.mjs'
import { RELEASE_BUNDLED_OAUTH_ENV } from './release-bundled-oauth.mjs'

const WHOLE = [
  ...REQUIRED_FILES,
  'resources/background-assets/bundled/focus.webp',
  'resources/buddy-assets/bundled/orc.png',
  'resources/sounds/starter/applause.ogg'
]

test('a whole package has no layout problems', () => {
  assert.deepEqual(layoutProblems(WHOLE), [])
})

test('a package without the backend, FFmpeg or the backgrounds is refused', () => {
  const problems = layoutProblems(
    WHOLE.filter(
      (file) =>
        file !== 'videorc-backend' &&
        file !== 'resources/ffmpeg/bin/ffprobe' &&
        !file.startsWith('resources/background-assets/')
    )
  )
  assert.ok(problems.includes('missing videorc-backend'))
  assert.ok(problems.includes('missing resources/ffmpeg/bin/ffprobe'))
  assert.ok(problems.some((problem) => problem.includes('background-assets')))
  // A nested webp is not a bundled background (electron-builder's `*.webp`).
  assert.ok(
    layoutProblems([
      ...WHOLE.filter((file) => !file.startsWith('resources/background-assets/')),
      'resources/background-assets/bundled'
    ]).some((problem) => problem.includes('background-assets'))
  )
})

test('only x86-64 ELF programs that can run pass', () => {
  const header = (machine, klass = 2, endian = 1) => {
    const bytes = Buffer.alloc(20)
    Buffer.from([0x7f, 0x45, 0x4c, 0x46, klass, endian]).copy(bytes)
    bytes.writeUInt16LE(machine, 18)
    return bytes
  }
  assert.deepEqual(elfProblems('Videorc', elfFacts(header(0x3e)), 0o755), [])
  assert.match(elfProblems('Videorc', elfFacts(header(0xb7)), 0o755)[0], /not x86-64/)
  assert.match(elfProblems('Videorc', elfFacts(header(0x3e, 1)), 0o755)[0], /not x86-64/)
  assert.match(elfProblems('Videorc', elfFacts(header(0x3e)), 0o644)[0], /not executable/)
  assert.match(
    elfProblems('Videorc', elfFacts(Buffer.from([0xcf, 0xfa, 0xed, 0xfe])), 0o755)[0],
    /not an ELF/
  )
})

test("glibc newer than Ubuntu 24.04's is refused", () => {
  assert.equal(GLIBC_FLOOR, '2.39')
  const versions = glibcVersions(
    Buffer.from('\0GLIBC_2.2.5\0GLIBC_2.34\0GLIBC_2.39\0GLIBC_PRIVATE\0GLIBC_2.17\0', 'latin1')
  )
  assert.deepEqual(versions, [
    [2, 2, 5],
    [2, 17, 0],
    [2, 34, 0],
    [2, 39, 0]
  ])
  assert.deepEqual(glibcProblems('Videorc', versions), [])
  const arch = glibcVersions(Buffer.from('GLIBC_2.39\0GLIBC_2.44\0', 'latin1'))
  assert.match(glibcProblems('Videorc', arch)[0], /needs GLIBC_2\.44, newer than 2\.39/)
  assert.deepEqual(glibcProblems('Videorc', arch, '2.44'), [])
  assert.deepEqual(glibcProblems('static', []), [])
  assert.throws(() => glibcProblems('Videorc', arch, '2'))
})

test("the package's own desktop entry passes", () => {
  const text = desktopEntryText({ version: '0.42.0' })
  assert.deepEqual(packageDesktopEntryProblems(text, { version: '0.42.0' }), [])
  assert.equal(packageVersionFromDesktopEntry(text), '0.42.0')
  assert.equal(desktopEntryKeys(text).MimeType, 'x-scheme-handler/videorc;')
})

test('a desktop entry that drops links, the scheme or the version is refused', () => {
  const text = desktopEntryText({ version: '0.42.0' })
  const problems = (edited, version = '0.42.0') =>
    packageDesktopEntryProblems(edited, { version }).join('\n')
  assert.match(problems(text.replace(' %U', '')), /does not pass links/)
  assert.match(problems(text.replace('x-scheme-handler/videorc;', 'text/plain;')), /videorc/)
  assert.match(problems(text, '0.43.0'), /X-AppImage-Version=0\.42\.0, expected 0\.43\.0/)
  assert.match(problems(text.replace('Exec=AppRun', 'Exec=AppRun --no-sandbox')), /no-sandbox/)
  assert.match(problems(text.replace('Exec=AppRun', 'Exec=other')), /does not run Videorc/)
  assert.deepEqual(
    packageDesktopEntryProblems(text.replace('Exec=AppRun', 'Exec=Videorc'), { version: '0.42.0' }),
    []
  )
  assert.match(problems(`${text}X-Videorc-Managed=true\n`), /X-Videorc-Managed/)
  assert.match(packageDesktopEntryProblems(undefined, {})[0], /no videorc.desktop/)
})

test('AppRun must exec the app', () => {
  assert.deepEqual(appRunProblems(appRunScript()), [])
  assert.match(appRunProblems('#!/bin/sh\nexec "$HERE/other" "$@"\n')[0], /does not run Videorc/)
  assert.match(appRunProblems(undefined)[0], /no AppRun/)
})

test("the AppImage file: Electron's name, runtime, squashfs and sidecar", () => {
  const good = {
    fileName: 'Videorc-0.42.0-linux-x64.AppImage',
    version: '0.42.0',
    mode: 0o755,
    runtimeSha256: APPIMAGE_TOOLSET.runtimeSha256,
    magicAfterRuntime: 'hsqs',
    sha256: 'ab'.repeat(32),
    sidecarText: `${'ab'.repeat(32)}  Videorc-0.42.0-linux-x64.AppImage\n`
  }
  assert.deepEqual(appImageFileProblems(good), [])
  const problems = (change) => appImageFileProblems({ ...good, ...change }).join('\n')
  assert.match(
    problems({ fileName: 'Videorc-0.42.0-linux-x86_64.AppImage' }),
    /expected Videorc-0\.42\.0-linux-x64/
  )
  assert.match(problems({ runtimeSha256: '00'.repeat(32) }), /type2-runtime/)
  assert.match(problems({ magicAfterRuntime: '\0\0\0\0' }), /no squashfs/)
  assert.match(problems({ sidecarText: null }), /no .*\.sha256/)
  assert.match(problems({ sidecarText: `${'cd'.repeat(32)}  x\n` }), /does not match/)
  assert.match(problems({ mode: 0o644 }), /not executable/)
})

test('an AppImage is extracted (its runtime run) only on the pinned runtime', () => {
  const pinned = { runtimeSha256: APPIMAGE_TOOLSET.runtimeSha256, magicAfterRuntime: 'hsqs' }
  assert.equal(extractRefusal(pinned), null)
  assert.match(
    extractRefusal({ ...pinned, runtimeSha256: '00'.repeat(32) }),
    /not extracted: .* not electron-builder's pinned type2-runtime/
  )
  assert.match(extractRefusal({ ...pinned, magicAfterRuntime: 'ELF\0' }), /no squashfs/)
})

test('a Linux package requires videorc-mcp, ffmpeg and ffprobe', () => {
  for (const requiredBinary of [
    'videorc-mcp',
    'resources/ffmpeg/bin/ffmpeg',
    'resources/ffmpeg/bin/ffprobe'
  ]) {
    const problems = layoutProblems(WHOLE.filter((file) => file !== requiredBinary))
    assert.ok(problems.includes(`missing ${requiredBinary}`), requiredBinary)
  }
})

test('--release on Linux checks compiled-in bundled OAuth credentials and refuses --allow-newer-glibc', () => {
  const env = Object.fromEntries(
    RELEASE_BUNDLED_OAUTH_ENV.map((name) => [name, `${name.toLowerCase()}-secret-token`])
  )
  const backendWithAll = Buffer.from(Object.values(env).join('\0'), 'utf8')
  const ok = linuxReleaseProblems({
    allowNewerGlibc: false,
    backendBinary: backendWithAll,
    env
  })
  assert.deepEqual(ok.problems, [])
  assert.equal(ok.bundledOauth.VIDEORC_BUNDLED_TWITCH_CLIENT_ID.compiledIn, true)
  assert.doesNotMatch(JSON.stringify(ok), /secret-token/)

  const withWaiver = linuxReleaseProblems({
    allowNewerGlibc: true,
    backendBinary: backendWithAll,
    env
  })
  assert.equal(withWaiver.problems.length, 1)
  assert.match(withWaiver.problems[0], /--allow-newer-glibc is refused with --release/)

  const missingCredential = linuxReleaseProblems({
    allowNewerGlibc: false,
    backendBinary: Buffer.from('empty-backend'),
    env
  })
  assert.equal(missingCredential.problems.length, RELEASE_BUNDLED_OAUTH_ENV.length)
  assert.doesNotMatch(JSON.stringify(missingCredential), /secret-token/)
})
