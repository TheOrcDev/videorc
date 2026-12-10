// W198b: a debug GPUI app on Windows compiles its DirectX shaders when it
// starts, from the gpui-pre-windows crate's own source folder, at the absolute
// path the build machine had (gpui-pre-windows src/directx_renderer.rs:
// `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/shaders.hlsl")`). A
// debug build run on another machine (the gpui-windows.yml parity job) has no
// such folder, and the app stops with "Creating DirectX render pipelines: The
// system cannot find the path specified." So the build job stages the
// crate's HLSL files with the folder they came from, and the other machine
// puts them back at exactly that path. Release builds embed compiled shaders
// and need none of this.

import { constants, copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync } from 'node:fs'
import { join, posix, win32 } from 'node:path'

export const GPUI_WINDOWS_CRATE = 'gpui-pre-windows'
export const MANIFEST_FILE = 'manifest.json'
/** The file the debug renderer opens; it `#include`s the others beside it. */
export const ENTRY_SHADER = 'shaders.hlsl'

/** The crate's source folder from `cargo metadata` output (the lockfile's one copy). */
export function findCrateDir(metadata, name = GPUI_WINDOWS_CRATE) {
  const packages = (metadata?.packages ?? []).filter((entry) => entry.name === name)
  if (packages.length !== 1) {
    throw new Error(`cargo metadata lists ${packages.length} ${name} package(s); expected one`)
  }
  const [pkg] = packages
  const dir = String(pkg.manifest_path).replace(/[\\/]Cargo\.toml$/, '')
  if (dir === pkg.manifest_path) throw new Error(`unexpected manifest path ${pkg.manifest_path}`)
  return { name, version: pkg.version, dir }
}

/** Whether the binary carries this exact text (the crate folder the renderer opens). */
export function binaryEmbeds(buffer, text) {
  return buffer.includes(Buffer.from(text, 'utf8'))
}

/** The HLSL files of the crate's `src/`; the entry shader must be one of them. */
export function shaderFiles(names) {
  const files = names.filter((name) => /\.hlsl$/i.test(name)).sort()
  if (!files.includes(ENTRY_SHADER)) {
    throw new Error(
      `the crate's src/ has no ${ENTRY_SHADER} (found: ${files.join(', ') || 'none'})`
    )
  }
  return files
}

const BARE_SHADER = /^[A-Za-z0-9_-][A-Za-z0-9._-]*\.hlsl$/i

/**
 * A manifest names a folder the restore step creates and writes into, so it
 * must be the crate's own folder: an absolute path with no `..` whose last
 * part is `gpui-pre-windows-<version>`, and files that are bare `.hlsl` names.
 * The binary check alone is not enough (a short or empty `dir` is inside any
 * binary). Returns the manifest or throws.
 */
export function checkManifest(manifest) {
  const { crate, version, dir, files } = manifest ?? {}
  if (crate !== GPUI_WINDOWS_CRATE)
    throw new Error(`manifest crate is ${crate}, not ${GPUI_WINDOWS_CRATE}`)
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+[A-Za-z0-9.+-]*$/.test(version)) {
    throw new Error(`manifest version ${version} is not a crate version`)
  }
  if (typeof dir !== 'string' || !(win32.isAbsolute(dir) || posix.isAbsolute(dir))) {
    throw new Error(`manifest dir ${JSON.stringify(dir)} is not an absolute path`)
  }
  const parts = dir.split(/[\\/]+/)
  if (parts.includes('..') || parts.includes('.')) {
    throw new Error(`manifest dir ${dir} has a . or .. segment`)
  }
  if (parts.at(-1) !== `${crate}-${version}`) {
    throw new Error(`manifest dir ${dir} is not a ${crate}-${version} folder`)
  }
  if (!Array.isArray(files) || files.length === 0) throw new Error('manifest lists no files')
  const bad = files.filter((file) => typeof file !== 'string' || !BARE_SHADER.test(file))
  if (bad.length > 0) throw new Error(`manifest files are not bare .hlsl names: ${bad.join(', ')}`)
  shaderFiles(files)
  return manifest
}

/**
 * Build job: copy the crate's HLSL files to `out/src/` and record where they
 * came from. Refuses unless the binary embeds that folder, so a staged set
 * always matches the binary it travels with.
 */
export function stageShaders({ binary, out, metadata, read = readFileSync }) {
  const crate = findCrateDir(metadata)
  if (!binaryEmbeds(read(binary), crate.dir)) {
    throw new Error(`${binary} does not embed ${crate.dir}; it was not built from this checkout`)
  }
  const files = shaderFiles(readdirSync(join(crate.dir, 'src')))
  mkdirSync(join(out, 'src'), { recursive: true })
  for (const file of files) copyFileSync(join(crate.dir, 'src', file), join(out, 'src', file))
  return checkManifest({ crate: crate.name, version: crate.version, dir: crate.dir, files })
}

/**
 * Other machine: put the staged files back at the folder the binary embeds.
 * Files already there are left alone (the same machine, or a later run);
 * returns what it wrote.
 */
export function restoreShaders({ from, binary, read = readFileSync }) {
  const manifest = checkManifest(JSON.parse(read(join(from, MANIFEST_FILE), 'utf8')))
  if (!binaryEmbeds(read(binary), manifest.dir)) {
    throw new Error(`${binary} does not embed ${manifest.dir}: these shaders are for another build`)
  }
  const files = shaderFiles(manifest.files)
  const target = join(manifest.dir, 'src')
  mkdirSync(target, { recursive: true })
  const written = []
  for (const file of files) {
    const to = join(target, file)
    try {
      copyFileSync(join(from, 'src', file), to, constants.COPYFILE_EXCL)
    } catch (error) {
      if (error?.code === 'EEXIST') continue
      throw error
    }
    written.push(to)
  }
  if (!existsSync(join(target, ENTRY_SHADER))) {
    throw new Error(`${join(target, ENTRY_SHADER)} is still missing`)
  }
  return { dir: manifest.dir, written }
}
