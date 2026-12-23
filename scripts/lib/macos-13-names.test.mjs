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

/** Where the block comment that opens at `start` ends; Rust's can nest. */
function blockCommentEnd(source, start) {
  const mark = /\/\*|\*\//g
  mark.lastIndex = start
  let depth = 0
  for (let match = mark.exec(source); match; match = mark.exec(source)) {
    depth += match[0] === '/*' ? 1 : -1
    if (depth === 0) return mark.lastIndex
  }
  return source.length
}

// Longest first: raw text (with its byte and C kinds), text, one character
// (never a lifetime, which has no closing quote), and names, so that the `r` in
// `for"` is not taken for the start of raw text.
const TOKEN =
  /\/\/[^\n]*|\/\*|(?:br|cr|r)(#*)"[\s\S]*?"\1|[bc]?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:x[\da-fA-F]{2}|u\{[^}]*\}|[^xu])|[^'\\\n])'|\w+/gu

/** The names in Rust source, without its comments and text. */
function namesIn(source) {
  const names = new Set()
  TOKEN.lastIndex = 0
  for (let match = TOKEN.exec(source); match; match = TOKEN.exec(source)) {
    if (match[0] === '/*') TOKEN.lastIndex = blockCommentEnd(source, match.index)
    else if (/^\w+$/.test(match[0])) names.add(match[0])
  }
  return names
}

function missingNamesIn(source) {
  return [...namesIn(source)].filter((name) => MISSING.has(name))
}

function rustFiles(folder) {
  return readdirSync(join(ROOT, folder), { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith('.rs'))
    .map((entry) => join(entry.parentPath, entry.name))
    .filter((file) => !/[\\/](target|node_modules)[\\/]/.test(relative(ROOT, file)))
}

describe('names macOS 13.0 does not have', () => {
  const linked = 'let key = unsafe { SCStreamFrameInfoScreenRect };'

  it('are found whatever text and comments stand around them', () => {
    for (const before of [
      '',
      `let quote = '"';`,
      `let quote = ('\\'', '\\x27', '\\u{27}', '"');`,
      `let quote = (b'\\'', b'"', b'\\x22');`,
      'let text = br#"say ""#;',
      'let text = cr#"say ""#;',
      'let text = r##"say "# and ""##;',
      'let text = c"a \\" quote";',
      '/* /* inner */ " */',
      "fn first<'a>(text: &'a str) -> &'a str { text }",
      '// one " only'
    ]) {
      assert.deepEqual(
        missingNamesIn(`${before}\n${linked}\nlet end = "x";`),
        ['SCStreamFrameInfoScreenRect'],
        before
      )
    }
  })

  it('may stand in text and comments', () => {
    for (const source of [
      'frame_info_key(c"SCStreamFrameInfoScreenRect")',
      'let text = br#"SCStreamFrameInfoScreenRect"#;',
      '// SCStreamFrameInfoScreenRect',
      '/* /* inner */ SCStreamFrameInfoScreenRect */'
    ]) {
      assert.deepEqual(missingNamesIn(source), [], source)
    }
  })

  it('are not linked by any of our Rust code', () => {
    const files = ['crates', 'apps/videorc', 'patches'].flatMap(rustFiles)
    assert.ok(files.length > 300, `only ${files.length} Rust files found`)
    const found = files.flatMap((file) =>
      missingNamesIn(readFileSync(file, 'utf8')).map((name) => `${relative(ROOT, file)}: ${name}`)
    )
    assert.deepEqual(found, [], 'the backend or the app would not start on macOS 13.0')
  })

  it('were listed from every Apple binding our packages use', () => {
    // Cargo.lock names each package's dependencies however its manifest spells
    // them. Our own packages, the patched ones too, are those with no source.
    const packages = readFileSync(join(ROOT, 'Cargo.lock'), 'utf8')
      .split('[[package]]')
      .map((entry) => ({
        name: /^name = "(.+)"/m.exec(entry)?.[1],
        version: /^version = "(.+)"/m.exec(entry)?.[1],
        ours: !/^source = /m.test(entry),
        uses: Array.from(entry.matchAll(/^ "(objc2-[\w-]+)(?: ([\d.]+))?",$/gm))
      }))
    const used = new Map()
    for (const { uses } of packages.filter(({ ours }) => ours)) {
      for (const [, name, version] of uses) {
        used.set(name, version ?? packages.find((entry) => entry.name === name).version)
      }
    }
    assert.deepEqual(
      Object.fromEntries([...used].sort(([a], [b]) => (a < b ? -1 : 1))),
      bindings,
      'a new or updated binding can bring names macOS 13.0 lacks: see clippy.toml'
    )
  })
})
