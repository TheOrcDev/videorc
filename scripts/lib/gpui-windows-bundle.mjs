// Plan 260 WC-4.2: the GPUI app's Windows staging tree and NSIS installer,
// unsigned, for local builds and upgrade-over-Electron testing.
//
// The layout mirrors where the GPUI app and backend look at run time on Windows:
// - `$INSTDIR\Videorc.exe`: the GPUI app. `videorc-backend.exe`,
//   `videorc-mcp.exe` and `videorc_wer_helper.dll` sit beside it: `main.rs`
//   finds the backend beside `Videorc.exe`, takes the bridge folder from the
//   backend's folder, and `windows_crash_dump.rs` loads `videorc_wer_helper.dll`
//   beside `videorc-backend.exe`.
// - `$INSTDIR\resources\`: electron-builder's `extraResources` under the same
//   names (`apps/desktop/electron-builder.yml`), which
//   `videorc_app_core::bundled::packaged_resources_dir` recognises by
//   `background-assets\bundled`, the bundled FFmpeg the backend is pointed at
//   (`VIDEORC_BUNDLED_FFMPEG_PATH`), `icon.ico`, and `version.txt` (read by
//   the Windows updater and Settings -> About).
// - NSIS installer: per-user (`$LOCALAPPDATA\Programs\Videorc`, `perMachine: false`,
//   assisted directory picker, `/S` silent update mode with `/UPDATED` and `/LAUNCH`),
//   reusing Electron's exact HKCU Uninstall GUID (`dc132180-0846-56c7-9bcd-5739e177950a`),
//   AppUserModelID (`dev.theorcdev.videorc`), Start Menu shortcut, and `videorc://`
//   protocol registration. It also registers the AppUserModelID's toast identity
//   (`AUMID_REG_KEY`: `DisplayName` and the `IconUri` of Videorc's icon), which
//   the uninstaller removes.
//   Safety guarantees:
//   - `.onVerifyInstDir` (and `.onInit` registry validation + install/uninstall guards)
//     refuses drive roots, home/AppData/Windows/Program Files roots, and any non-empty
//     folder that lacks `Videorc.exe` and `Uninstall Videorc.exe`.
//   - Scoped process termination runs ONLY when `$INSTDIR\Videorc.exe` exists.
//   - Stage-then-swap (WC-4.3, the way back): writes the new files and uninstaller into
//     `$INSTDIR\.videorc-update\new` FIRST (a write error aborts with the installed version
//     untouched), then renames each top-level item into place, the installed one into
//     `previous\`; a failed rename puts every item back. Stale Electron-only payloads are
//     deleted and the Uninstall registry updated ONLY after the swap succeeded.
//   - Never touches user data in `%APPDATA%\Videorc` or `%LOCALAPPDATA%\Videorc`.
//
// Signing, promotion and release workflows are NOT here: those remain the owner's.

import fs from 'node:fs'
import path from 'node:path'

import { BRIDGE_MARKER_FILE_NAME } from './gpui-bridge-version.mjs'
import { matchesFilter } from './gpui-macos-bundle.mjs'

export { matchesFilter }

export const APP_NAME = 'Videorc'
/**
 * What the installer and Settings -> Apps call the product: plain Videorc, as
 * on macOS and Linux. #3167 named it "Videorc Alpha" while Windows was an
 * Alpha; the GPUI Windows app ships as a Beta from 0.39.7, and Settings >
 * About's track badge (`release_track_label`) carries the track. Display
 * text only (the wizard title, branding, the installer's ProductName and
 * FileDescription, the Uninstall DisplayName): the
 * install folder, the Start menu shortcut, the executable, the
 * AppUserModelID and the Uninstall GUID keep `APP_NAME`'s identity, so a
 * later update replaces this install.
 */
export const PRODUCT_NAME = APP_NAME
export const APP_ID = 'dev.theorcdev.videorc'
export const PUBLISHER = 'TheOrcDev'
export const URL_SCHEME = 'videorc'
export const EXECUTABLE = 'Videorc.exe'
export const BACKEND = 'videorc-backend.exe'
export const BRIDGE = 'videorc-mcp.exe'
export const WER_HELPER = 'videorc_wer_helper.dll'
/**
 * Where the backend lists the WER helper for Windows Error Reporting
 * (`HELPER_MODULES_KEY`, `crates/videorc-wer-helper/src/windows_module.rs`),
 * under HKCU: a value named by the DLL's full path. The uninstaller removes
 * this install's values (gap L10), never the key.
 */
export const WER_HELPER_MODULES_KEY =
  'Software\\Microsoft\\Windows\\Windows Error Reporting\\RuntimeExceptionHelperModules'
/**
 * The toast identity of an unpackaged app (`HKCU`): the name and icon Windows
 * shows on every toast. GPUI writes only `DisplayName`, and only just before
 * the first toast (`gpui-pre-windows` `register_app_user_model_id`); the
 * installer writes it whole, so the first toast already has it, with
 * Videorc's icon. The app repairs it at start-up for an older install
 * (`videorc_app_core::desktop::windows_toast_identity`, same names).
 */
export const AUMID_REG_KEY = `Software\\Classes\\AppUserModelId\\${APP_ID}`
/** What toasts call the app: GPUI's `set_app_identity` name. */
export const TOAST_DISPLAY_NAME = APP_NAME
/** The toast icon, relative to the install (a 256 px PNG `bundleCopies` ships). */
export const TOAST_ICON = 'resources\\videorc-logo.png'
/** The desktop shortcut, as Electron's installer made one (gap L10). */
export const DESKTOP_SHORTCUT = '$DESKTOP\\${APP_NAME}.lnk'
export const UNINSTALLER_EXE = 'Uninstall Videorc.exe'
export const VERSION_FILE = 'resources/version.txt'
export const STAGE_DIR = 'win-unpacked'
/**
 * Two-pass uninstaller (W199: it shipped unsigned). The pinned NSIS 3.0.4.1
 * has no `!uninstfinalize`, so, as electron-builder does: a generator built
 * from the same script writes `Uninstall Videorc.exe` here and quits, the
 * file is signed, and the installer then carries that signed copy.
 */
export const UNINSTALLER_DIR = 'uninstaller'
export const UNINSTALLER_GENERATOR_NSI = 'uninstaller-generator.nsi'
export const UNINSTALLER_GENERATOR_EXE = 'uninstaller-generator.exe'
/** How long the uninstaller generator may run before the package gives up on it (it takes about a second). */
export const UNINSTALLER_GENERATOR_TIMEOUT_MS = 60_000
/**
 * The Rust binaries Videorc builds for the package. Each links the C runtime
 * statically (`.cargo/config.toml`), so none may import the Visual C++
 * runtime or the UCRT API sets (`windows-pe-imports.mjs`, W199).
 */
export const OWN_BINARIES = [EXECUTABLE, BACKEND, BRIDGE, WER_HELPER]

/**
 * Exact electron-builder NSIS uninstall GUID for `appId: dev.theorcdev.videorc`
 * (`UUID.v5('dev.theorcdev.videorc', '50e065bc-3134-11e6-9bab-38c9862bdaf3')`).
 * Reusing this key makes an in-place upgrade over Electron replace the existing
 * Apps & Features entry cleanly instead of leaving duplicate Videorc entries.
 */
export const ELECTRON_UNINSTALL_GUID = 'dc132180-0846-56c7-9bcd-5739e177950a'
export const UNINSTALL_REG_KEY = `Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${ELECTRON_UNINSTALL_GUID}`
export const INSTALL_REG_KEY = `Software\\${ELECTRON_UNINSTALL_GUID}`
export const URL_SCHEME_REG_KEY = `Software\\Classes\\${URL_SCHEME}`
export const DEFAULT_INSTALL_DIR = `$LOCALAPPDATA\\Programs\\${APP_NAME}`

/**
 * Electron-only files and folders removed from `$INSTDIR` AFTER new GPUI files
 * and uninstaller have been written without error.
 */
export const LEGACY_ELECTRON_DIRS = ['locales', 'swiftshader', 'resources\\app.asar.unpacked']

export const LEGACY_ELECTRON_FILES = [
  'resources\\app.asar',
  'resources\\app-update.yml',
  // Windows gaps B3: the Windows Electron bridge build's marker. The GPUI app
  // never reads it; left behind it is an Electron file in a GPUI install.
  `resources\\${BRIDGE_MARKER_FILE_NAME}`,
  'resources\\elevate.exe',
  'resources\\videorc-backend.exe',
  'resources\\videorc-mcp.exe',
  'resources\\videorc_wer_helper.dll',
  'chrome_100_percent.pak',
  'chrome_200_percent.pak',
  'resources.pak',
  'icudtl.dat',
  'v8_context_snapshot.bin',
  'snapshot_blob.bin',
  'vk_swiftshader_icd.json',
  'd3dcompiler_47.dll',
  // Chromium's DirectX shader compiler (Electron 0.37 and later ship both).
  'dxcompiler.dll',
  'dxil.dll',
  'ffmpeg.dll',
  'libEGL.dll',
  'libGLESv2.dll',
  'vk_swiftshader.dll',
  'vulkan-1.dll',
  'LICENSE.electron.txt',
  'LICENSES.chromium.html',
  'uninstallerIcon.ico'
]

/**
 * Plan 260 WC-4.3 (gap B7), the way back: an update never writes over the
 * installed version. The installer stages the new files in this folder inside
 * `$INSTDIR` (`new\`), then swaps each top-level item in by renaming, moving
 * the installed one into `previous\`. A rename that fails (a file held open,
 * say) puts every item back, so the installed version stays runnable; a
 * staging write that fails (a full disk) never touched it. Renames inside
 * one folder need no free space and no write access to the parent folder.
 */
export const UPDATE_WORK_DIR = '.videorc-update'

/**
 * Every top-level item an install holds, in swap order. `Videorc.exe` goes
 * first and the uninstaller last, so a swap cut short (power loss) always
 * leaves one of the two in `$INSTDIR` and `ValidateInstallDirCandidate` still
 * accepts the folder for the next run's recovery. `resources` (with
 * `version.txt`) goes after the binaries: a half-swapped install then reads
 * as the old version, so the app offers the update again and the installer's
 * recovery puts the old version back before installing.
 */
export const UPDATE_SWAP_ITEMS = Object.freeze([
  EXECUTABLE,
  BACKEND,
  BRIDGE,
  WER_HELPER,
  'resources',
  UNINSTALLER_EXE
])

/**
 * How a silent update run ends (its exit code). 2 is NSIS's own "aborted by
 * script" (a refused folder, another setup running).
 */
export const UPDATE_EXIT_CODES = Object.freeze({
  installed: 0,
  /** Writing the new files failed; the installed version was never touched. */
  stagingFailed: 3,
  /** A swap step failed and every item was put back: the installed version runs. */
  restored: 4,
  /** Putting an item back failed too: the next run of the installer retries the restore first. */
  restoreIncomplete: 5
})

/**
 * What a kept version leaves for the app under `INSTALL_REG_KEY` (W118): the
 * app has quit when the installer ends, so it cannot see the exit code. The
 * app reads both at its next launch, says what happened and removes them
 * (`failed_update` in `crates/videorc-updater/src/windows_install.rs`, same
 * names); an update that installs removes them too.
 */
export const UPDATE_FAILURE_CODE_VALUE = 'UpdateFailureCode'
export const UPDATE_FAILURE_VERSION_VALUE = 'UpdateFailureVersion'

/**
 * Top-level entries of a staging folder the update swap would not carry: the
 * swap moves only `UPDATE_SWAP_ITEMS`, so anything else staged would be
 * dropped with the work folder. The packager refuses such a folder.
 */
export function unswappedStagedEntries(entries) {
  const known = new Set(UPDATE_SWAP_ITEMS.map((name) => name.toLowerCase()))
  return entries.filter((name) => !known.has(name.toLowerCase())).sort()
}

/** Protected roots that `.onVerifyInstDir` and registry lookup always refuse. */
export const PROTECTED_INSTALL_ROOTS = [
  '$PROFILE',
  '$APPDATA',
  '$APPDATA\\Videorc',
  '$LOCALAPPDATA',
  '$LOCALAPPDATA\\Videorc',
  '$LOCALAPPDATA\\Programs',
  '$WINDIR',
  '$SYSDIR',
  '$PROGRAMFILES',
  '$PROGRAMFILES32',
  '$PROGRAMFILES64',
  '$DESKTOP',
  '$DOCUMENTS',
  '$TEMP'
]

/** A release version as the Windows package and NSIS installer state it. */
export function isWindowsVersion(version) {
  return typeof version === 'string' && /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version)
}

/** Windows installer filename matching `windows-alpha-release.mjs` & `latest.yml`. */
export function windowsInstallerFilename(version) {
  if (!isWindowsVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  return `${APP_NAME}-${version}-win-x64.exe`
}

/** Four-part numeric version required by NSIS `VIProductVersion` (`X.Y.Z.0`). */
export function windowsViProductVersion(version) {
  if (!isWindowsVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  const [numeric] = version.split('-', 1)
  return `${numeric}.0`
}

/**
 * Checks the PE DOS (`MZ`) + NT (`PE\0\0`) signature so a macOS/Linux binary
 * can never slip into a Windows package.
 */
export function isWindowsPe(file) {
  const handle = fs.openSync(file, 'r')
  try {
    const stat = fs.fstatSync(handle)
    if (stat.size < 64) return false
    const dos = Buffer.alloc(64)
    fs.readSync(handle, dos, 0, 64, 0)
    if (dos[0] !== 0x4d || dos[1] !== 0x5a) return false
    const peOffset = dos.readUInt32LE(0x3c)
    if (peOffset < 64 || peOffset + 4 > stat.size) return false
    const sig = Buffer.alloc(4)
    fs.readSync(handle, sig, 0, 4, peOffset)
    return sig[0] === 0x50 && sig[1] === 0x45 && sig[2] === 0x00 && sig[3] === 0x00
  } finally {
    fs.closeSync(handle)
  }
}

/**
 * The FFmpeg files every GPUI Windows package must carry, relative to the
 * bundled FFmpeg folder (`resources/ffmpeg` in the install): the encoder and
 * prober the backend runs (ffmpeg.rs resolves ffprobe beside ffmpeg), the
 * DirectShow capture worker, and the license the GPL build ships under.
 */
export const FFMPEG_DIR = 'resources/ffmpeg'
export const FFMPEG_REQUIRED_FILES = Object.freeze([
  'bin/ffmpeg.exe',
  'bin/ffprobe.exe',
  'bin/ffmpeg-capture.exe',
  'LICENSE.txt'
])

/**
 * What goes into the Windows staging directory, as copies from the checkout
 * and the binaries folder. Each entry: `from` (absolute), `to` (relative to
 * the install root), `files` (glob patterns under `from`, for a folder),
 * `required`, and for a folder `requiredFiles` (each must be among the files
 * copied, not just one of them).
 */
export function bundleCopies({ root, binaries, bridge, werHelper, ffmpeg }) {
  const desktop = path.join(root, 'apps/desktop')
  return [
    { from: path.join(binaries, EXECUTABLE), to: EXECUTABLE, required: true },
    { from: path.join(binaries, BACKEND), to: BACKEND, required: true },
    { from: bridge, to: BRIDGE, required: false },
    { from: werHelper, to: WER_HELPER, required: false },
    {
      from: path.join(desktop, 'build-resources/icon.ico'),
      to: 'resources/icon.ico',
      required: true
    },
    {
      from: path.join(desktop, 'src/renderer/src/assets/videorc-logo.png'),
      to: 'resources/videorc-logo.png',
      required: true
    },
    {
      from: path.join(desktop, 'src/renderer/src/assets/backgrounds'),
      to: 'resources/background-assets/bundled',
      files: ['*.webp', 'room-*.json', 'room-*.mp4'],
      required: true
    },
    {
      from: path.join(desktop, 'resources/buddy'),
      to: 'resources/buddy-assets/bundled',
      files: ['**'],
      exclude: ['.gitkeep', 'README.md'],
      required: true
    },
    {
      from: path.join(desktop, 'resources/sounds/starter'),
      to: 'resources/sounds/starter',
      files: ['*.ogg', 'manifest.json', 'LICENSES.md'],
      required: true
    },
    {
      from: path.join(root, 'licenses/rnnoise-rs'),
      to: 'resources/licenses/rnnoise-rs',
      files: ['LICENSE.txt', 'UPSTREAM-NOTICES.txt', 'SOURCE.txt'],
      required: true
    },
    {
      from: ffmpeg,
      to: 'resources/ffmpeg',
      files: [
        'bin/ffmpeg.exe',
        'bin/ffprobe.exe',
        'bin/ffmpeg-capture.exe',
        'capture/**',
        'LICENSE.txt',
        'NOTICE.txt',
        'SOURCE.txt',
        'BUILD-CONFIG.txt',
        'licenses/**',
        'source-patches/**'
      ],
      // Gaps B6: without FFmpeg the app cannot record, probe or repair a
      // take, so a package without it is refused, file by file.
      required: true,
      requiredFiles: FFMPEG_REQUIRED_FILES
    }
  ]
}

/** Escapes a string literal for an NSIS double-quoted directive. */
function escapeNsisLiteral(value, label) {
  if (typeof value !== 'string' || value.length === 0) {
    throw new Error(`${label} must be a non-empty string`)
  }
  if (/[\r\n\0]/.test(value)) {
    throw new Error(`${label} cannot contain control characters`)
  }
  return value.replaceAll('$', () => '$$').replaceAll('"', () => '$\\"')
}

/** Formats a canonical single-installer Windows `latest.yml` for local updater tests. */
export function formatLatestYml({ version, filename, sha512, size, releaseDate }) {
  if (!isWindowsVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  if (!Number.isSafeInteger(size) || size <= 0) {
    throw new Error(`size must be a positive integer, got ${size}`)
  }
  return [
    `version: ${version}`,
    'files:',
    `  - url: ${filename}`,
    `    sha512: ${sha512}`,
    `    size: ${size}`,
    `path: ${filename}`,
    `sha512: ${sha512}`,
    `releaseDate: '${releaseDate}'`,
    ''
  ].join('\n')
}

const UPDATE_WORK = `$INSTDIR\\${UPDATE_WORK_DIR}`
const UPDATE_NEW = `${UPDATE_WORK}\\new`
const UPDATE_PREVIOUS = `${UPDATE_WORK}\\previous`
const UPDATE_PLACING = `${UPDATE_WORK}\\placing`
const UPDATE_DISCARD = `${UPDATE_WORK}\\discard`
const UPDATE_DONE = `${UPDATE_WORK}\\done`
/**
 * Made once every item is in place: from then on the work folder holds only
 * leftovers, and nothing in it ever goes back over the new version.
 */
const UPDATE_SWAPPED = `${UPDATE_WORK}\\swapped`

/**
 * The installer's swap functions (WC-4.3): renames inside `$INSTDIR`, and
 * marks made with `CreateDirectory`. Kept to a small set of instructions
 * (`Rename`, `CreateDirectory`, `RMDir`, `StrCpy`, `ClearErrors`, `Goto`,
 * `Call`, LogicLib `${If}`/`${IfNot}` on `${Errors}`, `${FileExists}` and a
 * variable) so `gpui-windows-update-swap.test.mjs` runs the exact text
 * against a model folder, failing and cutting off every step in turn.
 *
 * Two marks keep the way back exact from what is on disk alone:
 * - `placing\<item>`, made after the installed item went into `previous\`
 *   and before the new one is renamed in: while it stands, `$INSTDIR\<item>`
 *   is the new one (also an item only the new version has) or nothing.
 * - `swapped`, made after the last item: the swap finished.
 *
 * - `VideorcSwapIn`: per item staged in `new\`, the installed one into
 *   `previous\`, the `placing` mark, the new one into place; stops at the
 *   first failure, and ends with the `swapped` mark.
 * - `VideorcRestorePrevious`: per item, last first: a marked item standing
 *   in `$INSTDIR` goes into `discard\`, then its mark goes, then the item in
 *   `previous\` comes back. Each step is safe to repeat, so a restore cut
 *   off half-way is finished by the next run.
 * - `VideorcRecoverInterruptedUpdate`: at the start of a run. With the
 *   `swapped` mark, nothing goes back; without it, a `previous\` folder is a
 *   swap that was cut off, and the old version is restored.
 * - `VideorcClearWork`: `previous\` first; the rest (the `swapped` mark with
 *   it) only once `previous\` is gone, so leftovers of a finished swap can
 *   never read as a cut-off one.
 *
 * `$SwapFailed` or `$RestoreFailed` is "1" after a step that failed.
 */
export function renderUpdateSwapFunctions(items = UPDATE_SWAP_ITEMS) {
  const reversed = items.map((name, index) => ({ name, index })).reverse()
  const failSwap = ['      StrCpy $SwapFailed "1"', '      Goto videorc_swap_done']
  return [
    'Var SwapFailed',
    'Var RestoreFailed',
    '',
    'Function VideorcSwapIn',
    '  StrCpy $SwapFailed "0"',
    '  ClearErrors',
    `  CreateDirectory "${UPDATE_PLACING}"`,
    '  ${If} ${Errors}',
    '    StrCpy $SwapFailed "1"',
    '    Goto videorc_swap_done',
    '  ${EndIf}',
    ...items.flatMap((name) => [
      `  \${If} \${FileExists} "${UPDATE_NEW}\\${name}"`,
      `    \${If} \${FileExists} "$INSTDIR\\${name}"`,
      '      ClearErrors',
      `      Rename "$INSTDIR\\${name}" "${UPDATE_PREVIOUS}\\${name}"`,
      '      ${If} ${Errors}',
      ...failSwap.map((line) => `  ${line}`),
      '      ${EndIf}',
      '    ${EndIf}',
      '    ClearErrors',
      `    CreateDirectory "${UPDATE_PLACING}\\${name}"`,
      '    ${If} ${Errors}',
      ...failSwap,
      '    ${EndIf}',
      '    ClearErrors',
      `    Rename "${UPDATE_NEW}\\${name}" "$INSTDIR\\${name}"`,
      '    ${If} ${Errors}',
      ...failSwap,
      '    ${EndIf}',
      '  ${EndIf}'
    ]),
    '  ClearErrors',
    `  CreateDirectory "${UPDATE_SWAPPED}"`,
    '  ${If} ${Errors}',
    '    StrCpy $SwapFailed "1"',
    '  ${EndIf}',
    '  videorc_swap_done:',
    'FunctionEnd',
    '',
    'Function VideorcRestorePrevious',
    '  StrCpy $RestoreFailed "0"',
    `  RMDir /r "${UPDATE_DISCARD}"`,
    `  CreateDirectory "${UPDATE_DISCARD}"`,
    ...reversed.flatMap(({ name, index }) => [
      `  \${If} \${FileExists} "${UPDATE_PLACING}\\${name}"`,
      `    \${If} \${FileExists} "$INSTDIR\\${name}"`,
      '      ClearErrors',
      `      Rename "$INSTDIR\\${name}" "${UPDATE_DISCARD}\\${name}"`,
      '      ${If} ${Errors}',
      '        StrCpy $RestoreFailed "1"',
      `        Goto videorc_restore_next_${index}`,
      '      ${EndIf}',
      '    ${EndIf}',
      '    ClearErrors',
      `    RMDir "${UPDATE_PLACING}\\${name}"`,
      '    ${If} ${Errors}',
      '      StrCpy $RestoreFailed "1"',
      `      Goto videorc_restore_next_${index}`,
      '    ${EndIf}',
      '  ${EndIf}',
      `  \${If} \${FileExists} "${UPDATE_PREVIOUS}\\${name}"`,
      `    \${If} \${FileExists} "$INSTDIR\\${name}"`,
      '      ; Unmarked and in place: not the new one. Leave both and say so.',
      '      StrCpy $RestoreFailed "1"',
      `      Goto videorc_restore_next_${index}`,
      '    ${EndIf}',
      '    ClearErrors',
      `    Rename "${UPDATE_PREVIOUS}\\${name}" "$INSTDIR\\${name}"`,
      '    ${If} ${Errors}',
      '      StrCpy $RestoreFailed "1"',
      '    ${EndIf}',
      '  ${EndIf}',
      `  videorc_restore_next_${index}:`
    ]),
    'FunctionEnd',
    '',
    'Function VideorcRecoverInterruptedUpdate',
    '  StrCpy $RestoreFailed "0"',
    `  \${If} \${FileExists} "${UPDATE_SWAPPED}"`,
    '    Goto videorc_recover_done',
    '  ${EndIf}',
    `  \${If} \${FileExists} "${UPDATE_PREVIOUS}"`,
    '    Call VideorcRestorePrevious',
    '  ${EndIf}',
    '  videorc_recover_done:',
    'FunctionEnd',
    '',
    'Function VideorcClearWork',
    `  RMDir /r "${UPDATE_PREVIOUS}"`,
    `  \${IfNot} \${FileExists} "${UPDATE_PREVIOUS}"`,
    `    RMDir /r "${UPDATE_WORK}"`,
    '  ${EndIf}',
    'FunctionEnd'
  ]
}

/** The UTF-8 byte order mark: without it makensis reads the script as ANSI (`Â©`). */
export const NSIS_SCRIPT_BOM = '\uFEFF'

/**
 * Generates a self-contained Unicode NSIS 3.x script that compiles with stock
 * `makensis` (no custom plugins). The text starts with a UTF-8 byte order
 * mark, so write it as UTF-8 unchanged.
 *
 * `uninstaller` picks how `Uninstall Videorc.exe` gets into the install:
 * - `{ mode: 'write' }` (default): the installer writes it (`WriteUninstaller`);
 *   it is unsigned. For local and CI builds that cannot run the generator.
 * - `{ mode: 'generate', outFile }`: an uninstaller generator. Running it
 *   (silent, no payload) writes the uninstaller to `outFile` and quits with
 *   exit code 0, or 1 when the write failed.
 * - `{ mode: 'prebuilt', file }`: the installer carries `file` (the
 *   generator's output, signed) instead of writing its own, and compiles no
 *   uninstaller code.
 */
export function renderNsisScript({
  version,
  stagingDir,
  outputExe,
  iconPath,
  publisher = PUBLISHER,
  productName = PRODUCT_NAME,
  uninstaller = { mode: 'write' },
  year = new Date().getUTCFullYear()
}) {
  if (!isWindowsVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  const mode = uninstaller?.mode
  if (!['write', 'generate', 'prebuilt'].includes(mode)) {
    throw new Error(`unknown uninstaller mode ${JSON.stringify(mode)}`)
  }
  const generate = mode === 'generate'
  const prebuilt = mode === 'prebuilt'
  const uninstallerDefine = generate
    ? `!define UNINSTALLER_OUT_FILE "${escapeNsisLiteral(uninstaller.outFile, 'uninstaller.outFile')}"`
    : prebuilt
      ? `!define SIGNED_UNINSTALLER "${escapeNsisLiteral(uninstaller.file, 'uninstaller.file')}"`
      : null
  const safeProductName = escapeNsisLiteral(productName, 'productName')
  const viVersion = windowsViProductVersion(version)
  const safeVersion = escapeNsisLiteral(version, 'version')
  const safeStagingDir = escapeNsisLiteral(stagingDir, 'stagingDir')
  const safeOutputExe = escapeNsisLiteral(outputExe, 'outputExe')
  const safeIconPath = escapeNsisLiteral(iconPath, 'iconPath')
  const safePublisher = escapeNsisLiteral(publisher, 'publisher')

  // PowerShell snippet invoked via nsExec with VIDEORC_INSTALL_DIR set in the
  // process environment (no path interpolation into command-line quotes).
  // Refuses to act unless Videorc.exe exists directly in VIDEORC_INSTALL_DIR,
  // and terminates ONLY processes whose ExecutablePath lives strictly under it.
  const stopProcessesPs = [
    "$ErrorActionPreference = 'SilentlyContinue'",
    'if ([string]::IsNullOrWhiteSpace($env:VIDEORC_INSTALL_DIR)) { exit 0 }',
    '$root = [System.IO.Path]::GetFullPath($env:VIDEORC_INSTALL_DIR).TrimEnd([char]92) + [char]92',
    "if (-not (Test-Path -LiteralPath (Join-Path $root 'Videorc.exe') -PathType Leaf)) { exit 0 }",
    '$procs = @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase) })',
    'foreach ($p in $procs) { $gp = Get-Process -Id $p.ProcessId; if ($gp) { $null = $gp.CloseMainWindow() } }',
    '$deadline = (Get-Date).AddSeconds(6)',
    'while ((Get-Date) -lt $deadline) { $alive = @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase) }); if ($alive.Count -eq 0) { break }; Start-Sleep -Milliseconds 250 }',
    '$left = @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase) })',
    'foreach ($p in $left) { Stop-Process -Id $p.ProcessId -Force }',
    'if ($left.Count -gt 0) { Start-Sleep -Milliseconds 500 }'
  ].join('; ')

  // Stamps System.AppUserModel.ID onto the Start Menu shortcut so Windows toast
  // notifications and taskbar grouping match Electron's `dev.theorcdev.videorc`.
  const stampAumidPs = [
    "$ErrorActionPreference = 'SilentlyContinue'",
    "$code = @'",
    'using System;',
    'using System.Runtime.InteropServices;',
    'public static class VideorcShortcutAumid {',
    '  [StructLayout(LayoutKind.Sequential, Pack = 4)]',
    '  public struct PROPERTYKEY { public Guid fmtid; public uint pid; }',
    '  [StructLayout(LayoutKind.Explicit)]',
    '  public struct PROPVARIANT { [FieldOffset(0)] public ushort vt; [FieldOffset(8)] public IntPtr ptr; }',
    '  [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]',
    '  public interface IPropertyStore {',
    '    uint GetCount(out uint cProps);',
    '    uint GetAt(uint iProp, out PROPERTYKEY pkey);',
    '    uint GetValue(ref PROPERTYKEY key, out PROPVARIANT pv);',
    '    uint SetValue(ref PROPERTYKEY key, ref PROPVARIANT pv);',
    '    uint Commit();',
    '  }',
    '  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]',
    '  static extern int SHGetPropertyStoreFromParsingName(string pszPath, IntPtr pbc, uint flags, ref Guid riid, out IPropertyStore ppv);',
    '  public static void Set(string lnkPath, string appId) {',
    '    Guid iid = new Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99");',
    '    IPropertyStore store;',
    '    if (SHGetPropertyStoreFromParsingName(lnkPath, IntPtr.Zero, 2, ref iid, out store) != 0 || store == null) return;',
    '    var key = new PROPERTYKEY { fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), pid = 5 };',
    '    var val = new PROPVARIANT { vt = 31, ptr = Marshal.StringToCoTaskMemUni(appId) };',
    '    try { store.SetValue(ref key, ref val); store.Commit(); }',
    '    finally { Marshal.FreeCoTaskMem(val.ptr); Marshal.ReleaseComObject(store); }',
    '  }',
    '}',
    "'@",
    'Add-Type -TypeDefinition $code',
    // One or more shortcuts, `|`-separated (a character no path holds): the
    // Start Menu's and, when the installer makes it, the desktop's.
    "foreach ($lnk in ($env:VIDEORC_SHORTCUT_PATH -split '\\|')) { if ($lnk) { [VideorcShortcutAumid]::Set($lnk, $env:VIDEORC_APP_USER_MODEL_ID) } }"
  ].join('\n')

  const stampAumidBase64 = Buffer.from(stampAumidPs, 'utf16le').toString('base64')
  const stopProcessesBase64 = Buffer.from(stopProcessesPs, 'utf16le').toString('base64')

  const protectedRootChecks = PROTECTED_INSTALL_ROOTS.flatMap((rootExpr) => [
    `  StrCpy $R1 "${rootExpr}"`,
    '  ${If} $R0 == $R1',
    '    StrCpy $InstDirValid "0"',
    '    Goto validate_done',
    '  ${EndIf}'
  ])

  const cleanLegacyDirLines = LEGACY_ELECTRON_DIRS.map((dir) => `  RMDir /r "$INSTDIR\\${dir}"`)
  const cleanLegacyFileLines = LEGACY_ELECTRON_FILES.map((file) => `  Delete "$INSTDIR\\${file}"`)

  return [
    `${NSIS_SCRIPT_BOM}; Generated by scripts/package-gpui-windows.mjs (Plan 260 WC-4.2, uninstaller: ${mode})`,
    'Unicode True',
    'ManifestDPIAware true',
    'RequestExecutionLevel user',
    'SetCompressor /SOLID lzma',
    // Plan 280: 32 MiB solid dictionary (up from the 8 MiB default) improves
    // cross-binary deduplication across Videorc.exe, videorc-backend.exe and
    // FFmpeg while staying well within 32-bit makensis.exe's memory ceiling.
    'SetCompressorDictSize 32',
    '',
    '!include "MUI2.nsh"',
    '!include "LogicLib.nsh"',
    '!include "FileFunc.nsh"',
    '!include "WinVer.nsh"',
    '!include "x64.nsh"',
    '',
    `!define APP_NAME "${APP_NAME}"`,
    `!define PRODUCT_NAME "${safeProductName}"`,
    `!define APP_ID "${APP_ID}"`,
    `!define APP_PUBLISHER "${safePublisher}"`,
    `!define APP_VERSION "${safeVersion}"`,
    `!define APP_EXECUTABLE "${EXECUTABLE}"`,
    `!define UNINSTALLER_EXE "${UNINSTALLER_EXE}"`,
    `!define URL_SCHEME "${URL_SCHEME}"`,
    `!define UNINSTALL_GUID "${ELECTRON_UNINSTALL_GUID}"`,
    `!define UNINSTALL_REG_KEY "${UNINSTALL_REG_KEY}"`,
    `!define INSTALL_REG_KEY "${INSTALL_REG_KEY}"`,
    `!define URL_SCHEME_REG_KEY "${URL_SCHEME_REG_KEY}"`,
    `!define WER_HELPER_MODULES_KEY "${WER_HELPER_MODULES_KEY}"`,
    `!define AUMID_REG_KEY "${AUMID_REG_KEY}"`,
    `!define STAGING_DIR "${safeStagingDir}"`,
    `!define OUTPUT_EXE "${safeOutputExe}"`,
    `!define ICON_PATH "${safeIconPath}"`,
    `!define STOP_PROCS_ENC "${stopProcessesBase64}"`,
    `!define STAMP_AUMID_ENC "${stampAumidBase64}"`,
    ...(uninstallerDefine ? [uninstallerDefine] : []),
    '',
    'Name "${PRODUCT_NAME}"',
    'OutFile "${OUTPUT_EXE}"',
    `InstallDir "${DEFAULT_INSTALL_DIR}"`,
    'BrandingText "${PRODUCT_NAME} ${APP_VERSION}"',
    ...(generate ? ['SilentInstall silent'] : []),
    '',
    `VIProductVersion "${viVersion}"`,
    'VIAddVersionKey /LANG=1033 "ProductName" "${PRODUCT_NAME}"',
    'VIAddVersionKey /LANG=1033 "CompanyName" "${APP_PUBLISHER}"',
    'VIAddVersionKey /LANG=1033 "FileDescription" "${PRODUCT_NAME} Installer"',
    'VIAddVersionKey /LANG=1033 "FileVersion" "${APP_VERSION}"',
    'VIAddVersionKey /LANG=1033 "ProductVersion" "${APP_VERSION}"',
    `VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright © ${year} ${safePublisher}"`,
    '',
    '!define MUI_ICON "${ICON_PATH}"',
    '!define MUI_UNICON "${ICON_PATH}"',
    '!define MUI_ABORTWARNING',
    '!define MUI_FINISHPAGE_RUN "$INSTDIR\\${APP_EXECUTABLE}"',
    '!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"',
    '',
    '!insertmacro MUI_PAGE_WELCOME',
    '!insertmacro MUI_PAGE_DIRECTORY',
    '!insertmacro MUI_PAGE_INSTFILES',
    '!insertmacro MUI_PAGE_FINISH',
    '',
    ...(prebuilt ? [] : ['!insertmacro MUI_UNPAGE_CONFIRM', '!insertmacro MUI_UNPAGE_INSTFILES']),
    '',
    '!insertmacro MUI_LANGUAGE "English"',
    '',
    ...(generate ? [] : ['Var LaunchAfterInstall', 'Var IsUpdatedRun']),
    'Var InstDirValid',
    '',
    '; Validates a candidate install path in $R0; sets $InstDirValid to "1" or "0".',
    '; Refuses drive roots, protected OS/user roots, and any non-empty folder',
    '; without Videorc.exe or Uninstall Videorc.exe.',
    'Function ValidateInstallDirCandidate',
    '  Push $R1',
    '  Push $R2',
    '  Push $R3',
    '  StrCpy $InstDirValid "1"',
    '',
    '  ; Trim trailing backslashes.',
    '  trim_loop:',
    '    StrLen $R1 $R0',
    '    ${If} $R1 <= 0',
    '      StrCpy $InstDirValid "0"',
    '      Goto validate_done',
    '    ${EndIf}',
    '    StrCpy $R2 $R0 1 -1',
    '    ${If} $R2 == "\\"',
    '      IntOp $R1 $R1 - 1',
    '      StrCpy $R0 $R0 $R1',
    '      Goto trim_loop',
    '    ${EndIf}',
    '',
    '  ; Refuse drive roots (e.g. C:, D:) and short/relative roots.',
    '  StrLen $R1 $R0',
    '  ${If} $R1 <= 3',
    '    StrCpy $InstDirValid "0"',
    '    Goto validate_done',
    '  ${EndIf}',
    '  StrCpy $R2 $R0 2 1',
    '  ${If} $R2 != ":\\"',
    '    StrCpy $InstDirValid "0"',
    '    Goto validate_done',
    '  ${EndIf}',
    '',
    '  ; Refuse protected user and OS root directories.',
    ...protectedRootChecks,
    '',
    '  ; If the folder already exists and is non-empty, require Videorc.exe or Uninstall Videorc.exe.',
    '  ${If} ${FileExists} "$R0\\*.*"',
    '    ${IfNot} ${FileExists} "$R0\\${APP_EXECUTABLE}"',
    '      ${IfNot} ${FileExists} "$R0\\${UNINSTALLER_EXE}"',
    '        FindFirst $R1 $R2 "$R0\\*.*"',
    '        check_empty_loop:',
    '          ${If} $R2 == ""',
    '            Goto check_empty_done',
    '          ${EndIf}',
    '          ${If} $R2 != "."',
    '            ${If} $R2 != ".."',
    '              StrCpy $InstDirValid "0"',
    '              Goto check_empty_done',
    '            ${EndIf}',
    '          ${EndIf}',
    '          FindNext $R1 $R2',
    '          Goto check_empty_loop',
    '        check_empty_done:',
    '        FindClose $R1',
    '      ${EndIf}',
    '    ${EndIf}',
    '  ${EndIf}',
    '',
    '  validate_done:',
    '  Pop $R3',
    '  Pop $R2',
    '  Pop $R1',
    'FunctionEnd',
    '',
    'Function .onVerifyInstDir',
    '  Push $R0',
    '  StrCpy $R0 "$INSTDIR"',
    '  Call ValidateInstallDirCandidate',
    '  Pop $R0',
    '  ${If} $InstDirValid != "1"',
    '    Abort',
    '  ${EndIf}',
    'FunctionEnd',
    '',
    '!macro StopInstalledProcesses',
    '  ${If} ${FileExists} "$INSTDIR\\${APP_EXECUTABLE}"',
    '    System::Call \'kernel32::SetEnvironmentVariableW(w "VIDEORC_INSTALL_DIR", w "$INSTDIR")\'',
    '    nsExec::ExecToLog \'"$SYSDIR\\WindowsPowerShell\\v1.0\\powershell.exe" -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand ${STOP_PROCS_ENC}\'',
    '    Pop $0',
    '  ${EndIf}',
    '!macroend',
    '',
    ...(generate
      ? [
          '; Uninstaller generator: write the uninstaller for signing, then quit.',
          'Function .onInit',
          '  SetShellVarContext current',
          '  ClearErrors',
          '  WriteUninstaller "${UNINSTALLER_OUT_FILE}"',
          '  ; Quit in .onInit exits 2 (aborted) unless the error level is set.',
          '  ${If} ${Errors}',
          '    SetErrorLevel 1',
          '  ${Else}',
          '    SetErrorLevel 0',
          '  ${EndIf}',
          '  Quit',
          'FunctionEnd',
          '',
          'Section "Generate"',
          'SectionEnd',
          ''
        ]
      : []),
    ...(generate
      ? []
      : [
          ...renderUpdateSwapFunctions(),
          '',
          '; An update that cannot finish keeps the installed version: when the',
          '; streamer clicked Restart & install, that version opens again, and the',
          '; exit code says what happened (UPDATE_EXIT_CODES).',
          '!macro VideorcKeepInstalledVersion CODE MESSAGE',
          '  ; For the app, before it opens again: it says this at its next launch.',
          '  ${If} $IsUpdatedRun == "1"',
          `    WriteRegStr HKCU "${'${INSTALL_REG_KEY}'}" "${UPDATE_FAILURE_VERSION_VALUE}" "${'${APP_VERSION}'}"`,
          `    WriteRegDWORD HKCU "${'${INSTALL_REG_KEY}'}" "${UPDATE_FAILURE_CODE_VALUE}" "${'${CODE}'}"`,
          '  ${EndIf}',
          '  ${If} ${Silent}',
          '    ${If} $LaunchAfterInstall == "1"',
          '      ${If} ${FileExists} "$INSTDIR\\${APP_EXECUTABLE}"',
          '        ${If} $IsUpdatedRun == "1"',
          '          Exec \'"$INSTDIR\\${APP_EXECUTABLE}" --relaunched\'',
          '        ${Else}',
          '          Exec \'"$INSTDIR\\${APP_EXECUTABLE}"\'',
          '        ${EndIf}',
          '      ${EndIf}',
          '    ${EndIf}',
          '  ${Else}',
          '    MessageBox MB_OK|MB_ICONSTOP "${MESSAGE}"',
          '  ${EndIf}',
          '  SetErrorLevel ${CODE}',
          '  Abort',
          '!macroend',
          '',
          'Function .onInit',
          '  SetShellVarContext current',
          '  StrCpy $LaunchAfterInstall "0"',
          '  StrCpy $IsUpdatedRun "0"',
          '',
          '  ; Allow only one installer instance for this user.',
          '  System::Call \'kernel32::CreateMutexW(p 0, i 1, w "Local\\${APP_ID}.installer") p .r0 ?e\'',
          '  Pop $1',
          '  ${If} $1 == 183',
          '    ${IfNot} ${Silent}',
          '      MessageBox MB_OK|MB_ICONINFORMATION "${APP_NAME} setup is already running."',
          '    ${EndIf}',
          '    Abort',
          '  ${EndIf}',
          '',
          '  ${IfNot} ${RunningX64}',
          '    ${IfNot} ${Silent}',
          '      MessageBox MB_OK|MB_ICONSTOP "${APP_NAME} requires 64-bit Windows."',
          '    ${EndIf}',
          '    Abort',
          '  ${EndIf}',
          '',
          '  ${IfNot} ${AtLeastWin10}',
          '    ${IfNot} ${Silent}',
          '      MessageBox MB_OK|MB_ICONSTOP "${APP_NAME} requires Windows 10 or Windows 11."',
          '    ${EndIf}',
          '    Abort',
          '  ${EndIf}',
          '',
          '  ; Upgrade-in-place lookup: validate registry InstallLocation before trusting it;',
          '  ; fall back to the default per-user folder if missing or unsafe.',
          `  ${'${If}'} $INSTDIR == "${DEFAULT_INSTALL_DIR}"`,
          '    ReadRegStr $0 HKCU "${UNINSTALL_REG_KEY}" "InstallLocation"',
          '    ${If} $0 == ""',
          '      ReadRegStr $0 HKCU "${INSTALL_REG_KEY}" "InstallLocation"',
          '    ${EndIf}',
          '    ${If} $0 != ""',
          '      Push $R0',
          '      StrCpy $R0 $0',
          '      Call ValidateInstallDirCandidate',
          '      Pop $R0',
          '      ${If} $InstDirValid == "1"',
          '        StrCpy $INSTDIR $0',
          '      ${EndIf}',
          '    ${EndIf}',
          '  ${EndIf}',
          '',
          '  ; Parse updater flags: /LAUNCH or --force-run relaunches after silent /S;',
          '  ; /UPDATED or --updated passes --relaunched so the single-instance lock waits.',
          '  ${GetParameters} $R0',
          '  ClearErrors',
          '  ${GetOptions} $R0 "/LAUNCH" $R1',
          '  ${IfNot} ${Errors}',
          '    StrCpy $LaunchAfterInstall "1"',
          '  ${EndIf}',
          '  ClearErrors',
          '  ${GetOptions} $R0 "--force-run" $R1',
          '  ${IfNot} ${Errors}',
          '    StrCpy $LaunchAfterInstall "1"',
          '  ${EndIf}',
          '  ClearErrors',
          '  ${GetOptions} $R0 "/UPDATED" $R1',
          '  ${IfNot} ${Errors}',
          '    StrCpy $IsUpdatedRun "1"',
          '  ${EndIf}',
          '  ClearErrors',
          '  ${GetOptions} $R0 "--updated" $R1',
          '  ${IfNot} ${Errors}',
          '    StrCpy $IsUpdatedRun "1"',
          '  ${EndIf}',
          'FunctionEnd',
          '',
          'Section "Install" SecInstall',
          '  SetShellVarContext current',
          '',
          '  ; Re-verify $INSTDIR even for /S silent invocations with /D=.',
          '  Push $R0',
          '  StrCpy $R0 "$INSTDIR"',
          '  Call ValidateInstallDirCandidate',
          '  Pop $R0',
          '  ${If} $InstDirValid != "1"',
          '    ${IfNot} ${Silent}',
          '      MessageBox MB_OK|MB_ICONSTOP "Cannot install ${APP_NAME} into $INSTDIR. Choose an empty folder or an existing ${APP_NAME} folder."',
          '    ${EndIf}',
          '    Abort',
          '  ${EndIf}',
          '',
          '  !insertmacro StopInstalledProcesses',
          '',
          '  ; WC-4.3, the way back. A swap that was cut off (power loss) left the',
          '  ; installed version in previous\\: put it back before anything else.',
          '  Call VideorcRecoverInterruptedUpdate',
          '  ${If} $RestoreFailed == "1"',
          `    !insertmacro VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.restoreIncomplete} "An earlier ${'${APP_NAME}'} update could not be undone in $INSTDIR. Close running programs and run setup again."`,
          '  ${EndIf}',
          '',
          '  ; Stage: write the new files beside the installed version, never over it,',
          '  ; and abort on any error before one installed file is moved.',
          '  Call VideorcClearWork',
          `  \${If} \${FileExists} "${UPDATE_WORK}"`,
          `    !insertmacro VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.stagingFailed} "Could not clear ${UPDATE_WORK}. Close running programs and try again."`,
          '  ${EndIf}',
          '  ClearErrors',
          '  SetOverwrite on',
          `  SetOutPath "${UPDATE_NEW}"`,
          '  File /r "${STAGING_DIR}\\*.*"',
          prebuilt
            ? `  File "/oname=${UPDATE_NEW}\\\${UNINSTALLER_EXE}" "\${SIGNED_UNINSTALLER}"`
            : `  WriteUninstaller "${UPDATE_NEW}\\\${UNINSTALLER_EXE}"`,
          '  ; Leave new\\ before it can be removed (SetOutPath is the working folder).',
          '  SetOutPath "$INSTDIR"',
          '  ${If} ${Errors}',
          `    RMDir /r "${UPDATE_WORK}"`,
          `    !insertmacro VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.stagingFailed} "Failed to copy ${'${APP_NAME}'} files. Check disk space and try again. Your installed version was kept."`,
          '  ${EndIf}',
          '',
          '  ; Swap: rename each new item into place, the installed one into previous\\.',
          '  ; A failed step puts every item back.',
          '  ClearErrors',
          `  CreateDirectory "${UPDATE_PREVIOUS}"`,
          '  ${If} ${Errors}',
          `    RMDir /r "${UPDATE_WORK}"`,
          `    !insertmacro VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.stagingFailed} "Failed to prepare the ${'${APP_NAME}'} update in $INSTDIR. Your installed version was kept."`,
          '  ${EndIf}',
          '  Call VideorcSwapIn',
          '  ${If} $SwapFailed == "1"',
          '    Call VideorcRestorePrevious',
          '    ${If} $RestoreFailed == "1"',
          '      ; previous\\ stays: the next run puts the rest back first.',
          `      !insertmacro VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.restoreIncomplete} "The ${'${APP_NAME}'} update could not replace files in $INSTDIR, and not every file could be put back. Close running programs and run setup again."`,
          '    ${EndIf}',
          '    Call VideorcClearWork',
          `    !insertmacro VideorcKeepInstalledVersion ${UPDATE_EXIT_CODES.restored} "The ${'${APP_NAME}'} update could not replace files in $INSTDIR. Close running programs and try again. Your installed version was kept."`,
          '  ${EndIf}',
          '',
          '  ; Swapped, and the swapped mark is down. previous\\ goes as one rename when',
          '  ; it can; the mark goes with the rest only once previous\\ is gone.',
          '  ClearErrors',
          `  Rename "${UPDATE_PREVIOUS}" "${UPDATE_DONE}"`,
          '  Call VideorcClearWork',
          '',
          '  ; Only after every new file and the uninstaller are in place: remove stale',
          '  ; Electron-only payloads. Never touches %APPDATA%\\Videorc or %LOCALAPPDATA%\\Videorc.',
          ...cleanLegacyDirLines,
          ...cleanLegacyFileLines,
          '',
          '  ; Start Menu shortcut with Electron AppUserModelID for toasts and taskbar pinning.',
          '  CreateShortcut "$SMPROGRAMS\\${APP_NAME}.lnk" "$INSTDIR\\${APP_EXECUTABLE}" "" "$INSTDIR\\resources\\icon.ico" 0',
          '  StrCpy $R2 "$SMPROGRAMS\\${APP_NAME}.lnk"',
          '',
          "  ; Desktop shortcut, as Electron's installer made one (createDesktopShortcut, gap L10).",
          "  ; An update keeps the person's choice: one they deleted stays deleted; one they",
          "  ; kept (Electron's too) is pointed at this install again.",
          '  ${If} $IsUpdatedRun != "1"',
          `  ${'${OrIf}'} ${'${FileExists}'} "${DESKTOP_SHORTCUT}"`,
          `    CreateShortcut "${DESKTOP_SHORTCUT}" "$INSTDIR\\${'${APP_EXECUTABLE}'}" "" "$INSTDIR\\resources\\icon.ico" 0`,
          `    StrCpy $R2 "$R2|${DESKTOP_SHORTCUT}"`,
          '  ${EndIf}',
          '  System::Call \'kernel32::SetEnvironmentVariableW(w "VIDEORC_SHORTCUT_PATH", w "$R2")\'',
          '  System::Call \'kernel32::SetEnvironmentVariableW(w "VIDEORC_APP_USER_MODEL_ID", w "${APP_ID}")\'',
          '  nsExec::ExecToLog \'"$SYSDIR\\WindowsPowerShell\\v1.0\\powershell.exe" -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand ${STAMP_AUMID_ENC}\'',
          '  Pop $0',
          '',
          "  ; The toast identity, whole before the first toast: Windows' name and icon for",
          '  ; every toast (GPUI would otherwise create it, name only, just before the first).',
          `  WriteRegStr HKCU "${'${AUMID_REG_KEY}'}" "DisplayName" "${TOAST_DISPLAY_NAME}"`,
          `  WriteRegStr HKCU "${'${AUMID_REG_KEY}'}" "IconUri" "$INSTDIR\\${TOAST_ICON}"`,
          '',
          '  ; Register videorc:// custom URL scheme for per-user sign-in callbacks.',
          '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}" "" "URL:${APP_NAME} Protocol"',
          '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}" "URL Protocol" ""',
          '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\DefaultIcon" "" "$\\"$INSTDIR\\${APP_EXECUTABLE}$\\",0"',
          '  WriteRegStr HKCU "${URL_SCHEME_REG_KEY}\\shell\\open\\command" "" "$\\"$INSTDIR\\${APP_EXECUTABLE}$\\" $\\"%1$\\""',
          '',
          '  ; Write single per-user Uninstall registration matching Electron GUID (only on success).',
          '  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2',
          '  IntFmt $0 "0x%08X" $0',
          '  WriteRegStr HKCU "${INSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"',
          '  ; Installed: what an earlier try left for the app is over.',
          `  DeleteRegValue HKCU "${'${INSTALL_REG_KEY}'}" "${UPDATE_FAILURE_CODE_VALUE}"`,
          `  DeleteRegValue HKCU "${'${INSTALL_REG_KEY}'}" "${UPDATE_FAILURE_VERSION_VALUE}"`,
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayName" "${PRODUCT_NAME}"',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion" "${APP_VERSION}"',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\\${APP_EXECUTABLE},0"',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "Publisher" "${APP_PUBLISHER}"',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "UninstallString" "$\\"$INSTDIR\\${UNINSTALLER_EXE}$\\""',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "QuietUninstallString" "$\\"$INSTDIR\\${UNINSTALLER_EXE}$\\" /S"',
          '  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "URLInfoAbout" "https://www.videorc.com"',
          '  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoModify" 1',
          '  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoRepair" 1',
          '  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "EstimatedSize" "$0"',
          '',
          '  ; Relaunch after a silent updater install when requested.',
          '  ${If} ${Silent}',
          '    ${If} $LaunchAfterInstall == "1"',
          '      ${If} $IsUpdatedRun == "1"',
          '        Exec \'"$INSTDIR\\${APP_EXECUTABLE}" --relaunched\'',
          '      ${Else}',
          '        Exec \'"$INSTDIR\\${APP_EXECUTABLE}"\'',
          '      ${EndIf}',
          '    ${EndIf}',
          '  ${EndIf}',
          'SectionEnd'
        ]),
    '',
    ...(prebuilt
      ? []
      : [
          'Function un.onInit',
          '  SetShellVarContext current',
          'FunctionEnd',
          '',
          'Section "Uninstall"',
          '  SetShellVarContext current',
          '',
          '  ; Refuse to delete files unless $INSTDIR is a real Videorc install folder.',
          '  ${IfNot} ${FileExists} "$INSTDIR\\${APP_EXECUTABLE}"',
          '    ${IfNot} ${FileExists} "$INSTDIR\\${UNINSTALLER_EXE}"',
          '      Abort',
          '    ${EndIf}',
          '  ${EndIf}',
          '',
          '  !insertmacro StopInstalledProcesses',
          '',
          '  ; Remove installed app files; preserve %APPDATA%\\Videorc and %LOCALAPPDATA%\\Videorc.',
          '  Delete "$INSTDIR\\${APP_EXECUTABLE}"',
          `  Delete "$INSTDIR\\${BACKEND}"`,
          `  Delete "$INSTDIR\\${BRIDGE}"`,
          `  Delete "$INSTDIR\\${WER_HELPER}"`,
          '  Delete "$INSTDIR\\${UNINSTALLER_EXE}"',
          '  RMDir /r "$INSTDIR\\resources"',
          '  ; A folder that came over from Electron before the installer knew every one',
          '  ; of its files may still hold some: clear them, or the folder stays behind.',
          ...cleanLegacyDirLines,
          ...cleanLegacyFileLines,
          "  ; An update's work folder (WC-4.3), when one was left behind.",
          `  RMDir /r "${UPDATE_WORK}"`,
          '  RMDir "$INSTDIR"',
          '',
          '  ; Remove shortcuts and per-user registry registrations.',
          '  Delete "$SMPROGRAMS\\${APP_NAME}.lnk"',
          `  Delete "${DESKTOP_SHORTCUT}"`,
          '  ; The backend listed its WER helper by full path (`videorc-wer-helper`); an',
          '  ; install that came over from Electron listed the one in resources\\ too.',
          "  ; Only these values go: the key is Windows', shared with other apps.",
          `  DeleteRegValue HKCU "${'${WER_HELPER_MODULES_KEY}'}" "$INSTDIR\\${WER_HELPER}"`,
          `  DeleteRegValue HKCU "${'${WER_HELPER_MODULES_KEY}'}" "$INSTDIR\\resources\\${WER_HELPER}"`,
          '  DeleteRegKey HKCU "${URL_SCHEME_REG_KEY}"',
          '  DeleteRegKey HKCU "${AUMID_REG_KEY}"',
          '  DeleteRegKey HKCU "${INSTALL_REG_KEY}"',
          '  DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"',
          'SectionEnd'
        ]),
    ''
  ].join('\n')
}

/**
 * Renames a folder, and waits a moment when Windows refuses because something
 * (a virus scanner, a program that just ran in it) still holds a file inside.
 * A refusal that stays is thrown as it is.
 */
export function renameWhenFree(
  from,
  to,
  {
    rename = fs.renameSync,
    pause = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms),
    tries = 40,
    everyMs = 250
  } = {}
) {
  for (let left = tries - 1; ; left -= 1) {
    try {
      return rename(from, to)
    } catch (error) {
      if (left <= 0 || !['EPERM', 'EACCES', 'EBUSY'].includes(error?.code)) throw error
      pause(everyMs)
    }
  }
}
