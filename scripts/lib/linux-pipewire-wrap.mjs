// Plan 260 review 2026-11-28, I10 (#2528): libwebrtc statically links stubs
// for some libpipewire functions (`jmp *pw_x_ptr`, null until libwebrtc's own
// screen capturer initializes them). The Linux backend wraps the ones in
// `crates/videorc-backend/build.rs`'s PIPEWIRE_STUBBED with `-Wl,--wrap`
// (`linux_pipewire_shim.rs` forwards each to the real libpipewire). A stub the
// list misses still takes the backend's own call and jumps through a null
// pointer: the SIGSEGV of #2528, again, after any LiveKit bump.
//
// This reads a linked Linux backend's symbol table (`nm --defined-only`) and
// fails unless every pw_* function defined in it is wrapped and every
// wrapped one has its forwarder. Pure but for `nm` in the CLI
// (`scripts/check-linux-pipewire-wrap.mjs`).

/** PIPEWIRE_STUBBED from build.rs's source. */
export function stubbedListFromBuildRs(source) {
  const match = /const PIPEWIRE_STUBBED: \[&str; (\d+)\] = \[([^\]]*)\];/.exec(source)
  if (!match) throw new Error('build.rs has no PIPEWIRE_STUBBED list')
  const names = [...match[2].matchAll(/"([^"]+)"/g)].map((entry) => entry[1])
  if (names.length !== Number(match[1])) {
    throw new Error(`PIPEWIRE_STUBBED says ${match[1]} names and lists ${names.length}`)
  }
  return names
}

/**
 * Defined symbols from `nm --defined-only` output (`<addr> <type> <name>`, or
 * `<type> <name>` for absolute ones), with their type letter.
 */
export function definedSymbols(nmOutput) {
  const symbols = []
  for (const line of nmOutput.split('\n')) {
    const match = /^(?:[0-9a-fA-F]+\s+)?([A-Za-z])\s+(\S+)$/.exec(line.trim())
    if (match) symbols.push({ type: match[1], name: match[2].replace(/@.*$/, '') })
  }
  return symbols
}

const isCode = (type) => 'TtWwiI'.includes(type)

/**
 * The problems with a linked backend, given its defined symbols and the
 * wrapped list. Empty when every pw_* function the binary defines is wrapped
 * and every wrapped one has a `__wrap_` forwarder in it.
 */
export function pipewireWrapProblems({ symbols, stubbed }) {
  const problems = []
  if (symbols.length === 0) {
    return [
      'the binary has no symbol table (stripped?): nothing can be checked; check an unstripped build of the same commit'
    ]
  }
  const wrapped = new Set(stubbed)
  const code = symbols.filter((symbol) => isCode(symbol.type))
  const names = new Set(code.map((symbol) => symbol.name))
  const stubs = [...new Set(code.map((symbol) => symbol.name).filter((name) => /^pw_/.test(name)))]
  for (const name of stubs.sort()) {
    if (!wrapped.has(name)) {
      problems.push(
        `${name} is defined in the binary (a libwebrtc stub) but not in build.rs's PIPEWIRE_STUBBED: the backend's own ${name} calls would jump through its null pointer; add it to the list and to linux_pipewire_shim.rs`
      )
    }
  }
  for (const name of stubbed) {
    if (!names.has(`__wrap_${name}`)) {
      problems.push(
        `__wrap_${name} is not in the binary: --wrap=${name} sends calls to a forwarder that is missing (is backend_room on for this build?)`
      )
    }
  }
  return problems
}

/**
 * Wrapped names with no stub left in the binary. Expected for all of them:
 * once `--wrap` sends every reference to `__wrap_<name>`, the stubs are
 * unreferenced and the linker drops them (seen on main 741d9e0f2). A pw_*
 * function that survives the link is therefore a stub something still calls
 * unwrapped, which is what `pipewireWrapProblems` fails on.
 */
export function wrapsWithNoStubLeft({ symbols, stubbed }) {
  const defined = new Set(symbols.filter((symbol) => isCode(symbol.type)).map((s) => s.name))
  return stubbed.filter((name) => !defined.has(name))
}

/** The pw_* function symbols defined in the binary (data such as SIMD tables excluded). */
export function definedPipewireFunctions(symbols) {
  return [
    ...new Set(symbols.filter((s) => isCode(s.type) && /^pw_/.test(s.name)).map((s) => s.name))
  ].sort()
}
