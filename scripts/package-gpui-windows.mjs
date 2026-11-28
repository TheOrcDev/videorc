#!/usr/bin/env node
// Plan 260 WC-4.2: builds the GPUI app's Windows staging folder and unsigned
// NSIS installer (`Videorc-<version>-win-x64.exe`). No signing, uploading or
// release workflow: those stay the owner's.
//
//   pnpm package:gpui:windows [-- --binaries DIR] [--out DIR] [--version X.Y.Z]
//                                [--bridge FILE] [--wer-helper FILE] [--ffmpeg DIR]
//                                [--makensis FILE] [--stage-only] [--write-latest-yml]
//
// --binaries         folder with Windows PE `Videorc.exe` and `videorc-backend.exe`
//                    (default target/release)
// --out              output directory (default target/gpui-package/windows)
// --version          release version (default apps/desktop/package.json's)
// --bridge           `videorc-mcp.exe` (default: beside binaries, else target/release)
// --wer-helper       `videorc_wer_helper.dll` (default: beside binaries, else target/release)
// --ffmpeg           bundled FFmpeg folder (default vendor/ffmpeg/windows-x64)
// --makensis         path to `makensis.exe` (auto-detected on PATH or Program Files)
// --stage-only       assemble `win-unpacked/` and `installer.nsi` without running makensis
// --write-latest-yml emit a canonical `latest.yml` beside the built installer for
//                    local updater rehearsals

import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  APP_NAME,
  BACKEND,
  BRIDGE,
  EXECUTABLE,
  STAGE_DIR,
  VERSION_FILE,
  WER_HELPER,
  bundleCopies,
  formatLatestYml,
  isWindowsPe,
  isWindowsVersion,
  matchesFilter,
  renderNsisScript,
  windowsInstallerFilename
} from './lib/gpui-windows-bundle.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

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
      case '--binaries':
      case '--out':
      case '--version':
      case '--bridge':
      case '--wer-helper':
      case '--ffmpeg':
      case '--makensis':
        options[flag.slice(2)] = value()
        break
      case '--stage-only':
        options.stageOnly = true
        break
      case '--write-latest-yml':
        options.writeLatestYml = true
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

function expandHome(file) {
  const home = process.env.USERPROFILE ?? process.env.HOME ?? ''
  return file.startsWith('~/') ? path.join(home, file.slice(2)) : file
}

function walk(dir, base = dir) {
  const files = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) {
      files.push(...walk(full, base))
    } else if (entry.isFile()) {
      files.push(path.relative(base, full).split(path.sep).join('/'))
    }
  }
  return files
}

function copyFile(from, to) {
  fs.mkdirSync(path.dirname(to), { recursive: true })
  fs.copyFileSync(from, to)
}

function findMakensis(explicit) {
  if (explicit) {
    const resolved = path.resolve(expandHome(explicit))
    if (!fs.existsSync(resolved)) {
      throw new Error(`makensis not found at ${resolved}`)
    }
    return resolved
  }
  const candidates =
    process.platform === 'win32'
      ? [
          'makensis.exe',
          path.join(process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)', 'NSIS\\makensis.exe'),
          path.join(process.env.ProgramFiles ?? 'C:\\Program Files', 'NSIS\\makensis.exe')
        ]
      : ['makensis']
  for (const candidate of candidates) {
    if (candidate.includes(path.sep)) {
      if (fs.existsSync(candidate)) return candidate
      continue
    }
    try {
      execFileSync(candidate, ['-VERSION'], { stdio: 'pipe' })
      return candidate
    } catch {
      // keep looking
    }
  }
  return null
}

function sha512Base64(file) {
  const hash = createHash('sha512')
  hash.update(fs.readFileSync(file))
  return hash.digest('base64')
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm package:gpui:windows [-- --binaries DIR] [--out DIR] [--version X.Y.Z] [--bridge FILE] [--wer-helper FILE] [--ffmpeg DIR] [--makensis FILE] [--stage-only] [--write-latest-yml]'
    )
    return
  }

  const binaries = path.resolve(expandHome(options.binaries ?? path.join(root, 'target/release')))
  const out = path.resolve(expandHome(options.out ?? path.join(root, 'target/gpui-package/windows')))
  const version =
    options.version ??
    JSON.parse(fs.readFileSync(path.join(root, 'apps/desktop/package.json'), 'utf8')).version
  if (!isWindowsVersion(version)) {
    throw new Error(`not a release version: ${JSON.stringify(version)}`)
  }
  const bridge = path.resolve(
    expandHome(
      options.bridge ??
        [path.join(binaries, BRIDGE), path.join(root, 'target/release', BRIDGE)].find((file) =>
          fs.existsSync(file)
        ) ??
        path.join(binaries, BRIDGE)
    )
  )
  const werHelper = path.resolve(
    expandHome(
      options['wer-helper'] ??
        [path.join(binaries, WER_HELPER), path.join(root, 'target/release', WER_HELPER)].find(
          (file) => fs.existsSync(file)
        ) ??
        path.join(binaries, WER_HELPER)
    )
  )
  const ffmpeg = path.resolve(
    expandHome(options.ffmpeg ?? path.join(root, 'vendor/ffmpeg/windows-x64'))
  )

  const stageDir = path.join(out, STAGE_DIR)
  const partial = path.join(out, `${STAGE_DIR}.partial`)
  fs.rmSync(partial, { recursive: true, force: true })
  fs.mkdirSync(partial, { recursive: true })

  const warnings = []
  for (const copy of bundleCopies({ root, binaries, bridge, werHelper, ffmpeg })) {
    if (!fs.existsSync(copy.from)) {
      if (copy.required) {
        throw new Error(`missing ${copy.from} (for ${copy.to})`)
      }
      warnings.push(`left out ${copy.to}: ${copy.from} is missing`)
      continue
    }
    const target = path.join(partial, ...copy.to.split('/'))
    if (!copy.files) {
      copyFile(copy.from, target)
      continue
    }
    const taken = walk(copy.from).filter((relative) =>
      matchesFilter(relative, copy.files, copy.exclude)
    )
    if (taken.length === 0 && copy.required) {
      throw new Error(`nothing to copy from ${copy.from} (for ${copy.to})`)
    }
    for (const relative of taken) {
      copyFile(
        path.join(copy.from, ...relative.split('/')),
        path.join(target, ...relative.split('/'))
      )
    }
  }

  for (const name of [EXECUTABLE, BACKEND, BRIDGE, WER_HELPER]) {
    const file = path.join(partial, name)
    if (fs.existsSync(file) && !isWindowsPe(file)) {
      throw new Error(`${name} is not a Windows PE binary`)
    }
  }

  const versionFile = path.join(partial, ...VERSION_FILE.split('/'))
  fs.mkdirSync(path.dirname(versionFile), { recursive: true })
  fs.writeFileSync(versionFile, `${version}\n`, 'utf8')

  fs.rmSync(stageDir, { recursive: true, force: true })
  fs.renameSync(partial, stageDir)

  const installerName = windowsInstallerFilename(version)
  const installerPath = path.join(out, installerName)
  const nsiPath = path.join(out, 'installer.nsi')
  const iconPath = path.join(stageDir, 'resources', 'icon.ico')
  fs.writeFileSync(
    nsiPath,
    renderNsisScript({
      version,
      stagingDir: stageDir,
      outputExe: installerPath,
      iconPath
    }),
    'utf8'
  )

  for (const warning of warnings) console.warn(`[package-gpui-windows] ${warning}`)
  console.log(`[package-gpui-windows] staged ${stageDir} (${version}, unsigned)`)
  console.log(`[package-gpui-windows] NSIS script ${nsiPath}`)

  if (options.stageOnly) {
    return
  }

  const makensis = findMakensis(options.makensis)
  if (!makensis) {
    throw new Error(
      'makensis not found on PATH or in Program Files\\NSIS. Install NSIS 3.x (e.g. `winget install NSIS.NSIS`), pass --makensis, or pass --stage-only.'
    )
  }

  execFileSync(makensis, ['/V3', nsiPath], { stdio: 'inherit' })
  if (!fs.existsSync(installerPath)) {
    throw new Error(`makensis succeeded but ${installerPath} was not created`)
  }
  console.log(`[package-gpui-windows] built ${installerPath} (${APP_NAME} ${version}, unsigned)`)

  if (options.writeLatestYml) {
    const size = fs.statSync(installerPath).size
    const sha512 = sha512Base64(installerPath)
    const latestYmlPath = path.join(out, 'latest.yml')
    fs.writeFileSync(
      latestYmlPath,
      formatLatestYml({
        version,
        filename: installerName,
        sha512,
        size,
        releaseDate: new Date().toISOString()
      }),
      'utf8'
    )
    console.log(`[package-gpui-windows] wrote ${latestYmlPath}`)
  }
}

try {
  main()
} catch (error) {
  console.error(`[package-gpui-windows] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
