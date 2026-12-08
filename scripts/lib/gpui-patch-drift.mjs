// The vendored crates (patches/gpui-pre, patches/gpui-pre-apple, patches/gpui-pre-linux,
// patches/global-hotkey) are the crates.io crate with Videorc's diff applied, and the diff lives
// beside each one (patches/<crate>.patch) so a newer release can be re-patched. This checks each
// pair still agrees: the registry crate, patched, gives every file of the vendored tree exactly
// (`pnpm check:gpui-patches`). #2704 once changed the tree without the patch.

import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join, relative, sep } from 'node:path'

/**
 * The vendored crates this repo patches, each with its diff. `copies` are files the vendored tree
 * takes from a sibling crate at the same version: the patch is against that crate's file, placed
 * at `to` (gpui-pre-linux draws text with a copy of gpui_wgpu's text system, plan 260 S0.5).
 */
export const VENDORED_CRATES = Object.freeze([
  { name: 'gpui-pre', tree: 'patches/gpui-pre', patch: 'patches/gpui-pre.patch' },
  { name: 'gpui-pre-apple', tree: 'patches/gpui-pre-apple', patch: 'patches/gpui-pre-apple.patch' },
  {
    name: 'gpui-pre-linux',
    tree: 'patches/gpui-pre-linux',
    patch: 'patches/gpui-pre-linux.patch',
    copies: [
      {
        crate: 'gpui-pre-wgpu',
        from: 'src/cosmic_text_system.rs',
        to: 'src/linux/cosmic_text_system.rs'
      }
    ]
  },
  // Not GPUI, carried the same way: the X11 shortcut thread waits on its channel.
  { name: 'global-hotkey', tree: 'patches/global-hotkey', patch: 'patches/global-hotkey.patch' }
])

/** How long the crates.io download may take. */
export const DOWNLOAD_TIMEOUT_MS = 60_000

/** Files cargo adds when it unpacks a crate; never in a vendored tree. */
export const REGISTRY_ONLY = Object.freeze([
  '.cargo-ok',
  '.cargo_vcs_info.json',
  'Cargo.toml.orig',
  'Cargo.lock'
])

/** The `version` of a crate's `[package]`, from its Cargo.toml text. */
export function packageVersion(cargoToml) {
  const pkg = String(cargoToml).split(/^\[package\]\s*$/m)[1] ?? ''
  const section = pkg.split(/^\[/m)[0]
  const match = section.match(/^version\s*=\s*"([^"]+)"/m)
  if (!match) throw new Error('Cargo.toml has no [package] version')
  return match[1]
}

/** The files a unified diff changes (its `+++ b/…` paths, without the `b/`). */
export function patchTargets(patchText) {
  const targets = []
  for (const line of String(patchText).split('\n')) {
    const match = line.match(/^\+\+\+ b\/(\S+)/)
    if (match && !targets.includes(match[1])) targets.push(match[1])
  }
  return targets
}

/** Every file under `dir`, as `/`-separated paths relative to it. */
export function listFiles(dir) {
  const out = []
  const walk = (current) => {
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      const path = join(current, entry.name)
      if (entry.isDirectory()) walk(path)
      else if (entry.isFile()) out.push(relative(dir, path).split(sep).join('/'))
    }
  }
  walk(dir)
  return out.sort()
}

/**
 * What differs between the vendored tree and the patched registry crate. The vendored tree may
 * leave registry files out (benches, docs, examples); every file it keeps must be byte-identical,
 * and every file the patch changes must be kept.
 * `vendored` and `patched` map relative paths to Buffers.
 */
export function compareTrees({ vendored, patched, targets = [] }) {
  const problems = []
  for (const [path, bytes] of vendored) {
    if (REGISTRY_ONLY.includes(path)) continue
    const expected = patched.get(path)
    if (!expected) problems.push(`${path}: in the vendored tree, not in the patched crate`)
    else if (!sameContent(expected, bytes)) problems.push(`${path}: differs from the patched crate`)
  }
  for (const path of targets) {
    if (!vendored.has(path))
      problems.push(`${path}: the patch changes it, the vendored tree lacks it`)
  }
  return problems
}

/** A file with a NUL byte is binary: compared byte for byte. */
const isBinary = (bytes) => bytes.includes(0)

/** CRLF line endings as LF (a text file's bytes, otherwise unchanged). */
export function lfBytes(bytes) {
  if (isBinary(bytes) || !bytes.includes(0x0d)) return bytes
  return Buffer.from(bytes.toString('latin1').replace(/\r\n/g, '\n'), 'latin1')
}

/**
 * Whether two files hold the same content. Text compares with CRLF read as LF: a Windows
 * `core.autocrlf=true` (a checkout, or `git apply`) writes CRLF where the crate has LF, and
 * rustc reads both the same. Binary files compare byte for byte.
 */
export function sameContent(a, b) {
  if (a.equals(b)) return true
  if (isBinary(a) || isBinary(b)) return false
  return lfBytes(a).equals(lfBytes(b))
}

const readTree = (dir) =>
  new Map(listFiles(dir).map((path) => [path, readFileSync(join(dir, path))]))

/**
 * The unpacked registry crate `name-version`: cargo's unpacked source, else its downloaded
 * `.crate`, else a download from crates.io. Returns the directory.
 */
export async function registryCrate(
  name,
  version,
  { cargoHome, scratch, fetchImpl = fetch, execFileImpl = execFileSync } = {}
) {
  const home = cargoHome ?? process.env.CARGO_HOME ?? join(homedir(), '.cargo')
  const dirName = `${name}-${version}`
  const registry = join(home, 'registry')
  const indexes = (sub) =>
    existsSync(join(registry, sub))
      ? readdirSync(join(registry, sub)).map((i) => join(registry, sub, i))
      : []
  for (const index of indexes('src')) {
    const dir = join(index, dirName)
    if (existsSync(join(dir, 'Cargo.toml'))) return dir
  }
  const into = scratch ?? mkdtempSync(join(tmpdir(), 'gpui-patch-drift-'))
  // The .crate always sits in `into` and tar runs there on its bare name: on Windows, Git's GNU
  // tar can come first on PATH and reads a drive letter (`C:\…`) as a remote host. No absolute
  // path reaches tar, whichever tar it is (bsdtar rejects `--force-local`).
  const crateName = `${dirName}.crate`
  const cached = indexes('cache')
    .map((index) => join(index, crateName))
    .find((file) => existsSync(file))
  if (cached) {
    copyFileSync(cached, join(into, crateName))
  } else {
    const url = `https://static.crates.io/crates/${name}/${crateName}`
    // A stalled crates.io must not hang `pnpm lint`.
    const response = await fetchImpl(url, { signal: AbortSignal.timeout(DOWNLOAD_TIMEOUT_MS) })
    if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`)
    writeFileSync(join(into, crateName), Buffer.from(await response.arrayBuffer()))
  }
  execFileImpl('tar', ['-xzf', crateName], { cwd: into, stdio: 'pipe' })
  return join(into, dirName)
}

/**
 * Copies `from` to a scratch folder, adds each `copies` file (`{ source, to }`, `source` an
 * absolute path), and applies `patchFile` there with `git apply`.
 */
export function patchedCopy(from, patchFile, scratch, copies = []) {
  const dir = join(scratch, 'patched')
  mkdirSync(dir, { recursive: true })
  const files = listFiles(from).map((path) => ({ source: join(from, path), to: path }))
  for (const { source, to } of [...files, ...copies]) {
    const target = join(dir, to)
    mkdirSync(join(target, '..'), { recursive: true })
    writeFileSync(target, readFileSync(source))
  }
  // GIT_CEILING_DIRECTORIES keeps git from finding a repository above the scratch folder, where
  // `git apply` would resolve the paths against that repository's root instead.
  // `-c core.autocrlf=false -c core.eol=lf`: a runner's global autocrlf (GitHub's Windows image)
  // would write the patched lines with CRLF here, outside any repository's .gitattributes.
  execFileSync(
    'git',
    ['-c', 'core.autocrlf=false', '-c', 'core.eol=lf', 'apply', '--whitespace=nowarn', patchFile],
    {
      cwd: dir,
      stdio: 'pipe',
      env: { ...process.env, GIT_CEILING_DIRECTORIES: scratch }
    }
  )
  return dir
}

/** Checks one vendored crate. Returns `{ name, version, problems }`. */
export async function checkVendoredCrate(root, spec, options = {}) {
  const tree = join(root, spec.tree)
  const patchFile = join(root, spec.patch)
  const version = packageVersion(readFileSync(join(tree, 'Cargo.toml'), 'utf8'))
  const scratch = mkdtempSync(join(tmpdir(), `gpui-patch-drift-${spec.name}-`))
  try {
    const source = await registryCrate(spec.name, version, { ...options, scratch })
    const copies = []
    for (const copy of spec.copies ?? []) {
      const into = join(scratch, 'copies', copy.crate)
      mkdirSync(into, { recursive: true })
      const sibling = await registryCrate(copy.crate, version, { ...options, scratch: into })
      if (!existsSync(join(sibling, copy.from))) {
        const problem = `${copy.to}: ${copy.crate} ${version} has no ${copy.from} to copy`
        return { name: spec.name, version, problems: [problem] }
      }
      copies.push({ source: join(sibling, copy.from), to: copy.to })
    }
    let patched
    try {
      patched = patchedCopy(source, patchFile, scratch, copies)
    } catch (error) {
      const why = String(error?.stderr ?? error?.message ?? error).trim()
      return { name: spec.name, version, problems: [`${spec.patch} does not apply: ${why}`] }
    }
    const problems = compareTrees({
      vendored: readTree(tree),
      patched: readTree(patched),
      targets: patchTargets(readFileSync(patchFile, 'utf8'))
    })
    return { name: spec.name, version, problems }
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}
