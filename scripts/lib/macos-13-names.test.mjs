// The half of the macOS 13 check clippy cannot do (its half, and why there is a
// check at all, is in clippy.toml).
//
// Rust links a framework's constants and C functions by name, and dyld will not
// start a program that needs a name the system does not have. So a name macOS
// 13.0 lacks may only be looked up while running (`frame_info_key` in
// preview_screen.rs), where it is text, never used as a name in the code.

import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { join, relative } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

const ROOT = fileURLToPath(new URL('../../', import.meta.url))
const { bindings, constants, functions } = JSON.parse(
  readFileSync(join(ROOT, 'scripts/fixtures/macos-13-missing-names.json'), 'utf8')
)
const MISSING = new Set([...constants, ...functions])

/** Rust source without its comments and text. */
function codeOnly(source) {
  return source.replace(
    /\/\/[^\n]*|\/\*[\s\S]*?\*\/|\br(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\\n])'/g,
    ' '
  )
}

function missingNamesIn(source) {
  return [...new Set(codeOnly(source).match(/\w+/g) ?? [])].filter((name) => MISSING.has(name))
}

function rustFiles(folder) {
  return readdirSync(join(ROOT, folder), { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith('.rs'))
    .map((entry) => join(entry.parentPath, entry.name))
    .filter((file) => !/[\\/](target|node_modules)[\\/]/.test(relative(ROOT, file)))
}

describe('names macOS 13.0 does not have', () => {
  it('are told apart from the same names in text and comments', () => {
    const lookup =
      'let key = frame_info_key(c"SCStreamFrameInfoScreenRect"); // SCStreamFrameInfoScreenRect'
    assert.deepEqual(missingNamesIn(lookup), [])
    assert.deepEqual(missingNamesIn('let key = unsafe { SCStreamFrameInfoScreenRect };'), [
      'SCStreamFrameInfoScreenRect'
    ])
    assert.deepEqual(missingNamesIn(`let quote = '"'; use objc2_core_media::kCMTagInvalid;`), [
      'kCMTagInvalid'
    ])
  })

  it('are not linked by any of our Rust code', () => {
    const files = ['crates', 'apps/videorc', 'patches'].flatMap(rustFiles)
    assert.ok(files.length > 300, `only ${files.length} Rust files found`)
    const linked = files.flatMap((file) =>
      missingNamesIn(readFileSync(file, 'utf8')).map((name) => `${relative(ROOT, file)}: ${name}`)
    )
    assert.deepEqual(linked, [], 'the backend or the app would not start on macOS 13.0')
  })

  it('were listed from the Apple bindings we build with', () => {
    const manifests = readdirSync(join(ROOT, 'crates')).map((crate) => `crates/${crate}/Cargo.toml`)
    const used = new Set(
      [...manifests, 'apps/videorc/Cargo.toml', 'Cargo.toml'].flatMap((manifest) =>
        Array.from(
          readFileSync(join(ROOT, manifest), 'utf8').matchAll(/^(objc2-[\w-]+)\s*=/gm),
          ([, name]) => name
        )
      )
    )
    const locked = readFileSync(join(ROOT, 'Cargo.lock'), 'utf8')
    const unlisted = [...used].filter(
      (name) =>
        !bindings[name] || !locked.includes(`name = "${name}"\nversion = "${bindings[name]}"\n`)
    )
    assert.deepEqual(
      unlisted,
      [],
      'a new or updated binding can bring names macOS 13.0 lacks: see clippy.toml'
    )
  })
})
