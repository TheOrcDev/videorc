import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { describe, it } from 'node:test'

const root = new URL('../../', import.meta.url)
const channel = /^channel = "([^"]+)"$/m.exec(
  readFileSync(new URL('rust-toolchain.toml', root), 'utf8')
)?.[1]

// Every Rust version a workflow names, with the line that names it. A
// dtolnay/rust-toolchain step names it in `with: toolchain:` or, without that,
// in its branch; a step pinned to a commit must say it in `with:`.
function rustVersions(source) {
  const lines = source.split('\n')
  const found = []
  lines.forEach((line, index) => {
    const at = index + 1
    const action = /^(\s*)(- )?uses:\s+dtolnay\/rust-toolchain@(\S+)/.exec(line)
    if (action) {
      const indent = action[1].length + (action[2]?.length ?? 0)
      const step = []
      for (const next of lines.slice(index + 1)) {
        if (next.trim() && next.search(/\S/) < indent) break
        step.push(next)
      }
      const input = step.map((next) => /^\s+toolchain:\s+(\S+)/.exec(next)?.[1]).find(Boolean)
      found.push({ at, version: input ?? action[3] })
    }
    const rustup = /\brustup (?:toolchain install|default|override set)\s+(\S+)/.exec(line)
    if (rustup) found.push({ at, version: rustup[1] })
    const plus = /\b(?:cargo|rustc) \+(\S+)/.exec(line)
    if (plus) found.push({ at, version: plus[1] })
    const env = /\bRUSTUP_TOOLCHAIN\s*[:=]\s*(\S+)/.exec(line)
    if (env) found.push({ at, version: env[1] })
  })
  return found
}

describe('the pinned Rust version', () => {
  it('is one exact version, so a new Rust release changes nothing here', () => {
    assert.match(channel ?? '', /^\d+\.\d+\.\d+$/)
  })

  it('is the version every workflow installs', () => {
    const folder = new URL('.github/workflows/', root)
    const all = readdirSync(folder)
      .filter((name) => /\.ya?ml$/.test(name))
      .flatMap((name) =>
        rustVersions(readFileSync(new URL(name, folder), 'utf8')).map((entry) => ({
          name,
          ...entry
        }))
      )
    assert.ok(all.length > 0, 'no workflow names a Rust version')
    assert.deepEqual(
      all
        .filter(({ version }) => version !== channel)
        .map(({ name, at, version }) => `${name}:${at} ${version}`),
      []
    )
  })

  it('is read from each way a workflow can name it', () => {
    const versions = (source) => rustVersions(source).map(({ version }) => version)
    assert.deepEqual(versions('      - uses: dtolnay/rust-toolchain@stable\n'), ['stable'])
    assert.deepEqual(
      versions(
        [
          '        uses: dtolnay/rust-toolchain@4360b525 # stable',
          '        with:',
          '          toolchain: 1.2.3',
          '          targets: aarch64-apple-darwin'
        ].join('\n')
      ),
      ['1.2.3']
    )
    // The next step's input is not this step's.
    assert.deepEqual(
      versions(
        [
          '        uses: dtolnay/rust-toolchain@4360b525 # stable',
          '',
          '      - uses: other/action@v1',
          '        with:',
          '          toolchain: 1.2.3'
        ].join('\n')
      ),
      ['4360b525']
    )
    assert.deepEqual(
      versions('  rustup toolchain install stable --profile minimal\n  rustup default nightly\n'),
      ['stable', 'nightly']
    )
  })
})
