import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  APPIMAGE_ICON,
  APPIMAGE_TOOLSET,
  APP_RUN,
  BACKEND,
  BRIDGE,
  DESKTOP_FILE,
  DESKTOP_ICON_FILE,
  EXECUTABLE,
  MANAGED_KEY,
  STARTUP_WM_CLASS,
  SYMBOLS_DIR,
  URL_MIME_TYPE,
  URL_SCHEME,
  appImageFileName,
  appRunScript,
  desktopEntryText,
  isElf,
  isPackageVersion,
  matchesFilter,
  mksquashfsArgs,
  packageCopies,
  splitAndStripElfArgs,
  symbolsArchiveFileName
} from './gpui-linux-package.mjs'
import { LINUX_LIBRARY, LINUX_STAGED_FILES } from './onnxruntime-pin.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

test('only release versions go into the package', () => {
  assert.ok(isPackageVersion('0.38.0'))
  assert.ok(isPackageVersion('0.38.0-beta.1'))
  for (const bad of ['0.38', 'v0.38.0', '', undefined, '0.38.0 ']) {
    assert.equal(isPackageVersion(bad), false, String(bad))
  }
  assert.throws(() => desktopEntryText({ version: '0.38' }))
})

test('the desktop entry matches the core and Electron mime types', () => {
  const text = desktopEntryText({ version: '0.38.0' })
  // Electron's bundled entry: AppRun with links, no managed marker (an entry
  // a tool installs from it is the tool's, never overwritten by the app).
  assert.ok(text.includes(`Exec=${APP_RUN} %U`))
  assert.ok(text.includes('Icon=videorc'))
  assert.ok(text.includes(`StartupWMClass=${STARTUP_WM_CLASS}`))
  assert.ok(text.includes(`MimeType=${URL_MIME_TYPE};`))
  assert.equal(text.includes(MANAGED_KEY), false)
  assert.ok(text.includes('X-AppImage-Version=0.38.0'))
  assert.ok(text.endsWith('\n'))

  const core = fs.readFileSync(
    path.join(root, 'crates/videorc-app-core/src/desktop/linux/desktop_entry.rs'),
    'utf8'
  )
  assert.ok(core.includes(`"${URL_MIME_TYPE}"`))
  assert.ok(core.includes(`"${MANAGED_KEY}"`))
  assert.ok(core.includes('Icon={DESKTOP_ICON_NAME}') || core.includes('Icon=videorc'))

  const builder = fs.readFileSync(path.join(root, 'apps/desktop/electron-builder.yml'), 'utf8')
  assert.ok(builder.includes('x-scheme-handler/videorc'))
  assert.equal(URL_SCHEME, 'videorc')
})

test('AppRun execs the GPUI binary beside itself', () => {
  const script = appRunScript()
  assert.ok(script.startsWith('#!/bin/sh\n'))
  assert.ok(script.includes(`exec "$HERE/${EXECUTABLE}" "$@"`))
  assert.equal(script.includes('--no-sandbox'), false)
})

test('filters match as electron-builder takes these patterns', () => {
  assert.ok(matchesFilter('focus.webp', ['*.webp']))
  assert.equal(matchesFilter('live-thumbs/live-silk.webp', ['*.webp']), false)
  assert.ok(matchesFilter('bin/ffmpeg', ['bin/ffmpeg']))
  assert.ok(matchesFilter('licenses/x/LICENSE', ['licenses/**']))
})

test('the layout is where the app looks', () => {
  const binaries = path.resolve('/build')
  const copies = packageCopies({
    root: '/repo',
    binaries,
    bridge: path.join(binaries, 'videorc-mcp'),
    ffmpeg: '/repo/vendor/ffmpeg/linux-x64'
  })
  const to = Object.fromEntries(copies.map((copy) => [copy.to, copy]))
  // main.rs: the backend beside the app; the bridge beside the backend.
  assert.equal(to[EXECUTABLE].from, path.join(binaries, EXECUTABLE))
  assert.equal(to[BACKEND].from, path.join(binaries, BACKEND))
  assert.equal(to[BRIDGE].required, false)
  // bundled.rs: electron-builder's names under resources/ beside the exe.
  for (const folder of [
    'resources/background-assets/bundled',
    'resources/buddy-assets/bundled',
    'resources/sounds/starter'
  ]) {
    assert.ok(to[folder]?.required, folder)
  }
  assert.equal(to['resources/ffmpeg'].required, false)
  // Plan 278 F3a: the fetched ONNX Runtime, its library and notices.
  assert.equal(to['resources/onnxruntime'].from, path.join('/repo', 'vendor/onnxruntime/linux-x64'))
  assert.equal(to['resources/onnxruntime'].required, false)
  assert.deepEqual(to['resources/onnxruntime'].files, LINUX_STAGED_FILES)
  assert.equal(
    packageCopies({
      root: '/repo',
      binaries,
      bridge: '/b/m',
      ffmpeg: '/f',
      onnxruntime: '/ort'
    }).find((copy) => copy.to === 'resources/onnxruntime').from,
    '/ort'
  )
  assert.ok(to['resources/videorc-logo.png']?.required)
  assert.ok(to[DESKTOP_ICON_FILE]?.required)
  // Every required source exists in this checkout.
  for (const copy of packageCopies({
    root,
    binaries,
    bridge: path.join(binaries, 'videorc-mcp'),
    ffmpeg: '/nowhere'
  })) {
    if (copy.required && path.dirname(copy.from) !== binaries) {
      assert.ok(fs.existsSync(copy.from), copy.from)
    }
  }
})

test('the bundled names match the app core', () => {
  const bundled = fs.readFileSync(path.join(root, 'crates/videorc-app-core/src/bundled.rs'), 'utf8')
  const tos = packageCopies({ root, binaries: '/b', bridge: '/b/m', ffmpeg: '/f' }).map(
    (copy) => copy.to
  )
  for (const constant of [
    'BACKGROUNDS_IN_RESOURCES',
    'BUDDY_IN_RESOURCES',
    'STARTER_SOUNDS_IN_RESOURCES',
    'FFMPEG_IN_RESOURCES',
    'ONNXRUNTIME_IN_RESOURCES'
  ]) {
    const match = bundled.match(new RegExp(`${constant}: &str = "([^"]+)"`))
    assert.ok(match, constant)
    const folder = match[1].split('/bin/')[0].replace(/\/libonnxruntime\.so\.[0-9.]+$/, '')
    assert.ok(
      tos.includes(`resources/${folder}`),
      `${constant} (${match[1]}) is not in the package`
    )
  }
  const library = bundled.match(/ONNXRUNTIME_IN_RESOURCES: &str = "onnxruntime\/([^"]+)"/)
  assert.equal(library?.[1], path.basename(LINUX_LIBRARY))
})

test('desktop and AppRun names stay stable for AppImage tooling', () => {
  assert.equal(DESKTOP_FILE, 'videorc.desktop')
  assert.equal(DESKTOP_ICON_FILE, 'videorc.png')
  assert.equal(APP_RUN, 'AppRun')
})

test('isElf accepts ELF magic and refuses other headers', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'gpui-linux-elf-'))
  try {
    const elf = path.join(dir, 'elf')
    const macho = path.join(dir, 'macho')
    fs.writeFileSync(elf, Buffer.from([0x7f, 0x45, 0x4c, 0x46, 0, 0, 0, 0]))
    fs.writeFileSync(macho, Buffer.from([0xfe, 0xed, 0xfa, 0xcf, 0, 0, 0, 0]))
    assert.equal(isElf(elf), true)
    assert.equal(isElf(macho), false)
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})

test("the AppImage is named as Electron's Linux release is", () => {
  assert.equal(appImageFileName('0.42.0'), 'Videorc-0.42.0-linux-x64.AppImage')
  const builder = fs.readFileSync(path.join(root, 'apps/desktop/electron-builder.yml'), 'utf8')
  // artifactName: ${productName}-${version}-${os}-x64.${ext}
  assert.ok(builder.includes('artifactName: ${productName}-${version}-${os}-x64.${ext}'))
  assert.throws(() => appImageFileName('0.42'))
})

test("the AppImage toolset is Electron's pinned one", () => {
  const builder = fs.readFileSync(path.join(root, 'apps/desktop/electron-builder.yml'), 'utf8')
  const pinned = builder.match(/toolsets:\s*\n\s*appimage:\s*'([^']+)'/)
  assert.ok(pinned, 'electron-builder.yml pins toolsets.appimage')
  assert.equal(
    APPIMAGE_TOOLSET.version,
    pinned[1],
    'bump APPIMAGE_TOOLSET (url, sha256, runtime digest) with electron-builder.yml'
  )
  assert.ok(APPIMAGE_TOOLSET.url.includes(`appimage@${APPIMAGE_TOOLSET.version}/`))
  assert.ok(APPIMAGE_TOOLSET.url.endsWith(`/${APPIMAGE_TOOLSET.file}`))
  assert.match(APPIMAGE_TOOLSET.sha256, /^[0-9a-f]{64}$/)
  assert.match(APPIMAGE_TOOLSET.runtimeSha256, /^[0-9a-f]{64}$/)
  assert.ok(APPIMAGE_TOOLSET.runtimeSize > 0)
})

test("mksquashfs gets electron-builder's arguments", () => {
  assert.deepEqual(mksquashfsArgs({ stageDir: '/s', output: '/o', offset: 944632 }), [
    '/s',
    '/o',
    '-offset',
    '944632',
    '-all-root',
    '-noappend',
    '-no-progress',
    '-quiet',
    '-no-xattrs',
    '-no-fragments'
  ])
  assert.throws(() => mksquashfsArgs({ stageDir: '/s', output: '/o', offset: 0 }))
})

test('the hicolor icon is where AppImage tools look', () => {
  assert.equal(APPIMAGE_ICON, `usr/share/icons/hicolor/256x256/apps/${DESKTOP_ICON_FILE}`)
})

test('splitAndStripElfArgs extracts separate debug symbols before stripping', () => {
  assert.equal(SYMBOLS_DIR, 'symbols')
  assert.equal(symbolsArchiveFileName('0.39.11'), 'Videorc-0.39.11-linux-x64-symbols.tar.gz')
  assert.throws(() => symbolsArchiveFileName('0.39'))
  assert.deepEqual(
    splitAndStripElfArgs({ binary: '/stage/Videorc', debugFile: '/out/symbols/Videorc.debug' }),
    {
      extract: ['--only-keep-debug', '/stage/Videorc', '/out/symbols/Videorc.debug'],
      strip: ['--strip-all', '/stage/Videorc']
    }
  )
  assert.throws(() => splitAndStripElfArgs({ binary: '', debugFile: '/out/a.debug' }))
  assert.throws(() => splitAndStripElfArgs({ binary: '/stage/a', debugFile: '' }))
})

test("the launcher entries name the GPUI app's window class, its app id", () => {
  // Measured in the lab (2026-12-05): Wayland app_id and X11 WM_CLASS are both
  // the app id; Electron's are `videorc` / `Videorc`.
  const main = fs.readFileSync(path.join(root, 'apps/videorc/src/main.rs'), 'utf8')
  const appId = main.match(/const APP_ID: &str = "([^"]+)";/)
  assert.ok(appId, 'apps/videorc/src/main.rs defines APP_ID')
  assert.equal(STARTUP_WM_CLASS, appId[1])
  const core = fs.readFileSync(
    path.join(root, 'crates/videorc-app-core/src/desktop/linux/desktop_entry.rs'),
    'utf8'
  )
  const coreClass = core.match(/pub const STARTUP_WM_CLASS: &str = "([^"]+)";/)
  assert.ok(coreClass, 'desktop_entry.rs defines STARTUP_WM_CLASS')
  assert.equal(coreClass[1], appId[1])
})
