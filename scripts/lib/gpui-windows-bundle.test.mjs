import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  APP_ID,
  APP_NAME,
  AUMID_REG_KEY,
  BACKEND,
  BRIDGE,
  DEFAULT_INSTALL_DIR,
  DESKTOP_SHORTCUT,
  ELECTRON_UNINSTALL_GUID,
  EXECUTABLE,
  INSTALL_REG_KEY,
  LEGACY_ELECTRON_DIRS,
  LEGACY_ELECTRON_FILES,
  NSIS_SCRIPT_BOM,
  OWN_BINARIES,
  PRODUCT_NAME,
  PROTECTED_INSTALL_ROOTS,
  PUBLISHER,
  TOAST_DISPLAY_NAME,
  TOAST_ICON,
  UNINSTALLER_DIR,
  UNINSTALLER_EXE,
  UNINSTALLER_GENERATOR_EXE,
  UNINSTALLER_GENERATOR_NSI,
  UNINSTALL_REG_KEY,
  URL_SCHEME,
  URL_SCHEME_REG_KEY,
  WER_HELPER,
  WER_HELPER_MODULES_KEY,
  bundleCopies,
  formatLatestYml,
  isWindowsPe,
  isWindowsVersion,
  UPDATE_EXIT_CODES,
  UPDATE_FAILURE_CODE_VALUE,
  UPDATE_FAILURE_VERSION_VALUE,
  UPDATE_SWAP_ITEMS,
  UPDATE_WORK_DIR,
  renameWhenFree,
  renderNsisScript,
  unswappedStagedEntries,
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
  // Gaps B6: no package without FFmpeg (no recording without it).
  assert.equal(to['resources/ffmpeg']?.required, true)
  assert.deepEqual(to['resources/ffmpeg'].requiredFiles, [
    'bin/ffmpeg.exe',
    'bin/ffprobe.exe',
    'bin/ffmpeg-capture.exe',
    'LICENSE.txt'
  ])
  for (const file of to['resources/ffmpeg'].requiredFiles) {
    assert.ok(to['resources/ffmpeg'].files.includes(file), file)
  }

  for (const copy of bundleCopies({
    root,
    binaries,
    bridge: path.join(binaries, BRIDGE),
    werHelper: path.join(binaries, WER_HELPER),
    ffmpeg: '/nowhere'
  })) {
    // FFmpeg comes from the build (fetch-ffmpeg-windows, the capture worker).
    if (copy.required && path.dirname(copy.from) !== binaries && copy.from !== '/nowhere') {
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
  // An install that came over from Electron is emptied too, so its folder goes (W13).
  for (const dir of LEGACY_ELECTRON_DIRS) {
    assert.ok(uninstallSection.includes(`RMDir /r "$INSTDIR\\${dir}"`), dir)
  }
  for (const file of LEGACY_ELECTRON_FILES) {
    assert.ok(uninstallSection.includes(`Delete "$INSTDIR\\${file}"`), file)
  }
  assert.ok(
    uninstallSection.indexOf('Delete "$INSTDIR\\dxil.dll"') <
      uninstallSection.indexOf('RMDir "$INSTDIR"'),
    'legacy files go before the folder itself'
  )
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

test('WC-4.3: NSIS stages beside the installed version, swaps by rename, and cleans or writes registry only after the swap', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    year: 2026
  })

  const sectionStart = nsi.indexOf('Section "Install"')
  const installSection = nsi.slice(sectionStart, nsi.indexOf('SectionEnd', sectionStart))
  const at = (needle, from = 0) => {
    const index = installSection.indexOf(needle, from)
    assert.ok(index >= 0, `missing ${needle}`)
    return index
  }
  const stop = at('!insertmacro StopInstalledProcesses')
  const recover = at('Call VideorcRecoverInterruptedUpdate', stop)
  const clearWork = at('Call VideorcClearWork', recover)
  const stageOut = at(`SetOutPath "$INSTDIR\\${UPDATE_WORK_DIR}\\new"`, clearWork)
  const fileCopy = at('File /r "${STAGING_DIR}\\*.*"', stageOut)
  const uninstaller = at(
    `WriteUninstaller "$INSTDIR\\${UPDATE_WORK_DIR}\\new\\\${UNINSTALLER_EXE}"`,
    fileCopy
  )
  const leaveStage = at('SetOutPath "$INSTDIR"', uninstaller)
  const stagingCheck = at('${If} ${Errors}', leaveStage)
  const stagingExit = at(
    `VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.stagingFailed} `,
    stagingCheck
  )
  const swap = at('Call VideorcSwapIn', stagingExit)
  const rollBack = at('Call VideorcRestorePrevious', swap)
  const restored = at(`VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.restored} `, rollBack)
  const done = at(
    `Rename "$INSTDIR\\${UPDATE_WORK_DIR}\\previous" "$INSTDIR\\${UPDATE_WORK_DIR}\\done"`,
    restored
  )
  const firstLegacyDelete = at(`RMDir /r "$INSTDIR\\${LEGACY_ELECTRON_DIRS[0]}"`, done)
  const registryWrite = at('WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion"', done)

  const finalClear = at('Call VideorcClearWork', done)

  assert.ok(stop < recover && recover < clearWork && clearWork < stageOut)
  assert.ok(finalClear > done)
  // Once a swap began, the work folder goes only through VideorcClearWork
  // (previous\ first, the swapped mark last), never with one RMDir /r.
  assert.equal(
    installSection.slice(swap).includes(`RMDir /r "$INSTDIR\\${UPDATE_WORK_DIR}"`),
    false
  )
  assert.ok(stagingCheck < swap, 'a staging error aborts before one installed item is moved')
  assert.ok(firstLegacyDelete > done, 'Electron leftovers go only after the swap')
  assert.ok(registryWrite > firstLegacyDelete, 'the Uninstall registry is written last')
  // Nothing is ever written straight into the installed folder.
  assert.equal(installSection.includes('SetOutPath "$INSTDIR"\n  File /r'), false)
  assert.equal(
    (installSection.match(/File \/r/g) ?? []).length,
    1,
    'one payload extraction, into new\\'
  )
  assert.equal(installSection.includes('WriteUninstaller "$INSTDIR\\${UNINSTALLER_EXE}"'), false)
  for (const dir of LEGACY_ELECTRON_DIRS) {
    assert.ok(installSection.includes(`RMDir /r "$INSTDIR\\${dir}"`), dir)
  }
  for (const file of LEGACY_ELECTRON_FILES) {
    assert.ok(installSection.includes(`Delete "$INSTDIR\\${file}"`), file)
  }
  // The uninstaller removes a work folder left behind.
  const uninstall = nsi.slice(nsi.indexOf('Section "Uninstall"'))
  assert.ok(
    uninstall.indexOf(`RMDir /r "$INSTDIR\\${UPDATE_WORK_DIR}"`) <
      uninstall.indexOf('RMDir "$INSTDIR"')
  )
  assert.ok(uninstall.includes(`RMDir /r "$INSTDIR\\${UPDATE_WORK_DIR}"`))
})

test('WC-4.3: a failed update reopens the installed version on Restart & install and exits with its own code', () => {
  const nsi = renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    year: 2026
  })
  const macro = nsi.slice(
    nsi.indexOf('!macro VideorcKeepInstalledVersion'),
    nsi.indexOf('!macroend', nsi.indexOf('!macro VideorcKeepInstalledVersion'))
  )
  assert.ok(macro.includes('${If} $LaunchAfterInstall == "1"'))
  assert.ok(macro.includes(`Exec '"$INSTDIR\\\${APP_EXECUTABLE}" --relaunched'`))
  assert.ok(macro.indexOf('SetErrorLevel ${CODE}') < macro.indexOf('Abort'))
  assert.deepEqual(UPDATE_EXIT_CODES, {
    installed: 0,
    stagingFailed: 3,
    restored: 4,
    restoreIncomplete: 5
  })
  // W118: the app has quit, so the code and the version wait in the registry,
  // written before that version opens again, only for an update.
  const forTheApp = macro.indexOf(
    `WriteRegDWORD HKCU "\${INSTALL_REG_KEY}" "${UPDATE_FAILURE_CODE_VALUE}" "\${CODE}"`
  )
  assert.ok(forTheApp > macro.indexOf('${If} $IsUpdatedRun == "1"'))
  assert.ok(
    macro.includes(
      `WriteRegStr HKCU "\${INSTALL_REG_KEY}" "${UPDATE_FAILURE_VERSION_VALUE}" "\${APP_VERSION}"`
    )
  )
  assert.ok(forTheApp < macro.indexOf('Exec '))
  // An update that installs takes both back before the new version opens.
  const installed = nsi.slice(nsi.indexOf('"DisplayVersion"') - 600)
  for (const value of [UPDATE_FAILURE_CODE_VALUE, UPDATE_FAILURE_VERSION_VALUE]) {
    const gone = installed.indexOf(`DeleteRegValue HKCU "\${INSTALL_REG_KEY}" "${value}"`)
    assert.ok(gone >= 0 && gone < installed.indexOf('Exec '), value)
  }
  assert.deepEqual(checkNsisScriptTokens(nsi), [])
  // The app reads the same key, names and codes.
  const reader = fs.readFileSync(
    path.join(root, 'crates/videorc-updater/src/windows_install.rs'),
    'utf8'
  )
  for (const text of [
    `r"${INSTALL_REG_KEY}"`,
    `"${UPDATE_FAILURE_CODE_VALUE}"`,
    `"${UPDATE_FAILURE_VERSION_VALUE}"`,
    `${UPDATE_EXIT_CODES.stagingFailed} => KeptBecause::NotCopied`,
    `${UPDATE_EXIT_CODES.restored} => KeptBecause::NotReplaced`,
    `${UPDATE_EXIT_CODES.restoreIncomplete} => KeptBecause::NotPutBack`
  ]) {
    assert.ok(reader.includes(text), text)
  }
  // The generator compiles no install section, so none of the swap code.
  const generator = renderMode({ mode: 'generate', outFile: UNINSTALLER_OUT })
  assert.equal(generator.includes('VideorcSwapIn'), false)
  assert.equal(generator.includes('VideorcKeepInstalledVersion'), false)
})

test('WC-4.3: the swap carries every top-level item a package stages, and the packager refuses others', () => {
  assert.deepEqual(UPDATE_SWAP_ITEMS, [
    EXECUTABLE,
    BACKEND,
    BRIDGE,
    WER_HELPER,
    'resources',
    UNINSTALLER_EXE
  ])
  assert.deepEqual(
    unswappedStagedEntries([EXECUTABLE, BACKEND, 'resources', BRIDGE, WER_HELPER]),
    []
  )
  assert.deepEqual(unswappedStagedEntries(['Videorc.EXE', 'Resources']), [])
  assert.deepEqual(unswappedStagedEntries([EXECUTABLE, 'new-helper.dll', 'locales']), [
    'locales',
    'new-helper.dll'
  ])
  // Every staged copy lands under one of the swapped items.
  const binaries = path.resolve('/build')
  for (const copy of bundleCopies({
    root: '/repo',
    binaries,
    bridge: path.join(binaries, BRIDGE),
    werHelper: path.join(binaries, WER_HELPER),
    ffmpeg: '/repo/vendor/ffmpeg/windows-x64'
  })) {
    assert.deepEqual(unswappedStagedEntries([copy.to.split('/')[0]]), [], copy.to)
  }
  const packager = fs.readFileSync(path.join(root, 'scripts/package-gpui-windows.mjs'), 'utf8')
  assert.ok(packager.includes('unswappedStagedEntries(fs.readdirSync(partial))'))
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
  DeleteRegValue: [3, 3],
  Exec: [1, 1],
  ExecWait: [1, 2],
  CreateShortcut: [2, 9],
  WriteUninstaller: [1, 1],
  SetErrorLevel: [1, 1]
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
  assert.ok(
    problems.some((problem) => /stray quote/.test(problem)),
    problems.join('\n')
  )
  assert.deepEqual(
    checkNsisScriptTokens(
      '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\DefaultIcon" "" "$\\"$INSTDIR\\${APP_EXECUTABLE}$\\",0"'
    ),
    []
  )
})

test('every generated NSIS line tokenizes cleanly with the right argument counts', () => {
  for (const stagingDir of [
    'C:\\build\\win-unpacked',
    'D:\\a\\videorc\\$weird "dir"\\win-unpacked'
  ]) {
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

const UNINSTALLER_OUT =
  'D:\\a\\videorc\\target\\gpui-package\\windows\\uninstaller\\Uninstall Videorc.exe'
const renderMode = (uninstaller) =>
  renderNsisScript({
    version: '0.38.0',
    stagingDir: 'C:\\build\\win-unpacked',
    outputExe: 'C:\\build\\Videorc-0.38.0-win-x64.exe',
    iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
    uninstaller,
    year: 2026
  })

test('W199: the script is UTF-8 with a BOM, so makensis reads the copyright sign as ©, not Â©', () => {
  const nsi = renderMode(undefined)
  assert.equal(NSIS_SCRIPT_BOM, '\uFEFF')
  assert.ok(nsi.startsWith('\uFEFF; Generated by'))
  assert.equal(nsi.indexOf('\uFEFF', 1), -1, 'one BOM, at the start only')
  assert.ok(
    nsi.includes('VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright © 2026 TheOrcDev"')
  )
  const bytes = Buffer.from(nsi, 'utf8')
  assert.deepEqual([...bytes.subarray(0, 3)], [0xef, 0xbb, 0xbf])
})

test('B6: the installer and Settings -> Apps say Videorc, as macOS and Linux do; paths, shortcut and GUID keep Videorc', () => {
  const nsi = renderMode(undefined)
  assert.equal(PRODUCT_NAME, 'Videorc')
  assert.ok(nsi.includes('!define PRODUCT_NAME "Videorc"'))
  assert.ok(nsi.includes('Name "${PRODUCT_NAME}"'))
  assert.ok(nsi.includes('BrandingText "${PRODUCT_NAME} ${APP_VERSION}"'))
  assert.ok(nsi.includes('VIAddVersionKey /LANG=1033 "ProductName" "${PRODUCT_NAME}"'))
  assert.ok(
    nsi.includes('VIAddVersionKey /LANG=1033 "FileDescription" "${PRODUCT_NAME} Installer"')
  )
  assert.ok(nsi.includes('WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayName" "${PRODUCT_NAME}"'))
  // Identity an update must find again is unchanged.
  assert.ok(nsi.includes(`!define APP_NAME "${APP_NAME}"`))
  assert.ok(nsi.includes(`InstallDir "${DEFAULT_INSTALL_DIR}"`))
  assert.ok(nsi.includes('CreateShortcut "$SMPROGRAMS\\${APP_NAME}.lnk"'))
  assert.ok(nsi.includes(`!define UNINSTALL_GUID "${ELECTRON_UNINSTALL_GUID}"`))
  // DisplayIcon names Videorc.exe's own icon, which build.rs now embeds.
  assert.ok(
    nsi.includes(
      'WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\\${APP_EXECUTABLE},0"'
    )
  )
  const buildRs = fs.readFileSync(path.join(root, 'apps/videorc/build.rs'), 'utf8')
  assert.ok(buildRs.includes(`const WINDOWS_PRODUCT_NAME: &str = "${PRODUCT_NAME}";`))
  assert.ok(buildRs.includes('1 ICON "{icon}"'))
  assert.ok(buildRs.includes('../desktop/build-resources/icon.ico'))
})

test('W118: the program the firewall asks about names Videorc and its publisher', () => {
  // The backend listens for Phone remote, so Windows shows its own version
  // details, not Videorc.exe's and not the signature's.
  const buildRs = fs.readFileSync(path.join(root, 'crates/videorc-backend/build.rs'), 'utf8')
  assert.ok(buildRs.includes(`const WINDOWS_PRODUCT_NAME: &str = "${PRODUCT_NAME}";`))
  assert.ok(buildRs.includes(`const WINDOWS_COMPANY_NAME: &str = "${PUBLISHER}";`))
  assert.ok(buildRs.includes('VALUE "CompanyName", "{WINDOWS_COMPANY_NAME}"'))
  assert.ok(buildRs.includes('VALUE "FileDescription", "{WINDOWS_PRODUCT_NAME}"'))
  assert.ok(buildRs.includes('compile_for(&script, ["videorc-backend"]'))
})

test('W199: the uninstaller generator writes the uninstaller and quits, with no payload', () => {
  const nsi = renderMode({ mode: 'generate', outFile: UNINSTALLER_OUT })
  assert.deepEqual(checkNsisScriptTokens(nsi), [])
  assert.ok(nsi.includes(`!define UNINSTALLER_OUT_FILE "${UNINSTALLER_OUT.replaceAll('$', '$$')}"`))
  assert.ok(nsi.includes('SilentInstall silent'))
  const onInit = nsi.slice(
    nsi.indexOf('Function .onInit'),
    nsi.indexOf('FunctionEnd', nsi.indexOf('Function .onInit'))
  )
  assert.ok(onInit.includes('WriteUninstaller "${UNINSTALLER_OUT_FILE}"'))
  assert.ok(onInit.includes('SetErrorLevel 1'))
  // Quit alone exits 2 ("aborted by script"); the signing job requires 0.
  const setZero = onInit.indexOf('SetErrorLevel 0')
  assert.ok(setZero > 0 && setZero < onInit.lastIndexOf('\n  Quit'))
  assert.ok(onInit.trimEnd().endsWith('Quit'))
  assert.equal((nsi.match(/Function \.onInit/g) ?? []).length, 1)
  // No app payload, no install-time registry writes: only the uninstaller's code.
  assert.equal(nsi.includes('File /r'), false)
  assert.equal(nsi.includes('Section "Install"'), false)
  assert.ok(nsi.includes('Section "Uninstall"'))
  assert.ok(nsi.includes('!insertmacro MUI_UNPAGE_CONFIRM'))
  assert.ok(nsi.includes('DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"'))
})

test('W199: the prebuilt installer carries the signed uninstaller and compiles no uninstaller of its own', () => {
  const nsi = renderMode({ mode: 'prebuilt', file: UNINSTALLER_OUT })
  assert.deepEqual(checkNsisScriptTokens(nsi), [])
  assert.ok(nsi.includes(`!define SIGNED_UNINSTALLER "${UNINSTALLER_OUT}"`))
  assert.equal(nsi.includes('WriteUninstaller'), false)
  assert.equal(nsi.includes('Section "Uninstall"'), false)
  assert.equal(nsi.includes('Function un.onInit'), false)
  assert.equal(nsi.includes('MUI_UNPAGE'), false)
  assert.equal(nsi.includes('SilentInstall silent'), false)
  const installSection = nsi.slice(
    nsi.indexOf('Section "Install"'),
    nsi.indexOf('SectionEnd', nsi.indexOf('Section "Install"'))
  )
  const fileCopy = installSection.indexOf('File /r "${STAGING_DIR}\\*.*"')
  const uninstaller = installSection.indexOf(
    `File "/oname=$INSTDIR\\${UPDATE_WORK_DIR}\\new\\\${UNINSTALLER_EXE}" "\${SIGNED_UNINSTALLER}"`
  )
  const errors = installSection.indexOf('${If} ${Errors}', uninstaller)
  const swap = installSection.indexOf('Call VideorcSwapIn', errors)
  const legacy = installSection.indexOf(`RMDir /r "$INSTDIR\\${LEGACY_ELECTRON_DIRS[0]}"`)
  assert.ok(fileCopy > 0 && uninstaller > fileCopy, 'the uninstaller is staged after the app files')
  assert.ok(errors > uninstaller && swap > errors, 'and checked before anything is swapped')
  assert.ok(legacy > swap, 'and nothing is deleted before the swap')
})

test('L10: install makes a desktop shortcut (an update keeps a deleted one deleted) and stamps the AUMID on it', () => {
  for (const nsi of [
    renderMode(undefined),
    renderMode({ mode: 'prebuilt', file: UNINSTALLER_OUT })
  ]) {
    assert.deepEqual(checkNsisScriptTokens(nsi), [])
    assert.equal(DESKTOP_SHORTCUT, '$DESKTOP\\${APP_NAME}.lnk')
    const installSection = nsi.slice(
      nsi.indexOf('Section "Install"'),
      nsi.indexOf('SectionEnd', nsi.indexOf('Section "Install"'))
    )
    const guard = installSection.indexOf('${If} $IsUpdatedRun != "1"')
    const keepKept = installSection.indexOf(`\${OrIf} \${FileExists} "${DESKTOP_SHORTCUT}"`)
    const create = installSection.indexOf(
      `CreateShortcut "${DESKTOP_SHORTCUT}" "$INSTDIR\\\${APP_EXECUTABLE}" "" "$INSTDIR\\resources\\icon.ico" 0`
    )
    const append = installSection.indexOf(`StrCpy $R2 "$R2|${DESKTOP_SHORTCUT}"`)
    const end = installSection.indexOf('${EndIf}', create)
    const stampEnv = installSection.indexOf(
      'SetEnvironmentVariableW(w "VIDEORC_SHORTCUT_PATH", w "$R2")'
    )
    const stamp = installSection.indexOf('-EncodedCommand ${STAMP_AUMID_ENC}')
    assert.ok(guard > 0, 'a fresh install always makes it')
    assert.ok(keepKept > guard && create > keepKept, 'an update only refreshes a kept one')
    assert.ok(append > create && end > append, 'the desktop shortcut joins the AUMID list')
    assert.ok(stampEnv > end && stamp > stampEnv, 'both shortcuts are stamped after they exist')
    assert.ok(
      installSection.indexOf('StrCpy $R2 "$SMPROGRAMS\\${APP_NAME}.lnk"') < guard,
      'the Start Menu shortcut is always stamped'
    )
  }
  // The stamp script takes the `|`-separated list.
  const encoded = renderMode(undefined).match(/!define STAMP_AUMID_ENC "([^"]+)"/)[1]
  const stampPs = Buffer.from(encoded, 'base64').toString('utf16le')
  assert.ok(stampPs.includes("$env:VIDEORC_SHORTCUT_PATH -split '\\|'"))
  assert.ok(stampPs.includes('[VideorcShortcutAumid]::Set($lnk, $env:VIDEORC_APP_USER_MODEL_ID)'))
})

test("L10: uninstall removes this install's WER helper values, never the shared key", () => {
  const werModule = fs.readFileSync(
    path.join(root, 'crates/videorc-wer-helper/src/windows_module.rs'),
    'utf8'
  )
  const rustKey = werModule.match(/const HELPER_MODULES_KEY: PCWSTR =\s*w!\("([^"]+)"\)/)?.[1]
  assert.equal(rustKey?.replaceAll('\\\\', '\\'), WER_HELPER_MODULES_KEY)
  const backend = fs.readFileSync(
    path.join(root, 'crates/videorc-backend/src/windows_crash_dump.rs'),
    'utf8'
  )
  // The backend lists the helper beside its own executable: `$INSTDIR\videorc_wer_helper.dll`.
  assert.ok(backend.includes('exe.with_file_name(videorc_wer_helper::HELPER_DLL_NAME)'))
  for (const nsi of [
    renderMode(undefined),
    renderMode({ mode: 'generate', outFile: UNINSTALLER_OUT })
  ]) {
    assert.deepEqual(checkNsisScriptTokens(nsi), [])
    assert.ok(nsi.includes(`!define WER_HELPER_MODULES_KEY "${WER_HELPER_MODULES_KEY}"`))
    const uninstallSection = nsi.slice(nsi.indexOf('Section "Uninstall"'))
    assert.ok(
      uninstallSection.includes(
        `DeleteRegValue HKCU "\${WER_HELPER_MODULES_KEY}" "$INSTDIR\\${WER_HELPER}"`
      )
    )
    assert.ok(
      uninstallSection.includes(
        `DeleteRegValue HKCU "\${WER_HELPER_MODULES_KEY}" "$INSTDIR\\resources\\${WER_HELPER}"`
      )
    )
    assert.equal(uninstallSection.includes('DeleteRegKey HKCU "${WER_HELPER_MODULES_KEY}"'), false)
    assert.ok(uninstallSection.includes(`Delete "${DESKTOP_SHORTCUT}"`))
    // The install never writes the WER value: the backend does at run time.
    const installSection = nsi.includes('Section "Install"')
      ? nsi.slice(nsi.indexOf('Section "Install"'), nsi.indexOf('Section "Uninstall"'))
      : ''
    assert.equal(installSection.includes('WER_HELPER_MODULES_KEY'), false)
  }
})

test('toasts: install writes the AUMID name and Videorc icon before any toast; uninstall removes them', () => {
  // The same key, value names and words as the app's start-up repair and GPUI.
  const identity = fs.readFileSync(
    path.join(root, 'crates/videorc-app-core/src/desktop/windows_toast_identity.rs'),
    'utf8'
  )
  const rustConst = (name) =>
    identity.match(new RegExp(`pub const ${name}: &str = r?"([^"]+)"`))?.[1]
  assert.equal(`${rustConst('AUMID_KEY_PARENT')}\\${APP_ID}`, AUMID_REG_KEY)
  assert.equal(AUMID_REG_KEY, `Software\\Classes\\AppUserModelId\\${APP_ID}`)
  assert.equal(rustConst('DISPLAY_NAME_VALUE'), 'DisplayName')
  assert.equal(rustConst('ICON_URI_VALUE'), 'IconUri')
  assert.equal(rustConst('DISPLAY_NAME'), TOAST_DISPLAY_NAME)
  assert.equal(`resources\\${rustConst('ICON_IN_RESOURCES')}`, TOAST_ICON)
  const main = fs.readFileSync(path.join(root, 'apps/videorc/src/main.rs'), 'utf8')
  assert.ok(main.includes(`const APP_ID: &str = "${APP_ID}";`))
  assert.ok(main.includes(`cx.set_app_identity(APP_ID, "${TOAST_DISPLAY_NAME}");`))
  assert.ok(main.includes('platform::windows::ensure_toast_identity(APP_ID);'))
  // Toasts and the product both say Videorc, never a track name.
  assert.equal(TOAST_DISPLAY_NAME, PRODUCT_NAME)

  // The icon the IconUri names is a required file of the package. The real
  // root, not '/repo': on Windows path.join turns '/repo' into '\repo', and a
  // string replace back to the checkout would miss it.
  const icon = bundleCopies({
    root,
    binaries: '/build',
    bridge: '/build/bridge',
    werHelper: '/build/wer',
    ffmpeg: '/ffmpeg'
  }).find((copy) => copy.to === TOAST_ICON.replaceAll('\\', '/'))
  assert.equal(icon?.required, true)
  assert.ok(fs.existsSync(icon.from), icon.from)

  for (const nsi of [
    renderMode(undefined),
    renderMode({ mode: 'generate', outFile: UNINSTALLER_OUT })
  ]) {
    assert.deepEqual(checkNsisScriptTokens(nsi), [])
    assert.ok(nsi.includes(`!define AUMID_REG_KEY "${AUMID_REG_KEY}"`))
    const uninstallSection = nsi.slice(nsi.indexOf('Section "Uninstall"'))
    assert.ok(uninstallSection.includes('DeleteRegKey HKCU "${AUMID_REG_KEY}"'))
  }

  const nsi = renderMode(undefined)
  const installSection = nsi.slice(
    nsi.indexOf('Section "Install"'),
    nsi.indexOf('Section "Uninstall"')
  )
  const name = `WriteRegStr HKCU "\${AUMID_REG_KEY}" "DisplayName" "${TOAST_DISPLAY_NAME}"`
  const iconUri = `WriteRegStr HKCU "\${AUMID_REG_KEY}" "IconUri" "$INSTDIR\\${TOAST_ICON}"`
  assert.ok(installSection.includes(name))
  assert.ok(installSection.includes(iconUri))
  // Only after the files (the icon among them) are in place, and before a
  // silent update relaunches the app.
  assert.ok(installSection.indexOf('File /r') < installSection.indexOf(iconUri))
  assert.ok(installSection.indexOf(iconUri) < installSection.indexOf('Exec \'"$INSTDIR'))

  // The signed-uninstaller installer still writes it, and compiles no uninstall section.
  const prebuilt = renderMode({ mode: 'prebuilt', file: UNINSTALLER_OUT })
  assert.ok(prebuilt.includes(name))
  assert.ok(prebuilt.includes(iconUri))
})

test('W199: the uninstaller modes refuse an unknown mode or a missing path', () => {
  assert.throws(() => renderMode({ mode: 'sign' }), /unknown uninstaller mode "sign"/)
  assert.throws(
    () => renderMode({ mode: 'generate' }),
    /uninstaller\.outFile must be a non-empty string/
  )
  assert.throws(
    () => renderMode({ mode: 'prebuilt', file: '' }),
    /uninstaller\.file must be a non-empty string/
  )
  assert.throws(() => renderMode({ mode: 'prebuilt', file: 'C:\\a\nb' }), /control characters/)
  assert.equal(renderMode(undefined).includes('uninstaller: write'), true)
})

test('W199: the two-pass paths and the binaries the PE check holds to the static CRT', () => {
  assert.equal(UNINSTALLER_DIR, 'uninstaller')
  assert.equal(UNINSTALLER_EXE, 'Uninstall Videorc.exe')
  assert.equal(UNINSTALLER_GENERATOR_NSI, 'uninstaller-generator.nsi')
  assert.equal(UNINSTALLER_GENERATOR_EXE, 'uninstaller-generator.exe')
  assert.deepEqual(OWN_BINARIES, [EXECUTABLE, BACKEND, BRIDGE, WER_HELPER])
  const config = fs.readFileSync(path.join(root, '.cargo/config.toml'), 'utf8')
  assert.match(
    config,
    /\[target\.x86_64-pc-windows-msvc\]\nrustflags = \["-C", "target-feature=\+crt-static"\]/
  )
  const packageScript = fs.readFileSync(path.join(root, 'scripts/package-gpui-windows.mjs'), 'utf8')
  assert.ok(packageScript.includes('checkStagedPeFiles('))
  assert.ok(
    packageScript.indexOf('checkStagedPeFiles(') <
      packageScript.indexOf('renameWhenFree(partial, stageDir)'),
    'the check runs before the staging folder is published'
  )
  const main = fs.readFileSync(path.join(root, 'apps/videorc/src/main.rs'), 'utf8')
  assert.ok(
    main.includes(
      '#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]'
    )
  )
})

test('formatLatestYml produces a canonical single-installer Windows feed', () => {
  const yml = formatLatestYml({
    version: '0.39.0',
    filename: 'Videorc-0.39.0-win-x64.exe',
    sha512:
      'QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQQ==',
    size: 12345678,
    releaseDate: '2026-11-28T18:00:00.000Z'
  })
  const parsed = parseWindowsUpdateFeed(yml)
  assert.equal(parsed.version, '0.39.0')
  assert.equal(parsed.path, 'Videorc-0.39.0-win-x64.exe')
  assert.equal(parsed.files[0].size, 12345678)
})

test('the GPUI installer deletes the Windows Electron bridge marker (Windows gaps B3)', () => {
  assert.ok(LEGACY_ELECTRON_FILES.includes('resources\\bridge-to-gpui'))
})

test('NSIS uses solid LZMA with a 32 MiB dictionary (plan 280)', () => {
  const nsi = renderMode(undefined)
  const compIdx = nsi.indexOf('SetCompressor /SOLID lzma')
  const dictIdx = nsi.indexOf('SetCompressorDictSize 32')
  assert.ok(compIdx > 0, 'missing SetCompressor /SOLID lzma')
  assert.ok(dictIdx > compIdx, 'SetCompressorDictSize 32 must follow SetCompressor /SOLID lzma')
})

test('the staged folder waits for a file Windows still holds, but not for ever', () => {
  const refused = (code) => Object.assign(new Error(code), { code })
  const run = (answers, tries) => {
    const seen = { renames: 0, pauses: 0 }
    const rename = (from, to) => {
      assert.deepEqual([from, to], ['from', 'to'])
      const answer = answers[Math.min(seen.renames, answers.length - 1)]
      seen.renames += 1
      if (answer) throw refused(answer)
    }
    try {
      renameWhenFree('from', 'to', { rename, pause: () => (seen.pauses += 1), tries })
    } catch (error) {
      seen.error = error.code
    }
    return seen
  }
  assert.deepEqual(run(['EPERM', 'EBUSY', 'EACCES', null]), { renames: 4, pauses: 3 })
  assert.deepEqual(run(['EPERM'], 3), { renames: 3, pauses: 2, error: 'EPERM' })
  assert.deepEqual(run(['ENOENT']), { renames: 1, pauses: 0, error: 'ENOENT' })
})
