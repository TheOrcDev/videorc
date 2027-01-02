// Plan 260 S5.1c: the GPUI app's Linux package, unsigned, for local runs.
//
// The layout mirrors what the app looks for at run time on Linux:
// - `Videorc/` root: the GPUI app. The backend (`videorc-backend`) and
//   Connect an agent's bridge (`videorc-mcp`) sit beside it, where `main.rs`
//   finds the backend ("packaged apps keep their backend beside the app") and
//   takes the bridge's folder from the backend's.
// - `resources/`: electron-builder's `extraResources` under the same names
//   (`apps/desktop/electron-builder.yml`), which
//   `videorc_app_core::bundled::packaged_resources_dir` recognises by
//   `background-assets/bundled`, and the bundled FFmpeg the backend is
//   pointed at (`VIDEORC_BUNDLED_FFMPEG_PATH`).
// - `videorc.desktop` + `AppRun` + `videorc.png` + `.DirIcon` + the hicolor
//   icon: an AppDir, which `--appimage` packs into
//   `Videorc-<version>-linux-x64.AppImage` with Electron's own pinned
//   AppImage toolset ([`APPIMAGE_TOOLSET`]). Signing and publishing are the
//   owner's.
//
// Assembling the tree is host-agnostic (macOS can pack when given Linux ELF
// binaries); the AppImage step and the launch proof need Linux.

import fs from 'node:fs'
import path from 'node:path'

import { matchesFilter } from './gpui-macos-bundle.mjs'
import { LINUX_RESOURCES_DIR, LINUX_STAGED_FILES } from './onnxruntime-pin.mjs'

export { matchesFilter }

export const APP_NAME = 'Videorc'
export const PACKAGE_DIR = 'Videorc'
export const SYMBOLS_DIR = 'symbols'
export const EXECUTABLE = 'Videorc'
export const BACKEND = 'videorc-backend'
export const BRIDGE = 'videorc-mcp'
export const DESKTOP_FILE = 'videorc.desktop'
export const DESKTOP_ICON_FILE = 'videorc.png'
export const APP_RUN = 'AppRun'
/** Electron's `mimeTypes` / the core's `URL_MIME_TYPE`. */
export const URL_MIME_TYPE = 'x-scheme-handler/videorc'
/** The core's managed-entry marker (`X-Videorc-Managed`). */
export const MANAGED_KEY = 'X-Videorc-Managed'
export const URL_SCHEME = 'videorc'
/**
 * The core's `STARTUP_WM_CLASS`: the GPUI app's window class (its app id),
 * which the launcher entry names so docks tie the window to it. Electron's
 * bundled entry says `Videorc`, Electron's own class.
 */
export const STARTUP_WM_CLASS = 'dev.theorcdev.videorc'

/** A release version as the package states it (`0.38.0`, `0.38.0-beta.1`). */
export function isPackageVersion(version) {
  return typeof version === 'string' && /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version)
}

/** ELF magic (`\\x7fELF`). Refuses Mach-O / PE so a Mac build can't pack itself. */
export function isElf(file) {
  const handle = fs.openSync(file, 'r')
  try {
    const magic = Buffer.alloc(4)
    fs.readSync(handle, magic, 0, 4, 0)
    return magic[0] === 0x7f && magic[1] === 0x45 && magic[2] === 0x4c && magic[3] === 0x46
  } finally {
    fs.closeSync(handle)
  }
}

/**
 * What goes into the package, as copies from the checkout and the binaries'
 * folder. Each entry: `from` (absolute), `to` (relative to the package root),
 * `files` (names or patterns under `from`, for a folder), `required`.
 * Same resource names as S5.1a's macOS bundle and electron-builder's Linux
 * `extraResources`, under `resources/` beside the executable.
 */
export function packageCopies({ root, binaries, bridge, ffmpeg, onnxruntime }) {
  const desktop = path.join(root, 'apps/desktop')
  return [
    { from: path.join(binaries, EXECUTABLE), to: EXECUTABLE, required: true },
    { from: path.join(binaries, BACKEND), to: BACKEND, required: true },
    { from: bridge, to: BRIDGE, required: false },
    {
      from: path.join(desktop, 'src/renderer/src/assets/videorc-logo.png'),
      to: 'resources/videorc-logo.png',
      required: true
    },
    {
      from: path.join(desktop, 'src/renderer/src/assets/videorc-logo.png'),
      to: DESKTOP_ICON_FILE,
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
        'bin/ffmpeg',
        'bin/ffprobe',
        'NOTICE.txt',
        'SOURCE.txt',
        'BUILD-CONFIG.txt',
        'LICENSE.txt',
        'licenses/**',
        'source-patches/**'
      ],
      required: false
    },
    // Plan 278 F3a: the one ONNX Runtime (`pnpm onnxruntime:fetch`), which
    // the app names to the backend by its exact path.
    {
      from: onnxruntime ?? path.join(root, 'vendor/onnxruntime/linux-x64'),
      to: LINUX_RESOURCES_DIR,
      files: [...LINUX_STAGED_FILES],
      required: false
    }
  ]
}

/**
 * The `.desktop` entry shipped inside the package, key for key Electron's
 * bundled one (electron-builder's, with the `AppImageTarget` hunk of
 * `patches/app-builder-lib@26.8.1.patch`): `Exec=AppRun %U`, the AppImage
 * relative form integration tools (AppImageLauncher, Gear Lever) rewrite to
 * the AppImage's path, except `StartupWMClass`, which names the GPUI app's
 * own window class ([`STARTUP_WM_CLASS`]). It carries no `X-Videorc-Managed` marker: an entry a
 * tool installs from it belongs to the tool and the app never overwrites it.
 * The marker is only on the user entry the app itself writes to
 * `~/.local/share/applications/videorc.desktop` on an AppImage launch
 * (`desktop_entry::build_desktop_entry`).
 */
export function desktopEntryText({ version }) {
  if (!isPackageVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  return [
    '[Desktop Entry]',
    'Name=Videorc',
    `Exec=${APP_RUN} %U`,
    'Terminal=false',
    'Type=Application',
    'Icon=videorc',
    `StartupWMClass=${STARTUP_WM_CLASS}`,
    `X-AppImage-Version=${version}`,
    'Comment=Videorc desktop app.',
    `MimeType=${URL_MIME_TYPE};`,
    'Categories=AudioVideo;Video;',
    ''
  ].join('\n')
}

// ---------------------------------------------------------------- AppImage

/**
 * electron-builder's AppImage toolset, the one `toolsets.appimage: '1.0.2'`
 * in `apps/desktop/electron-builder.yml` pins for Electron's Linux build
 * (app-builder-lib 26.8.1 `toolsets/linux.js`): the static type2-runtime
 * 20251108 (FUSE linked in, mounts through `fusermount3`, so stock Ubuntu
 * 24.04 needs no libfuse2) and mksquashfs 4.6.1. The GPUI AppImage uses the
 * same bytes, so a streamer who runs Electron's AppImage can run this one.
 * The runtime's own digest is checked too: a tools folder handed in with
 * `--appimage-tools` / `APPIMAGE_TOOLS_PATH` must carry the same runtime.
 */
export const APPIMAGE_TOOLSET = Object.freeze({
  version: '1.0.2',
  file: 'appimage-tools-runtime-20251108.tar.gz',
  url: 'https://github.com/electron-userland/electron-builder-binaries/releases/download/appimage@1.0.2/appimage-tools-runtime-20251108.tar.gz',
  sha256: 'a784a8c26331ec2e945c23d6bdb14af5c9df27f5939825d84b8709c61dc81eb0',
  runtime: 'runtimes/runtime-x64',
  runtimeSha256: '2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d',
  runtimeSize: 944632,
  mksquashfs: 'mksquashfs',
  desktopFileValidate: 'desktop-file-validate'
})

/** The AppImage icon folder electron-builder fills (`appLauncher.js`). */
export const APPIMAGE_ICON = 'usr/share/icons/hicolor/256x256/apps/videorc.png'
/** The AppImage spec's icon link at the AppDir root. */
export const DIR_ICON = '.DirIcon'

/**
 * Electron's Linux release name (`artifactName` in electron-builder.yml, the
 * Linux Alpha contract `Videorc-<version>-linux-x64.AppImage`).
 */
export function appImageFileName(version) {
  if (!isPackageVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  return `${APP_NAME}-${version}-linux-x64.AppImage`
}

/**
 * Plan 280: private symbol archive written beside the AppImage (never inside
 * it) and stored permanently in private release storage.
 */
export function symbolsArchiveFileName(version) {
  if (!isPackageVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  return `${APP_NAME}-${version}-linux-x64-symbols.tar.gz`
}

/**
 * mksquashfs's arguments, electron-builder's own (`appImageUtil.js`): the
 * image starts after the runtime (`-offset`), every file owned by root, no
 * xattrs or fragments, default compression.
 */
export function mksquashfsArgs({ stageDir, output, offset }) {
  if (!Number.isInteger(offset) || offset <= 0) throw new Error(`bad offset ${offset}`)
  return [
    stageDir,
    output,
    '-offset',
    String(offset),
    '-all-root',
    '-noappend',
    '-no-progress',
    '-quiet',
    '-no-xattrs',
    '-no-fragments'
  ]
}

/**
 * Plan 280: `objcopy` arguments to split debug/symbol tables into an external
 * `.debug` file (keeping the matching GNU Build ID on both sides) and strip
 * the packaged ELF binary. Pure.
 */
export function splitAndStripElfArgs({ binary, debugFile }) {
  if (!binary || typeof binary !== 'string') throw new Error('binary path is required')
  if (!debugFile || typeof debugFile !== 'string') throw new Error('debugFile path is required')
  return {
    extract: ['--only-keep-debug', binary, debugFile],
    strip: ['--strip-all', binary]
  }
}

/**
 * AppRun for an AppDir / future AppImage wrap: runs `Videorc` beside itself,
 * forwarding argv. No Electron `--no-sandbox` (GPUI has no chrome-sandbox).
 */
export function appRunScript() {
  return (
    [
      '#!/bin/sh',
      // Plan 260 S5.1c: unsigned local package / AppDir entry.
      'HERE="$(dirname "$(readlink -f "$0" 2>/dev/null || echo "$0")")"',
      `exec "$HERE/${EXECUTABLE}" "$@"`
    ].join('\n') + '\n'
  )
}
