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
  PROTECTED_INSTALL_ROOTS,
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

  assert.equal(to[EXECUTABLE]?.from, path.join(binaries, EXECUTABLE))
  assert.equal(to[EXECUTABLE]?.required, true)
  assert.equal(to[BACKEND]?.from, path.join(binaries, BACKEND))
  assert.equal(to[BACKEND]?.required, true)
  assert.equal(to[BRIDGE]?.required, false)
  assert.equal(to[WER_HELPER]?.required, false)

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

test('NSIS script preserves Electron identity, uninstall GUID, URL scheme and user data', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    year: 2026
  })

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
  // Never blindly auto-load InstallLocation via InstallDirRegKey without validation.
  assert.equal(nsi.includes('InstallDirRegKey'), false)

  const main = fs.readFileSync(path.join(root, 'apps/desktop/src/main/index.ts'), 'utf8')
  const electronScheme = main.match(/const OAUTH_CALLBACK_PROTOCOL = '([^']+)'/)?.[1]
  assert.equal(electronScheme, URL_SCHEME)
  assert.ok(nsi.includes('CreateShortcut "$SMPROGRAMS\\${APP_NAME}.lnk"'))
  assert.ok(nsi.includes('VIDEORC_APP_USER_MODEL_ID'))
  assert.ok(nsi.includes('WriteRegStr HKCU "${URL_SCHEME_REG_KEY}" "URL Protocol" ""'))
  assert.ok(
    nsi.includes(
      'WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\shell\\open\\command" "" "$\\"$INSTDIR\\${APP_EXECUTABLE}$\\" $\\"%1$\\""'
    )
  )

  assert.ok(nsi.includes('${GetOptions} $R0 "/LAUNCH" $R1'))
  assert.ok(nsi.includes('${GetOptions} $R0 "/UPDATED" $R1'))
  assert.ok(nsi.includes('Exec \'"$INSTDIR\\${APP_EXECUTABLE}" --relaunched\''))

  const uninstallSection = nsi.slice(nsi.indexOf('Section "Uninstall"'))
  assert.ok(uninstallSection.includes('Delete "$INSTDIR\\${APP_EXECUTABLE}"'))
  assert.ok(uninstallSection.includes('RMDir /r "$INSTDIR\\resources"'))
  assert.ok(uninstallSection.includes('RMDir "$INSTDIR"'))
  assert.ok(uninstallSection.includes('DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"'))
  assert.ok(uninstallSection.includes('DeleteRegKey HKCU "${URL_SCHEME_REG_KEY}"'))
  assert.equal(/RMDir[^\n]*APPDATA/i.test(uninstallSection), false)
  assert.equal(/Delete[^\n]*APPDATA/i.test(uninstallSection), false)
})

test('NSIS validates install dir in .onVerifyInstDir, .onInit registry lookup, install, and guards process kill', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    year: 2026
  })

  // .onVerifyInstDir delegates to ValidateInstallDirCandidate and aborts on invalid dirs.
  assert.ok(nsi.includes('Function .onVerifyInstDir'))
  assert.ok(nsi.includes('Function ValidateInstallDirCandidate'))
  for (const rootExpr of PROTECTED_INSTALL_ROOTS) {
    assert.ok(nsi.includes(`StrCpy $R1 "${rootExpr}"`), rootExpr)
  }
  // Rejects drive roots (length <= 3) and non-empty directories without Videorc.exe / Uninstall Videorc.exe.
  assert.ok(nsi.includes('${If} $R1 <= 3'))
  assert.ok(nsi.includes('${IfNot} ${FileExists} "$R0\\${APP_EXECUTABLE}"'))
  assert.ok(nsi.includes('${IfNot} ${FileExists} "$R0\\${UNINSTALLER_EXE}"'))

  // Registry InstallLocation in .onInit is validated before assigning $INSTDIR.
  const onInit = nsi.slice(nsi.indexOf('Function .onInit'), nsi.indexOf('Section "Install"'))
  assert.ok(onInit.includes('Call ValidateInstallDirCandidate'))
  assert.ok(onInit.includes('${If} $InstDirValid == "1"\n        StrCpy $INSTDIR $0'))

  // StopInstalledProcesses checks for Videorc.exe BOTH in NSIS and inside the PowerShell payload.
  const stopMacro = nsi.slice(
    nsi.indexOf('!macro StopInstalledProcesses'),
    nsi.indexOf('!macroend')
  )
  assert.ok(stopMacro.includes('${If} ${FileExists} "$INSTDIR\\${APP_EXECUTABLE}"'))
  const encodedMatch = nsi.match(/!define STOP_PROCS_ENC "([^"]+)"/)
  assert.ok(encodedMatch)
  const decodedPs = Buffer.from(encodedMatch[1], 'base64').toString('utf16le')
  assert.ok(
    decodedPs.includes("Test-Path -LiteralPath (Join-Path $root 'Videorc.exe') -PathType Leaf"),
    decodedPs
  )
})

test('NSIS copies files first, checks IfErrors, then cleans Electron leftovers and writes registry only on success', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    year: 2026
  })

  const installSection = nsi.slice(
    nsi.indexOf('Section "Install"'),
    nsi.indexOf('SectionEnd')
  )
  const fileCopyIndex = installSection.indexOf('File /r "${STAGING_DIR}\\*.*"')
  const firstIfErrorsIndex = installSection.indexOf('${If} ${Errors}', fileCopyIndex)
  const writeUninstallerIndex = installSection.indexOf('WriteUninstaller "$INSTDIR\\${UNINSTALLER_EXE}"')
  const secondIfErrorsIndex = installSection.indexOf('${If} ${Errors}', writeUninstallerIndex)
  const firstLegacyDeleteIndex = installSection.indexOf(`RMDir /r "$INSTDIR\\${LEGACY_ELECTRON_DIRS[0]}"`)
  const registryWriteIndex = installSection.indexOf('WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion"')

  assert.ok(fileCopyIndex > 0)
  assert.ok(firstIfErrorsIndex > fileCopyIndex, 'must check IfErrors right after File /r')
  assert.ok(writeUninstallerIndex > firstIfErrorsIndex)
  assert.ok(secondIfErrorsIndex > writeUninstallerIndex, 'must check IfErrors after WriteUninstaller')
  assert.ok(
    firstLegacyDeleteIndex > secondIfErrorsIndex,
    'must delete Electron leftovers ONLY after File /r and WriteUninstaller succeed'
  )
  assert.ok(
    registryWriteIndex > firstLegacyDeleteIndex,
    'must write Uninstall registry ONLY after copy and cleanup succeed'
  )
  for (const dir of LEGACY_ELECTRON_DIRS) {
    assert.ok(installSection.includes(`RMDir /r "$INSTDIR\\${dir}"`), dir)
  }
  for (const file of LEGACY_ELECTRON_FILES) {
    assert.ok(installSection.includes(`Delete "$INSTDIR\\${file}"`), file)
  }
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

// Splits one NSIS script line into tokens the way makensis does: whitespace
// separates tokens, a token may be wrapped in ", ' or `, and inside a quoted
// token the only escapes are `$\"`-style ($\ + char) and `$$`. A backslash is
// NOT an escape, so `"\"x"` closes after the backslash and `x"` becomes a new
// token, which is how makensis miscounted line 366 on main. Returns null for
// blank and comment lines.
function tokenizeNsisLine(line) {
  const tokens = []
  let i = 0
  while (i < line.length) {
    while (i < line.length && /\s/.test(line[i])) i += 1
    if (i >= line.length || line[i] === ';' || line[i] === '#') break
    const quote = `"'\``.includes(line[i]) ? line[i] : null
    let value = ''
    if (quote) {
      i += 1
      for (;;) {
        if (i >= line.length) throw new Error(`unterminated ${quote} string: ${line}`)
        if (line[i] === '$' && line[i + 1] === '\\' && i + 2 < line.length) {
          value += line.slice(i, i + 3)
          i += 3
        } else if (line[i] === '$' && line[i + 1] === '$') {
          value += '$$'
          i += 2
        } else if (line[i] === quote) {
          i += 1
          break
        } else {
          value += line[i]
          i += 1
        }
      }
    } else {
      while (i < line.length && !/\s/.test(line[i])) {
        value += line[i]
        i += 1
      }
    }
    tokens.push({ value, quote })
  }
  return tokens.length > 0 ? tokens : null
}

// makensis argument counts (excluding the command) for every registry and exec
// instruction the generator emits.
const NSIS_ARG_COUNTS = {
  WriteRegStr: [4, 4],
  WriteRegExpandStr: [4, 4],
  WriteRegDWORD: [4, 4],
  ReadRegStr: [4, 4],
  DeleteRegKey: [2, 3],
  Exec: [1, 1],
  ExecWait: [1, 2],
  CreateShortcut: [2, 9],
  WriteUninstaller: [1, 1]
}

function checkNsisScriptTokens(nsi) {
  const problems = []
  nsi.split('\n').forEach((line, index) => {
    let tokens
    try {
      tokens = tokenizeNsisLine(line)
    } catch (error) {
      problems.push(`line ${index + 1}: ${error.message}`)
      return
    }
    if (!tokens) return
    for (const token of tokens) {
      if (!token.quote && /["'`]/.test(token.value)) {
        problems.push(`line ${index + 1}: stray quote in unquoted token ${token.value}: ${line}`)
      }
      // `\"` inside a quoted NSIS string is the bug that broke makensis (W197):
      // NSIS only knows `$\"`.
      if (token.quote && /(^|[^$])\\"/.test(token.value.replaceAll('$\\"', ''))) {
        problems.push(`line ${index + 1}: backslash-quote inside a quoted string: ${line}`)
      }
    }
    const counts = NSIS_ARG_COUNTS[tokens[0].value]
    if (counts) {
      const args = tokens.length - 1
      if (args < counts[0] || args > counts[1]) {
        problems.push(
          `line ${index + 1}: ${tokens[0].value} expects ${counts[0] === counts[1] ? counts[0] : counts.join('-')} parameters, got ${args}: ${line}`
        )
      }
    }
  })
  return problems
}

test('NSIS tokenizer check rejects the backslash-quote line that broke makensis on main', () => {
  const broken =
    '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\DefaultIcon" "" "\\"$INSTDIR\\${APP_EXECUTABLE}\\",0"'
  const problems = checkNsisScriptTokens(broken)
  assert.ok(problems.length > 0, 'old output must be flagged')
  assert.ok(
    problems.some((problem) => /WriteRegStr expects 4 parameters, got 5/.test(problem)),
    problems.join('\n')
  )
  assert.ok(problems.some((problem) => /stray quote/.test(problem)), problems.join('\n'))
  assert.deepEqual(
    checkNsisScriptTokens(
      '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\DefaultIcon" "" "$\\"$INSTDIR\\${APP_EXECUTABLE}$\\",0"'
    ),
    []
  )
})

test('every generated NSIS line tokenizes cleanly with the right argument counts', () => {
  for (const stagingDir of ['C:\\build\\win-unpacked', 'D:\\a\\videorc\\$weird "dir"\\win-unpacked']) {
    const nsi = renderNsisScript({
      version: '0.38.0',
      stagingDir,
      outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
      iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
      year: 2026
    })
    assert.deepEqual(checkNsisScriptTokens(nsi), [])
    // The registry lines that embed quotes use NSIS's `$\"` escape.
    assert.ok(
      nsi.includes(
        'WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\shell\\open\\command" "" "$\\"$INSTDIR\\${APP_EXECUTABLE}$\\" $\\"%1$\\""'
      )
    )
    assert.ok(
      nsi.includes(
        'WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "QuietUninstallString" "$\\"$INSTDIR\\${UNINSTALLER_EXE}$\\" /S"'
      )
    )
  }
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
