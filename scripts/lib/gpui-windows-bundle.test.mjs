import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  APP_ID,
  APP_NAME,
  BACKEND,
  BRIDGE,
  DEFAULT_INSTALL_DIR,
  ELECTRON_UNINSTALL_GUID,
  EXECUTABLE,
  INSTALL_REG_KEY,
  LEGACY_ELECTRON_DIRS,
  LEGACY_ELECTRON_FILES,
  UNINSTALL_REG_KEY,
  URL_SCHEME,
  URL_SCHEME_REG_KEY,
  WER_HELPER,
  bundleCopies,
  formatLatestYml,
  isWindowsPe,
  isWindowsVersion,
  renderNsisScript,
  windowsInstallerFilename,
  windowsViProductVersion
} from './gpui-windows-bundle.mjs'
import { parseWindowsUpdateFeed } from './windows-alpha-release.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

test('windows version helpers accept release versions and reject malformed ones', () => {
  assert.ok(isWindowsVersion('0.38.0'))
  assert.ok(isWindowsVersion('0.38.0-alpha.1'))
  assert.equal(windowsInstallerFilename('0.38.0'), 'Videorc-0.38.0-win-x64.exe')
  assert.equal(windowsViProductVersion('0.38.0'), '0.38.0.0')
  assert.equal(windowsViProductVersion('0.38.0-alpha.1'), '0.38.0.0')
  for (const bad of ['0.38', 'v0.38.0', '', undefined, '0.38.0 ']) {
    assert.equal(isWindowsVersion(bad), false, String(bad))
    assert.throws(() => windowsInstallerFilename(bad))
    assert.throws(() => windowsViProductVersion(bad))
  }
})

test('windows PE header check accepts PE binaries and rejects Mach-O and ELF', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'videorc-pe-test-'))
  try {
    const pe = Buffer.alloc(128, 0)
    pe[0] = 0x4d // M
    pe[1] = 0x5a // Z
    pe.writeUInt32LE(0x40, 0x3c)
    pe[0x40] = 0x50 // P
    pe[0x41] = 0x45 // E
    pe[0x42] = 0x00
    pe[0x43] = 0x00
    const pePath = path.join(dir, 'Videorc.exe')
    fs.writeFileSync(pePath, pe)
    assert.equal(isWindowsPe(pePath), true)

    const elfPath = path.join(dir, 'Videorc.elf')
    fs.writeFileSync(elfPath, Buffer.from([0x7f, 0x45, 0x4c, 0x46, ...new Array(80).fill(0)]))
    assert.equal(isWindowsPe(elfPath), false)

    const machoPath = path.join(dir, 'Videorc.macho')
    fs.writeFileSync(machoPath, Buffer.from([0xcf, 0xfa, 0xed, 0xfe, ...new Array(80).fill(0)]))
    assert.equal(isWindowsPe(machoPath), false)

    const tinyPath = path.join(dir, 'tiny.exe')
    fs.writeFileSync(tinyPath, Buffer.from('MZ'))
    assert.equal(isWindowsPe(tinyPath), false)
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})

test('windows bundle layout matches where GPUI main, bundled.rs, agent_bridge and wer_helper look', () => {
  const binaries = path.resolve('/build')
  const copies = bundleCopies({
    root: '/repo',
    binaries,
    bridge: path.join(binaries, BRIDGE),
    werHelper: path.join(binaries, WER_HELPER),
    ffmpeg: '/repo/vendor/ffmpeg/windows-x64'
  })
  const to = Object.fromEntries(copies.map((copy) => [copy.to, copy]))

  // main.rs looks for videorc-backend.exe beside Videorc.exe; agent_bridge takes
  // videorc-mcp.exe beside videorc-backend.exe; windows_crash_dump.rs loads
  // videorc_wer_helper.dll beside videorc-backend.exe.
  assert.equal(to[EXECUTABLE]?.from, path.join(binaries, EXECUTABLE))
  assert.equal(to[EXECUTABLE]?.required, true)
  assert.equal(to[BACKEND]?.from, path.join(binaries, BACKEND))
  assert.equal(to[BACKEND]?.required, true)
  assert.equal(to[BRIDGE]?.required, false)
  assert.equal(to[WER_HELPER]?.required, false)

  // bundled.rs recognises resources/ beside Videorc.exe by background-assets/bundled.
  for (const folder of [
    'resources/icon.ico',
    'resources/videorc-logo.png',
    'resources/background-assets/bundled',
    'resources/buddy-assets/bundled',
    'resources/sounds/starter',
    'resources/licenses/rnnoise-rs'
  ]) {
    assert.ok(to[folder]?.required, folder)
  }
  assert.equal(to['resources/ffmpeg']?.required, false)
  assert.ok(to['resources/ffmpeg'].files.includes('bin/ffmpeg.exe'))
  assert.ok(to['resources/ffmpeg'].files.includes('bin/ffprobe.exe'))
  assert.ok(to['resources/ffmpeg'].files.includes('bin/ffmpeg-capture.exe'))

  // Every required source in the checkout exists.
  for (const copy of bundleCopies({
    root,
    binaries,
    bridge: path.join(binaries, BRIDGE),
    werHelper: path.join(binaries, WER_HELPER),
    ffmpeg: '/nowhere'
  })) {
    if (copy.required && path.dirname(copy.from) !== binaries) {
      assert.ok(fs.existsSync(copy.from), copy.from)
    }
  }
})

test('NSIS script preserves Electron identity, uninstall GUID, upgrade cleanup and user data', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    year: 2026
  })

  // Electron identity & per-user install settings matching electron-builder.yml
  const builder = fs.readFileSync(path.join(root, 'apps/desktop/electron-builder.yml'), 'utf8')
  assert.ok(builder.includes(`appId: ${APP_ID}`))
  assert.ok(builder.includes(`productName: ${APP_NAME}`))
  assert.ok(builder.includes('oneClick: false'))
  assert.ok(builder.includes('perMachine: false'))
  assert.ok(builder.includes('allowToChangeInstallationDirectory: true'))

  assert.ok(nsi.includes('Unicode True'))
  assert.ok(nsi.includes('RequestExecutionLevel user'))
  assert.ok(nsi.includes(`!define APP_ID "${APP_ID}"`))
  assert.ok(nsi.includes(`!define UNINSTALL_GUID "${ELECTRON_UNINSTALL_GUID}"`))
  assert.ok(nsi.includes(`!define UNINSTALL_REG_KEY "${UNINSTALL_REG_KEY}"`))
  assert.ok(nsi.includes(`!define INSTALL_REG_KEY "${INSTALL_REG_KEY}"`))
  assert.ok(nsi.includes(`!define URL_SCHEME_REG_KEY "${URL_SCHEME_REG_KEY}"`))
  assert.ok(nsi.includes(`InstallDir "${DEFAULT_INSTALL_DIR}"`))
  assert.ok(nsi.includes('!insertmacro MUI_PAGE_DIRECTORY'))
  assert.ok(nsi.includes('VIProductVersion "0.38.0.0"'))

  // Start menu shortcut + AppUserModelID + videorc:// URL scheme
  const main = fs.readFileSync(path.join(root, 'apps/desktop/src/main/index.ts'), 'utf8')
  const electronScheme = main.match(/const OAUTH_CALLBACK_PROTOCOL = '([^']+)'/)?.[1]
  assert.equal(electronScheme, URL_SCHEME)
  assert.ok(nsi.includes('CreateShortcut "$SMPROGRAMS\\${APP_NAME}.lnk"'))
  assert.ok(nsi.includes('VIDEORC_APP_USER_MODEL_ID'))
  assert.ok(nsi.includes('WriteRegStr HKCU "${URL_SCHEME_REG_KEY}" "URL Protocol" ""'))
  assert.ok(
    nsi.includes(
      'WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\shell\\open\\command" "" "\\"$INSTDIR\\${APP_EXECUTABLE}\\" \\"%1\\""'
    )
  )

  // Silent updater flags & relaunch with --relaunched
  assert.ok(nsi.includes('${GetOptions} $R0 "/LAUNCH" $R1'))
  assert.ok(nsi.includes('${GetOptions} $R0 "/UPDATED" $R1'))
  assert.ok(nsi.includes('Exec \'"$INSTDIR\\${APP_EXECUTABLE}" --relaunched\''))

  // Scoped process stop + Electron stale-file cleanup on in-place upgrade
  assert.ok(nsi.includes('VIDEORC_INSTALL_DIR'))
  for (const dir of LEGACY_ELECTRON_DIRS) {
    assert.ok(nsi.includes(`RMDir /r "$INSTDIR\\${dir}"`), dir)
  }
  for (const file of LEGACY_ELECTRON_FILES) {
    assert.ok(nsi.includes(`Delete "$INSTDIR\\${file}"`), file)
  }

  // Uninstall removes app files and registry entries, never touches user data
  const uninstallSection = nsi.slice(nsi.indexOf('Section "Uninstall"'))
  assert.ok(uninstallSection.includes('Delete "$INSTDIR\\${APP_EXECUTABLE}"'))
  assert.ok(uninstallSection.includes('RMDir /r "$INSTDIR\\resources"'))
  assert.ok(uninstallSection.includes('RMDir "$INSTDIR"'))
  assert.ok(uninstallSection.includes('DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"'))
  assert.ok(uninstallSection.includes('DeleteRegKey HKCU "${URL_SCHEME_REG_KEY}"'))
  assert.equal(/RMDir[^\n]*APPDATA/i.test(uninstallSection), false)
  assert.equal(/Delete[^\n]*APPDATA/i.test(uninstallSection), false)
})

test('NSIS script rejects unsafe control characters and escapes dollar signs in paths', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\$stage\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\$stage\\icon.ico'
  })
  assert.ok(nsi.includes('!define STAGING_DIR "C:\\build\\$$stage\\win-unpacked"'))
  assert.throws(() =>
    renderNsisScript({
      version: '0.38.0',
      stagingDir: 'C:\\bad\npath',
      outputExe: 'C:\\out.exe',
      iconPath: 'C:\\icon.ico'
    })
  )
})

test('formatLatestYml produces a canonical single-installer Windows feed', () => {
  const yml = formatLatestYml({
    version: '0.39.0',
    filename: 'Videorc-0.39.0-win-x64.exe',
    sha512: 'QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQQ==',
    size: 12345678,
    releaseDate: '2026-11-28T18:00:00.000Z'
  })
  const parsed = parseWindowsUpdateFeed(yml)
  assert.equal(parsed.version, '0.39.0')
  assert.equal(parsed.path, 'Videorc-0.39.0-win-x64.exe')
  assert.equal(parsed.files[0].size, 12345678)
})
