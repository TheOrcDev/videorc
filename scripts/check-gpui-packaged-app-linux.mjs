// Plan 260 S5.1c: `check:gpui-packaged-app` on Linux (the macOS checks are
// `check-gpui-packaged-app.mjs`, which hands Linux runs here). Reads a GPUI
// Linux package back, the AppImage `package:gpui:linux --appimage` writes or
// its AppDir, and fails unless it is what Electron's Linux users install
// (rules in `lib/gpui-linux-package-check.mjs`):
// - the AppImage is `Videorc-<version>-linux-x64.AppImage`, executable,
//   starts with electron-builder's pinned type2-runtime (no libfuse2 needed)
//   with the squashfs right after it, and its `.sha256` sidecar matches;
// - with --electron <AppImage>, Electron's AppImage starts with the same
//   runtime bytes;
// - the AppDir is whole: the app, the backend and the agent bridge beside
//   it, the bundled assets, the LGPL FFmpeg pair and its notices, the
//   launcher entry and icons;
// - every program is x86-64 ELF, executable, and needs no glibc newer than
//   Ubuntu 24.04's 2.39 (--glibc-floor X.Y; --allow-newer-glibc reports it
//   instead, for a local build on a newer distro that is not shipped);
// - the GPUI app is a release build (no debug-only smoke seams);
// - `videorc.desktop` runs the app with links (%U), handles videorc://,
//   carries the package's version, never passes --no-sandbox, and has no
//   managed marker (an entry a tool installs from it is the tool's, as with
//   Electron's); AppRun execs the app;
// - with --release (plan 262 B6): refuses --allow-newer-glibc and checks that
//   every bundled OAuth credential is compiled into `videorc-backend`
//   (presence and byte length only; never prints values);
// - with --bridge-version X.Y.Z, the package's version is a plain x.y.z
//   above the bridge build's (`lib/gpui-bridge-version.mjs`).
//
//   pnpm check:gpui-packaged-app [-- --app <AppImage|AppDir>] [--version X.Y.Z]
//                                  [--electron <Electron AppImage>]
//                                  [--glibc-floor X.Y] [--allow-newer-glibc]
//                                  [--release] [--bridge-version X.Y.Z]
//
// Extracting runs the AppImage's own runtime with --appimage-extract (no
// FUSE, nothing of the app runs), so the runtime's digest is checked first:
// a file that does not start with the pinned runtime is reported and never
// run. Nothing is uploaded.

import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import { bridgeHandoffProblems } from './lib/gpui-bridge-version.mjs'
import {
  DEBUG_BUILD_MARKER,
  ELF_PROGRAMS,
  SHARED_LIBRARIES,
  GLIBC_FLOOR,
  appImageFileProblems,
  appRunProblems,
  elfFacts,
  elfProblems,
  extractRefusal,
  glibcProblems,
  glibcVersions,
  sharedLibraryProblems,
  layoutProblems,
  linuxReleaseProblems,
  packageDesktopEntryProblems,
  packageVersionFromDesktopEntry,
  parseGlibcVersion
} from './lib/gpui-linux-package-check.mjs'
import {
  APPIMAGE_TOOLSET,
  APP_RUN,
  BACKEND,
  DESKTOP_FILE,
  DIR_ICON,
  EXECUTABLE,
  PACKAGE_DIR,
  appImageFileName
} from './lib/gpui-linux-package.mjs'
import { stripBundledOauthEnv } from './lib/release-bundled-oauth.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const TAG = 'check:gpui-packaged-app'

function parseArgs(argv) {
  const options = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    const [flag, inline] = arg.split('=', 2)
    const value = () => {
      if (inline !== undefined) return inline
      index += 1
      if (index >= argv.length) throw new Error(`${flag} needs a value`)
      return argv[index]
    }
    switch (flag) {
      case '--app':
      case '--version':
      case '--electron':
      case '--glibc-floor':
      case '--bridge-version':
        options[flag.slice(2)] = value()
        break
      case '--allow-newer-glibc':
        options.allowNewerGlibc = true
        break
      case '--release':
        options.release = true
        break
      case '-h':
      case '--help':
        options.help = true
        break
      default:
        throw new Error(`unknown argument ${arg}`)
    }
  }
  return options
}

function sha256(buffer) {
  return createHash('sha256').update(buffer).digest('hex')
}

function readRange(file, start, length) {
  const handle = fs.openSync(file, 'r')
  try {
    const buffer = Buffer.alloc(length)
    const read = fs.readSync(handle, buffer, 0, length, start)
    return buffer.subarray(0, read)
  } finally {
    fs.closeSync(handle)
  }
}

/** The runtime's digest and what follows it, from an AppImage's first bytes. */
function appImageHead(file) {
  const size = APPIMAGE_TOOLSET.runtimeSize
  return {
    runtimeSha256: sha256(readRange(file, 0, size)),
    magicAfterRuntime: readRange(file, size, 4).toString('latin1')
  }
}

/** Every path under `dir`, `/`-separated; links count as files. */
function walk(dir, base = dir) {
  const files = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) files.push(...walk(full, base))
    else files.push(path.relative(base, full).split(path.sep).join('/'))
  }
  return files
}

function readText(file) {
  return fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : undefined
}

function defaultApp() {
  const version = JSON.parse(
    fs.readFileSync(path.join(root, 'apps/desktop/package.json'), 'utf8')
  ).version
  return path.join(root, 'target/gpui-package/linux', appImageFileName(version))
}

function extract(appImage) {
  const dir = fs.mkdtempSync(path.join(tmpdir(), 'videorc-gpui-check-linux-'))
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }))
  // The runtime reads APPIMAGE_EXTRACT_AND_RUN as set whatever its value, and
  // must never inherit release OAuth secrets from the check process.
  const env = stripBundledOauthEnv(process.env)
  delete env.APPIMAGE_EXTRACT_AND_RUN
  const result = spawnSync(appImage, ['--appimage-extract'], {
    cwd: dir,
    encoding: 'utf8',
    stdio: ['ignore', 'ignore', 'pipe'],
    env
  })
  const appDir = path.join(dir, 'squashfs-root')
  if (result.status !== 0 || !fs.existsSync(appDir)) {
    const reason = result.error?.message ?? (result.stderr.trim() || `exit ${result.status}`)
    throw new Error(`could not extract ${appImage}: ${reason}`)
  }
  return appDir
}

function checkLinuxPackage(given, options = {}) {
  const problems = []
  const report = { checked: given }
  const isAppImage = fs.statSync(given).isFile()
  let appDir = given
  if (isAppImage) {
    const head = appImageHead(given)
    const fileName = path.basename(given)
    const digest = sha256(fs.readFileSync(given))
    const sidecar = readText(`${given}.sha256`)
    const fileFacts = {
      fileName,
      mode: fs.statSync(given).mode,
      runtimeSha256: head.runtimeSha256,
      magicAfterRuntime: head.magicAfterRuntime,
      sha256: digest,
      sidecarText: sidecar ?? null
    }
    Object.assign(report, {
      appImage: fileName,
      sizeBytes: fs.statSync(given).size,
      sha256: digest,
      runtime: `${head.runtimeSha256 === APPIMAGE_TOOLSET.runtimeSha256 ? `type2-runtime ${APPIMAGE_TOOLSET.version}` : 'unknown runtime'} (${head.runtimeSha256.slice(0, 12)}…)`
    })
    // The digest first: extracting runs the file's own runtime, so a file
    // that does not start with the pinned one is reported and never run.
    const refusal = extractRefusal(head)
    if (refusal) {
      report.extracted = false
      problems.push(
        ...appImageFileProblems({ ...fileFacts, version: options.version ?? null }),
        refusal
      )
      return { problems, report }
    }
    appDir = extract(given)
    report.extracted = true
    const version =
      options.version ?? packageVersionFromDesktopEntry(readText(path.join(appDir, DESKTOP_FILE)))
    problems.push(...appImageFileProblems({ ...fileFacts, version }))
    if (options.electron) {
      const electronHead = appImageHead(options.electron)
      report.electronRuntimeIdentical = electronHead.runtimeSha256 === head.runtimeSha256
      if (!report.electronRuntimeIdentical) {
        problems.push(
          `Electron's AppImage starts with another runtime (sha256 ${electronHead.runtimeSha256})`
        )
      }
    }
  } else if (path.basename(given) !== PACKAGE_DIR) {
    problems.push(`${given} is neither an AppImage nor a ${PACKAGE_DIR}/ AppDir`)
  }

  const files = walk(appDir)
  problems.push(...layoutProblems(files))
  const dirIcon = path.join(appDir, DIR_ICON)
  if (fs.existsSync(dirIcon) && !fs.realpathSync(dirIcon).startsWith(fs.realpathSync(appDir))) {
    problems.push(`${DIR_ICON} points outside the package`)
  }

  const desktopEntry = readText(path.join(appDir, DESKTOP_FILE))
  const version = options.version ?? packageVersionFromDesktopEntry(desktopEntry)
  problems.push(...packageDesktopEntryProblems(desktopEntry, { version }))
  problems.push(...appRunProblems(readText(path.join(appDir, APP_RUN))))

  const floor = options['glibc-floor'] ?? GLIBC_FLOOR
  if (!parseGlibcVersion(floor)) throw new Error(`--glibc-floor ${floor} is not x.y`)
  const glibc = {}
  const glibcOver = []
  let backendBytes = null
  for (const program of ELF_PROGRAMS) {
    const file = path.join(appDir, ...program.split('/'))
    if (!fs.existsSync(file)) continue
    const bytes = fs.readFileSync(file)
    if (program === BACKEND) backendBytes = bytes
    problems.push(...elfProblems(program, elfFacts(bytes.subarray(0, 20)), fs.statSync(file).mode))
    const versions = glibcVersions(bytes)
    const newest = versions.at(-1)
    glibc[program] = newest ? newest.slice(0, newest[2] ? 3 : 2).join('.') : 'none'
    glibcOver.push(...glibcProblems(program, versions, floor))
    if (program === EXECUTABLE && bytes.includes(DEBUG_BUILD_MARKER)) {
      problems.push(
        `${EXECUTABLE} is a debug build (it carries the "${DEBUG_BUILD_MARKER}" smoke seams)`
      )
    }
  }
  // Plan 278 F3a: shipped libraries (ONNX Runtime) under the same floors,
  // plus libstdc++'s, searching only their own folder.
  for (const library of SHARED_LIBRARIES) {
    const file = path.join(appDir, ...library.split('/'))
    if (!fs.existsSync(file)) continue
    const bytes = fs.readFileSync(file)
    const versions = glibcVersions(bytes)
    const newest = versions.at(-1)
    glibc[library] = newest ? newest.slice(0, newest[2] ? 3 : 2).join('.') : 'none'
    for (const problem of sharedLibraryProblems(library, bytes, { glibcFloor: floor })) {
      if (problem.includes(' needs GLIBC_')) glibcOver.push(problem)
      else problems.push(problem)
    }
  }
  if (options.allowNewerGlibc && !options.release) {
    report.glibcWarnings = glibcOver
  } else {
    problems.push(...glibcOver)
  }

  if (options.release) {
    const releaseCheck = linuxReleaseProblems({
      allowNewerGlibc: Boolean(options.allowNewerGlibc),
      backendBinary: backendBytes,
      env: process.env
    })
    problems.push(...releaseCheck.problems)
    report.bundledOauth = releaseCheck.bundledOauth
  }

  if (options['bridge-version']) {
    problems.push(
      ...bridgeHandoffProblems({ bridgeVersion: options['bridge-version'], gpuiVersion: version })
    )
  }

  Object.assign(report, {
    version,
    files: files.length,
    glibcFloor: floor,
    glibcNeeded: glibc
  })
  return { problems, report }
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm check:gpui-packaged-app [-- --app <AppImage|AppDir>] [--version X.Y.Z] [--electron <AppImage>] [--glibc-floor X.Y] [--allow-newer-glibc] [--release] [--bridge-version X.Y.Z]'
    )
    return
  }
  if (process.platform !== 'linux') throw new Error('the Linux package is checked on Linux')
  const given = path.resolve(options.app ?? defaultApp())
  if (!fs.existsSync(given))
    throw new Error(`no package at ${given} (pnpm package:gpui:linux -- --appimage)`)
  const { problems, report } = checkLinuxPackage(given, options)
  console.log(JSON.stringify(report, null, 2))
  for (const warning of report.glibcWarnings ?? []) console.warn(`${TAG}: warning: ${warning}`)
  if (problems.length > 0) {
    for (const problem of problems) console.error(`${TAG}: ${problem}`)
    process.exitCode = 1
    return
  }
  console.log(`${TAG}: OK (${report.appImage ?? given}, ${report.version}, unsigned)`)
}

try {
  main()
} catch (error) {
  console.error(`${TAG}: ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
