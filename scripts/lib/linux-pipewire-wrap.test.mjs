import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  definedSymbols,
  pipewireWrapProblems,
  stubbedListFromBuildRs,
  definedPipewireFunctions,
  wrapsWithNoStubLeft
} from './linux-pipewire-wrap.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const stubbed = stubbedListFromBuildRs(
  readFileSync(path.join(root, 'crates/videorc-backend/build.rs'), 'utf8')
)

/** `nm --defined-only` lines for a linked backend: each stub and its forwarder. */
function nm(stubs, wraps = stubbed) {
  return [
    '0000000000401000 T main',
    '0000000000ab0000 b pw_init_ptr',
    ...stubs.map((name, i) => `0000000001${String(i).padStart(6, '0')} T ${name}`),
    ...wraps.map((name, i) => `0000000002${String(i).padStart(6, '0')} T __wrap_${name}`),
    '0000000000000000 A _end'
  ].join('\n')
}

describe('the Linux backend’s PipeWire wrap (I10 post-link check)', () => {
  it('reads build.rs’s 13 wrapped functions', () => {
    assert.equal(stubbed.length, 13)
    assert.ok(stubbed.includes('pw_init') && stubbed.includes('pw_stream_new'))
  })

  it('passes when every pw_* stub is wrapped and forwarded', () => {
    assert.deepEqual(pipewireWrapProblems({ symbols: definedSymbols(nm(stubbed)), stubbed }), [])
  })

  it('fails a stub the list misses: the null-pointer jump of #2528', () => {
    const problems = pipewireWrapProblems({
      symbols: definedSymbols(nm([...stubbed, 'pw_thread_loop_new'])),
      stubbed
    })
    assert.equal(problems.length, 1)
    assert.match(problems[0], /^pw_thread_loop_new is defined in the binary .* not in build\.rs/)
  })

  it('counts local (t) and weak (W) stubs too, and ignores data like pw_init_ptr', () => {
    const symbols = definedSymbols(
      [nm(stubbed), '0000000003000000 t pw_loop_new', '0000000003000001 W pw_main_loop_new'].join(
        '\n'
      )
    )
    assert.deepEqual(
      pipewireWrapProblems({ symbols, stubbed }).map((problem) => problem.split(' ')[0]),
      ['pw_loop_new', 'pw_main_loop_new']
    )
  })

  it('fails a wrapped name with no forwarder in the binary', () => {
    const problems = pipewireWrapProblems({
      symbols: definedSymbols(nm(stubbed, stubbed.slice(1))),
      stubbed
    })
    assert.equal(problems.length, 1)
    assert.match(problems[0], new RegExp(`^__wrap_${stubbed[0]} is not in the binary`))
  })

  it('fails closed on a stripped binary', () => {
    assert.match(pipewireWrapProblems({ symbols: [], stubbed })[0], /no symbol table/)
  })

  it('passes the real shape: the linker dropped every wrapped stub, SIMD pw_ tables remain', () => {
    // main 741d9e0f2's Linux backend: 13 forwarders, no pw_* function, 553
    // read-only pw_* tables (libvpx/dav1d constants such as pw_0to7).
    const symbols = definedSymbols(
      [nm([]), '0000000000f00000 r pw_0to7', '0000000000f00010 r pw_1024'].join('\n')
    )
    assert.deepEqual(pipewireWrapProblems({ symbols, stubbed }), [])
    assert.deepEqual(definedPipewireFunctions(symbols), [])
    assert.deepEqual(wrapsWithNoStubLeft({ symbols, stubbed }), stubbed)
  })

  it('reads symbol versions off GNU nm names and refuses a list that miscounts', () => {
    assert.deepEqual(definedSymbols('0000000000001000 T pw_init@@PIPEWIRE_0.3'), [
      { type: 'T', name: 'pw_init' }
    ])
    assert.throws(
      () => stubbedListFromBuildRs('const PIPEWIRE_STUBBED: [&str; 2] = ["pw_init"];'),
      /says 2 names and lists 1/
    )
  })
})
