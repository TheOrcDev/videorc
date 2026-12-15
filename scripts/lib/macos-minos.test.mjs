import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

import {
  MACOS_MINIMUM_SYSTEM_VERSION,
  compareMacosVersions,
  findMachOFiles,
  isMachOHeader,
  minosFromOtool,
  minosProblems,
  owningInfoPlist,
  parseMacosVersion,
  scanBundleMinos
} from './macos-minos.mjs'
import { MINIMUM_SYSTEM_VERSION } from './gpui-macos-bundle.mjs'
import { symlinkSkipReason } from './test-symlink-support.mjs'

const buildVersion = (minos, platform = '1') => `Load command 9
      cmd LC_BUILD_VERSION
  cmdsize 32
 platform ${platform}
    minos ${minos}
      sdk 26.5
   ntools 1
     tool 3
  version 1230.1
Load command 10
      cmd LC_SOURCE_VERSION
  cmdsize 16
  version 0.0
`

const THIN_26 = `/x/ffmpeg:\nLoad command 0\n      cmd LC_SEGMENT_64\n  cmdsize 72\n  segname __PAGEZERO\n${buildVersion('26.0')}`

test('the deployment target is the GPUI bundle floor, and is not 26', () => {
  assert.equal(MINIMUM_SYSTEM_VERSION, MACOS_MINIMUM_SYSTEM_VERSION)
  assert.equal(MACOS_MINIMUM_SYSTEM_VERSION, '12.0')
})

test('versions parse and compare numerically', () => {
  assert.deepEqual(parseMacosVersion('12'), [12, 0, 0])
  assert.deepEqual(parseMacosVersion('13.0.1'), [13, 0, 1])
  assert.equal(parseMacosVersion('n/a'), null)
  assert.equal(parseMacosVersion(undefined), null)
  assert.ok(compareMacosVersions('26.0', '12.0') > 0)
  assert.ok(compareMacosVersions('12.0', '12') === 0)
  assert.ok(compareMacosVersions('10.15', '12.0') < 0)
  // Numeric, not string, order: 9.0 is older than 12.0.
  assert.ok(compareMacosVersions('9.0', '12.0') < 0)
  assert.ok(compareMacosVersions('12.10', '12.9') > 0)
  assert.throws(() => compareMacosVersions('x', '12.0'), /not a macOS version/)
})

test('a thin binary reads its LC_BUILD_VERSION minos', () => {
  assert.deepEqual(minosFromOtool(THIN_26), [{ slice: 'thin', platform: 'MACOS', minos: '26.0' }])
})

test('a fat binary reads one minos per architecture', () => {
  const text = `/x/lipo (architecture x86_64):\n${buildVersion('11.0')}/x/lipo (architecture arm64):\n${buildVersion('12.0')}`
  assert.deepEqual(minosFromOtool(text), [
    { slice: 'x86_64', platform: 'MACOS', minos: '11.0' },
    { slice: 'arm64', platform: 'MACOS', minos: '12.0' }
  ])
})

test('an archive reads one minos per member', () => {
  const text = `Archive : /x/libcrypto.a\n/x/libcrypto.a(aes.o):\n${buildVersion('26.0')}/x/libcrypto.a(sha.o):\n${buildVersion('12.0')}`
  assert.deepEqual(
    minosFromOtool(text).map((slice) => [slice.slice, slice.minos]),
    [
      ['aes.o', '26.0'],
      ['sha.o', '12.0']
    ]
  )
})

test('the older LC_VERSION_MIN_MACOSX counts as the minimum', () => {
  const text = `/x/old:\nLoad command 8\n      cmd LC_VERSION_MIN_MACOSX\n  cmdsize 16\n  version 10.13\n      sdk 10.14\n`
  assert.deepEqual(minosFromOtool(text), [{ slice: 'thin', platform: 'MACOS', minos: '10.13' }])
})

test('a slice with no version load command has no minos', () => {
  const text = `/x/bare:\nLoad command 0\n      cmd LC_SEGMENT_64\n  cmdsize 72\n`
  assert.deepEqual(minosFromOtool(text), [{ slice: 'thin', platform: null, minos: null }])
})

test('an object newer than its floor is a problem; equal or older is not', () => {
  const slices = (minos) => [{ slice: 'thin', platform: 'MACOS', minos }]
  assert.deepEqual(
    minosProblems([
      { label: 'ffmpeg', floor: '12.0', slices: slices('12.0') },
      { label: 'Videorc', floor: '12.0', slices: slices('11.0') }
    ]),
    []
  )
  const [problem, ...rest] = minosProblems([
    { label: 'Contents/Resources/ffmpeg/bin/ffmpeg', floor: '12.0', slices: slices('26.0') }
  ])
  assert.deepEqual(rest, [])
  assert.match(problem, /ffmpeg: needs macOS 26\.0, newer than its floor 12\.0/)
  assert.match(problem, /MACOSX_DEPLOYMENT_TARGET=12\.0/)
})

test('a fat binary fails on its one newer slice, named by architecture', () => {
  const problems = minosProblems([
    {
      label: 'Videorc',
      floor: '12.0',
      slices: [
        { slice: 'x86_64', platform: 'MACOS', minos: '12.0' },
        { slice: 'arm64', platform: 'MACOS', minos: '13.0' }
      ]
    }
  ])
  assert.equal(problems.length, 1)
  assert.match(problems[0], /^Videorc \(arm64\): needs macOS 13\.0/)
})

test('unknowns fail closed', () => {
  const problems = minosProblems([
    { label: 'a', floor: null, slices: [{ slice: 'thin', platform: 'MACOS', minos: '12.0' }] },
    { label: 'b', floor: '12.0', slices: [] },
    { label: 'c', floor: '12.0', slices: [{ slice: 'thin', platform: null, minos: null }] },
    { label: 'd', floor: '12.0', slices: [{ slice: 'thin', platform: 'MACOS', minos: null }] },
    { label: 'e', floor: '12.0', slices: [{ slice: 'thin', platform: '2', minos: '12.0' }] }
  ])
  assert.equal(problems.length, 5)
  assert.match(problems[0], /^a: .*no LSMinimumSystemVersion/)
  assert.match(problems[1], /^b: otool read no Mach-O slices/)
  assert.match(problems[2], /^c: built for platform unknown/)
  assert.match(problems[3], /^d: states no minimum macOS/)
  assert.match(problems[4], /^e: built for platform 2, not macOS/)
})

test('Mach-O headers are told from other files, and Java classes are not fat binaries', () => {
  const header = (a, b = 0) => {
    const bytes = Buffer.alloc(8)
    bytes.writeUInt32BE(a, 0)
    bytes.writeUInt32BE(b, 4)
    return bytes
  }
  assert.ok(isMachOHeader(header(0xcffaedfe)))
  assert.ok(isMachOHeader(header(0xfeedfacf)))
  assert.ok(isMachOHeader(header(0xcafebabe, 2)))
  // A Java class: 0xcafebabe, then minor/major version 0x00000041.
  assert.ok(!isMachOHeader(header(0xcafebabe, 0x41)))
  assert.ok(!isMachOHeader(Buffer.from('#!/bin/sh\n')))
  assert.ok(!isMachOHeader(Buffer.alloc(4)))
})

// Paths as this OS writes them (`owningInfoPlist` resolves and joins with the
// platform's separator), so the walk is proved on Windows too.
const at = (...parts) => path.join(path.resolve('/x'), ...parts)

test('an object answers to its innermost bundle, so a system extension keeps its own floor', () => {
  const app = at('Videorc.app')
  const extension = path.join(app, 'Contents', 'Library', 'SystemExtensions', 'cam.systemextension')
  const plists = new Set([
    path.join(app, 'Contents', 'Info.plist'),
    path.join(extension, 'Contents', 'Info.plist')
  ])
  const exists = (file) => plists.has(file)
  assert.equal(
    owningInfoPlist(path.join(app, 'Contents', 'Resources', 'ffmpeg', 'bin', 'ffmpeg'), app, {
      exists
    }),
    path.join(app, 'Contents', 'Info.plist')
  )
  assert.equal(
    owningInfoPlist(path.join(extension, 'Contents', 'MacOS', 'cam'), app, { exists }),
    path.join(extension, 'Contents', 'Info.plist')
  )
  assert.equal(owningInfoPlist(path.resolve('/elsewhere/bin/ffmpeg'), app, { exists }), null)
})

test('a sibling sharing the bundle name as a prefix is not inside the bundle', () => {
  const app = at('Videorc.app')
  const sibling = at('Videorc.app.other')
  const plists = new Set([
    path.join(app, 'Contents', 'Info.plist'),
    path.join(sibling, 'Contents', 'Info.plist')
  ])
  const exists = (file) => plists.has(file)
  assert.equal(
    owningInfoPlist(path.join(sibling, 'Contents', 'MacOS', 'foo'), app, { exists }),
    null
  )
  assert.equal(
    owningInfoPlist(path.join(app, 'Contents', 'MacOS', 'Videorc'), app, { exists }),
    path.join(app, 'Contents', 'Info.plist')
  )
})

test(
  'a bundle scan finds Mach-O files, skips the rest, and uses each bundle floor',
  // It plants the Resources/videorc-mcp symlink, which Windows refuses without Developer Mode.
  { skip: symlinkSkipReason() },
  () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'macos-minos-test-'))
    try {
      const app = path.join(dir, 'Videorc.app')
      const write = (relative, bytes) => {
        const file = path.join(app, relative)
        fs.mkdirSync(path.dirname(file), { recursive: true })
        fs.writeFileSync(file, bytes)
      }
      const macho = Buffer.from([0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01])
      write('Contents/Info.plist', 'app')
      write('Contents/MacOS/Videorc', macho)
      write('Contents/Resources/ffmpeg/bin/ffmpeg', macho)
      write('Contents/Resources/ffmpeg/NOTICE.txt', 'text, not code')
      write('Contents/Library/SystemExtensions/cam.systemextension/Contents/Info.plist', 'ext')
      write('Contents/Library/SystemExtensions/cam.systemextension/Contents/MacOS/cam', macho)
      fs.symlinkSync('../MacOS/Videorc', path.join(app, 'Contents/Resources/videorc-mcp'))

      assert.equal(findMachOFiles(app).length, 3)
      const minos = {
        'Contents/MacOS/Videorc': '11.0',
        'Contents/Resources/ffmpeg/bin/ffmpeg': '26.0',
        'Contents/Library/SystemExtensions/cam.systemextension/Contents/MacOS/cam': '13.0'
      }
      const objects = scanBundleMinos(app, {
        readOtool: (file) =>
          `${file}:\n${buildVersion(minos[path.relative(app, file).split(path.sep).join('/')])}`,
        readMinimum: (plist) => (fs.readFileSync(plist, 'utf8') === 'app' ? '12.0' : '13.0')
      })
      assert.deepEqual(
        objects.map((object) => [object.label, object.floor]),
        [
          [
            'Videorc.app/Contents/Library/SystemExtensions/cam.systemextension/Contents/MacOS/cam',
            '13.0'
          ],
          ['Videorc.app/Contents/MacOS/Videorc', '12.0'],
          ['Videorc.app/Contents/Resources/ffmpeg/bin/ffmpeg', '12.0']
        ]
      )
      const problems = minosProblems(objects)
      assert.equal(problems.length, 1)
      assert.match(
        problems[0],
        /^Videorc\.app\/Contents\/Resources\/ffmpeg\/bin\/ffmpeg: needs macOS 26\.0/
      )
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  }
)
