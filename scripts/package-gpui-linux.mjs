#!/usr/bin/env node
// Plan 260 S5.1c: builds the GPUI app's Linux package, UNSIGNED, for local
// runs: the runnable AppDir that mirrors S5.1a's unsigned .app and, with
// --appimage, the AppImage Electron's Linux users install
// (`Videorc-<version>-linux-x64.AppImage` and its `.sha256`), built with
// Electron's own pinned AppImage toolset. No signing, uploading or release
// workflow: those are the owner's.
//
//   pnpm package:gpui:linux [-- --binaries DIR] [--out DIR] [--version X.Y.Z]
//                              [--bridge FILE] [--ffmpeg DIR] [--onnxruntime DIR]
//                              [--appimage] [--appimage-tools DIR]
//
// --binaries  the folder with Linux ELF `Videorc` and `videorc-backend`
//             (default target/release; a CI `gpui-linux-x64` extract works)
// --out       where `Videorc/` goes (default target/gpui-package/linux)
// --version   the package's version (default apps/desktop/package.json's)
// --bridge    Connect an agent's `videorc-mcp` (default: beside the
//             binaries, else target/release); left out with a warning when
//             missing
// --ffmpeg    the bundled FFmpeg folder (default vendor/ffmpeg/linux-x64);
//             left out with a warning when missing (the backend then uses
//             the ffmpeg on PATH); --appimage requires it and the bridge, as
//             Electron's AppImage always carries FFmpeg
// --onnxruntime  the staged ONNX Runtime folder (default
//             vendor/onnxruntime/linux-x64, `pnpm onnxruntime:fetch`); left
//             out with a warning when missing (on-device models are then
//             unavailable); --appimage requires it (plan 278 F3a)
// --appimage  also pack <out>/Videorc-<version>-linux-x64.AppImage (Linux
//             x64 only) and its .sha256; read it back with
//             `pnpm check:gpui-packaged-app` (the command is printed)
// --appimage-tools  electron-builder's unpacked AppImage toolset (default:
//             APPIMAGE_TOOLS_PATH, else downloaded once into
//             target/gpui-package/appimage-tools and checked against its
//             pinned sha256); its runtime must be the pinned one either way
//
// Assembling the tree works on any host that can copy files. The binaries
// must be Linux ELF (refuses Mach-O / PE). Launch proof needs Linux:
//   <out>/Videorc/Videorc --profile <dir>
//   <out>/Videorc-<version>-linux-x64.AppImage --profile <dir>

import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  APPIMAGE_ICON,
  APPIMAGE_TOOLSET,
  APP_RUN,
  BACKEND,
  BRIDGE,
  DESKTOP_FILE,
  DESKTOP_ICON_FILE,
  DIR_ICON,
  EXECUTABLE,
  PACKAGE_DIR,
  SYMBOLS_DIR,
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
} from './lib/gpui-linux-package.mjs'
import {
  SYMBOLS_MANIFEST_FILENAME,
  buildSymbolsManifest,
  findOwnTextSymbolAddressesFromNm,
  parseElfDebugLineSizeFromReadelf,
  parseElfGnuBuildIdFromReadelf,
  parseOwnSourceLocationFromAddr2line,
  readPackagedBinaryIds,
  resolveBuildSourceCommit,
  scanFilesForBundledSecrets,
  verifyBinariesMatchSymbolsManifest
} from './lib/gpui-release-symbols.mjs'
import { formatSha256File } from './lib/linux-alpha-release.mjs'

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
      case '--ffmpeg':
      case '--onnxruntime':
      case '--appimage-tools':
      case '--source-commit':
        options[flag.slice(2)] = value()
        break
      case '--appimage':
        options.appimage = true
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
  return file.startsWith('~/') ? path.join(process.env.HOME ?? '', file.slice(2)) : file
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
  fs.chmodSync(to, fs.statSync(from).mode & 0o777)
}

function sha256File(file) {
  return createHash('sha256').update(fs.readFileSync(file)).digest('hex')
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: 'utf8', ...options })
  if (result.status !== 0) {
    const reason = result.error?.message ?? (result.stderr || result.stdout || '').trim()
    throw new Error(`${path.basename(command)} failed (${result.status}): ${reason}`)
  }
  return result
}

/**
 * electron-builder's AppImage toolset, unpacked: a folder given (argument or
 * APPIMAGE_TOOLS_PATH, as electron-builder reads it), else the pinned
 * tarball downloaded once into `target/` and checked against its sha256.
 * Either way the x64 runtime must be the pinned one.
 */
async function appImageTools(given) {
  let dir = given ? path.resolve(expandHome(given)) : null
  if (!dir) {
    dir = path.join(
      root,
      'target/gpui-package/appimage-tools',
      APPIMAGE_TOOLSET.sha256.slice(0, 16)
    )
    if (!fs.existsSync(path.join(dir, APPIMAGE_TOOLSET.runtime))) {
      const archive = `${dir}.tar.gz`
      fs.mkdirSync(path.dirname(dir), { recursive: true })
      if (!fs.existsSync(archive) || sha256File(archive) !== APPIMAGE_TOOLSET.sha256) {
        console.log(`[package-gpui-linux] downloading ${APPIMAGE_TOOLSET.url}`)
        const response = await fetch(APPIMAGE_TOOLSET.url)
        if (!response.ok) throw new Error(`toolset download: HTTP ${response.status}`)
        fs.writeFileSync(`${archive}.partial`, Buffer.from(await response.arrayBuffer()))
        fs.renameSync(`${archive}.partial`, archive)
      }
      const digest = sha256File(archive)
      if (digest !== APPIMAGE_TOOLSET.sha256) {
        fs.rmSync(archive, { force: true })
        throw new Error(
          `the AppImage toolset's sha256 is ${digest}, pinned ${APPIMAGE_TOOLSET.sha256}`
        )
      }
      const partial = `${dir}.partial`
      fs.rmSync(partial, { recursive: true, force: true })
      fs.mkdirSync(partial, { recursive: true })
      run('tar', ['-xzf', archive, '-C', partial])
      fs.rmSync(dir, { recursive: true, force: true })
      fs.renameSync(partial, dir)
    }
  }
  const runtime = path.join(dir, APPIMAGE_TOOLSET.runtime)
  if (!fs.existsSync(runtime)) throw new Error(`no ${APPIMAGE_TOOLSET.runtime} in ${dir}`)
  const runtimeDigest = sha256File(runtime)
  if (runtimeDigest !== APPIMAGE_TOOLSET.runtimeSha256) {
    throw new Error(
      `${runtime} is not the pinned type2-runtime (sha256 ${runtimeDigest}, pinned ${APPIMAGE_TOOLSET.runtimeSha256})`
    )
  }
  return {
    runtime,
    mksquashfs: path.join(dir, APPIMAGE_TOOLSET.mksquashfs),
    desktopFileValidate: path.join(dir, APPIMAGE_TOOLSET.desktopFileValidate)
  }
}

/**
 * Packs the AppDir the way electron-builder packs Electron's
 * (`appImageUtil.js`): squashfs at the runtime's length, then the runtime
 * written over the first bytes, executable. No blockmap: Linux has no
 * update feed for either app (plan 257 S19).
 */
async function buildAppImage({ packageRoot, out, version, toolsDir }) {
  if (process.platform !== 'linux' || process.arch !== 'x64') {
    throw new Error(
      '--appimage packs on Linux x64 (the runtime and mksquashfs are Linux x64 programs)'
    )
  }
  const tools = await appImageTools(toolsDir)
  run(tools.desktopFileValidate, [path.join(packageRoot, DESKTOP_FILE)])
  const name = appImageFileName(version)
  const output = path.join(out, name)
  const partial = `${output}.partial`
  fs.rmSync(partial, { force: true })
  const runtime = fs.readFileSync(tools.runtime)
  run(
    tools.mksquashfs,
    mksquashfsArgs({ stageDir: packageRoot, output: partial, offset: runtime.length }),
    { cwd: packageRoot }
  )
  const handle = fs.openSync(partial, 'r+')
  try {
    fs.writeSync(handle, runtime, 0, runtime.length, 0)
  } finally {
    fs.closeSync(handle)
  }
  fs.chmodSync(partial, 0o755)
  fs.renameSync(partial, output)
  const digest = sha256File(output)
  fs.writeFileSync(`${output}.sha256`, formatSha256File({ sha256: digest, filename: name }))
  return { output, sha256: digest, size: fs.statSync(output).size }
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'pnpm package:gpui:linux [-- --binaries DIR] [--out DIR] [--version X.Y.Z] [--bridge FILE] [--ffmpeg DIR] [--onnxruntime DIR]'
    )
    return
  }

  const binaries = path.resolve(expandHome(options.binaries ?? path.join(root, 'target/release')))
  const out = path.resolve(expandHome(options.out ?? path.join(root, 'target/gpui-package/linux')))
  const version =
    options.version ??
    JSON.parse(fs.readFileSync(path.join(root, 'apps/desktop/package.json'), 'utf8')).version
  if (!isPackageVersion(version)) {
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
  const ffmpeg = path.resolve(
    expandHome(options.ffmpeg ?? path.join(root, 'vendor/ffmpeg/linux-x64'))
  )
  const onnxruntime = path.resolve(
    expandHome(options.onnxruntime ?? path.join(root, 'vendor/onnxruntime/linux-x64'))
  )

  const packageRoot = path.join(out, PACKAGE_DIR)
  const partial = path.join(out, `${PACKAGE_DIR}.partial`)
  fs.rmSync(partial, { recursive: true, force: true })
  fs.mkdirSync(partial, { recursive: true })

  const warnings = []
  for (const copy of packageCopies({ root, binaries, bridge, ffmpeg, onnxruntime })) {
    if (!fs.existsSync(copy.from)) {
      if (copy.required || options.appimage) {
        throw new Error(`missing ${copy.from} (for ${copy.to})`)
      }
      warnings.push(`left out ${copy.to}: ${copy.from} is missing`)
      continue
    }
    const target = path.join(partial, copy.to)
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

  for (const name of [EXECUTABLE, BACKEND, BRIDGE]) {
    const file = path.join(partial, name)
    if (fs.existsSync(file) && !isElf(file)) {
      throw new Error(`${name} is not a Linux ELF executable (need Linux binaries)`)
    }
  }

  // Plan 280: split debug/symbol tables into `<out>/symbols/<name>.debug`
  // (outside the AppDir/AppImage) and strip the staged ELF binaries so crash
  // reports stay offline-symbolicatable without shipping symbol tables.
  const symbolsDir = path.join(out, SYMBOLS_DIR)
  const symbolsArchive = path.join(out, symbolsArchiveFileName(version))
  const symbolsManifestPath = path.join(out, SYMBOLS_MANIFEST_FILENAME)
  let symbolsWritten = false
  if (process.platform === 'linux') {
    const symbolsPartial = path.join(out, `${SYMBOLS_DIR}.partial`)
    fs.rmSync(symbolsPartial, { recursive: true, force: true })
    fs.mkdirSync(symbolsPartial, { recursive: true })
    const manifestEntries = []
    const debugFiles = []
    for (const name of [EXECUTABLE, BACKEND, BRIDGE]) {
      const file = path.join(partial, name)
      if (!fs.existsSync(file)) continue
      const debugFile = path.join(symbolsPartial, `${name}.debug`)
      const args = splitAndStripElfArgs({ binary: file, debugFile })
      run('objcopy', args.extract)
      fs.chmodSync(debugFile, 0o644)
      run('objcopy', args.strip)
      const binaryId = parseElfGnuBuildIdFromReadelf(run('readelf', ['-n', file]).stdout)
      const debugId = parseElfGnuBuildIdFromReadelf(run('readelf', ['-n', debugFile]).stdout)
      if (!binaryId || binaryId !== debugId) {
        throw new Error(
          `${name} GNU Build ID mismatch after symbol split (binary=${binaryId}, debug=${debugId})`
        )
      }
      const debugLineBytes = parseElfDebugLineSizeFromReadelf(
        run('readelf', ['-S', '-W', debugFile]).stdout
      )
      if (debugLineBytes <= 0) {
        throw new Error(
          `${debugFile} has no .debug_line line table (refusing to archive empty symbols)`
        )
      }
      // Confirm our own crate's functions (not just Rust's std library) resolve
      // to a real apps/ or crates/ .rs file and positive line number.
      const sampleAddrs = await findOwnTextSymbolAddressesFromNm({
        filePath: debugFile,
        binaryName: name,
        limit: 128
      })
      if (sampleAddrs.length === 0) {
        throw new Error(
          `${debugFile} has no Videorc text symbols in nm output (refusing to archive symbols)`
        )
      }
      const ownLoc = parseOwnSourceLocationFromAddr2line(
        run('addr2line', ['-f', '-C', '-e', debugFile, ...sampleAddrs]).stdout
      )
      if (!ownLoc) {
        throw new Error(
          `${debugFile} failed own-crate line-number verification (addr2line resolved no apps/ or crates/ .rs:line for ${name})`
        )
      }
      manifestEntries.push({
        binary: name,
        symbolFile: `${SYMBOLS_DIR}/${name}.debug`,
        idKind: 'elf-gnu-build-id',
        id: binaryId,
        sizeBytes: fs.statSync(debugFile).size,
        sha256: sha256File(debugFile)
      })
      debugFiles.push(debugFile)
      symbolsWritten = true
    }
    const secretScan = await scanFilesForBundledSecrets({ files: debugFiles })
    if (!secretScan.ok) {
      throw new Error(
        `refusing to package Linux symbols (bundled OAuth secret detected):\n- ${secretScan.findings.join('\n- ')}`
      )
    }
    fs.rmSync(symbolsDir, { recursive: true, force: true })
    fs.renameSync(symbolsPartial, symbolsDir)
    if (symbolsWritten) {
      const archivePartial = `${symbolsArchive}.partial`
      fs.rmSync(archivePartial, { force: true })
      run('tar', ['-czf', archivePartial, '-C', out, SYMBOLS_DIR])
      fs.renameSync(archivePartial, symbolsArchive)
      const sourceCommit = resolveBuildSourceCommit({
        explicit: options['source-commit'] ?? null,
        repoRoot: root
      })
      const manifest = buildSymbolsManifest({
        platform: 'linux',
        version,
        sourceCommit,
        archive: path.basename(symbolsArchive),
        archiveSha256: sha256File(symbolsArchive),
        archiveSizeBytes: fs.statSync(symbolsArchive).size,
        entries: manifestEntries
      })
      fs.writeFileSync(symbolsManifestPath, `${JSON.stringify(manifest, null, 2)}\n`)
    }
  }

  fs.writeFileSync(path.join(partial, DESKTOP_FILE), desktopEntryText({ version }))
  const appRun = path.join(partial, APP_RUN)
  fs.writeFileSync(appRun, appRunScript())
  fs.chmodSync(appRun, 0o755)
  // The AppImage spec's icons, as electron-builder lays them out: the theme
  // icon under usr/share and `.DirIcon` at the root (a relative link).
  copyFile(path.join(partial, DESKTOP_ICON_FILE), path.join(partial, ...APPIMAGE_ICON.split('/')))
  fs.symlinkSync(DESKTOP_ICON_FILE, path.join(partial, DIR_ICON))

  fs.rmSync(packageRoot, { recursive: true, force: true })
  fs.renameSync(partial, packageRoot)

  for (const warning of warnings) console.warn(`[package-gpui-linux] ${warning}`)
  console.log(`[package-gpui-linux] ${packageRoot} (${version}, unsigned)`)
  console.log(`[package-gpui-linux] binaries from ${binaries}`)
  if (symbolsWritten) {
    console.log(`[package-gpui-linux] symbols in ${symbolsDir} (${symbolsArchive})`)
  }
  console.log(
    `[package-gpui-linux] run on Linux: "${path.join(packageRoot, EXECUTABLE)}" --profile <dir>`
  )
  if (!options.appimage) {
    console.log(`[package-gpui-linux] add --appimage for ${appImageFileName(version)}`)
    return
  }
  const appImage = await buildAppImage({
    packageRoot,
    out,
    version,
    toolsDir: options['appimage-tools'] ?? process.env.APPIMAGE_TOOLS_PATH?.trim() ?? null
  })
  if (symbolsWritten && fs.existsSync(symbolsManifestPath)) {
    // Plan 280: extract the packed AppImage right here on Linux, verify every
    // binary's ELF GNU Build ID matches the symbols manifest, and bind the
    // finished AppImage's SHA-256 into symbols-manifest.json so the release Mac
    // publisher can verify symbols by hash without running the AppImage.
    const packedIds = readPackagedBinaryIds('linux', appImage.output)
    const rawManifest = JSON.parse(fs.readFileSync(symbolsManifestPath, 'utf8'))
    const verdict = verifyBinariesMatchSymbolsManifest({
      manifest: rawManifest,
      binaryIds: packedIds,
      expectedPlatform: 'linux',
      expectedVersion: version,
      expectedSourceCommit: rawManifest.sourceCommit ?? null
    })
    if (!verdict.ok) {
      throw new Error(
        `packed AppImage ELF build IDs do not match ${SYMBOLS_MANIFEST_FILENAME}:\n- ${verdict.problems.join('\n- ')}`
      )
    }
    const boundManifest = buildSymbolsManifest({
      ...rawManifest,
      artifactSha256: appImage.sha256
    })
    fs.writeFileSync(symbolsManifestPath, `${JSON.stringify(boundManifest, null, 2)}\n`)
    console.log(
      `[package-gpui-linux] verified AppImage ELF build IDs and bound artifactSha256 into ${SYMBOLS_MANIFEST_FILENAME}`
    )
  }
  console.log(
    `[package-gpui-linux] ${appImage.output} (${appImage.size} bytes, sha256 ${appImage.sha256}, unsigned)`
  )
  console.log(
    `[package-gpui-linux] check it: pnpm check:gpui-packaged-app -- --app "${appImage.output}" --version ${version}`
  )
}

try {
  await main()
} catch (error) {
  console.error(`[package-gpui-linux] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
}
