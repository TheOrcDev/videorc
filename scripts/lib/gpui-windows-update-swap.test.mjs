// Plan 260 WC-4.3 (gap B7): a failed Windows update leaves the installed
// version runnable. The installer's swap functions are read out of the real
// generated NSIS script and run, line by line, against a model install
// folder, with every rename failing in turn, every item held open, the
// staging write failing, and the process cut off after every step. The
// section around them is mirrored by `runUpdate` below and pinned line by
// line in gpui-windows-bundle.test.mjs ("stages beside the installed
// version"). With a makensis on hand (`VIDEORC_MAKENSIS`, or `makensis` on
// PATH) the script also compiles for real.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  BRIDGE,
  EXECUTABLE,
  UNINSTALLER_EXE,
  UPDATE_EXIT_CODES,
  UPDATE_SWAP_ITEMS,
  UPDATE_WORK_DIR,
  renderNsisScript
} from './gpui-windows-bundle.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

const INSTDIR = '$INSTDIR'
const WORK = `${INSTDIR}\\${UPDATE_WORK_DIR}`
const NEW = `${WORK}\\new`
const PREVIOUS = `${WORK}\\previous`
const DONE = `${WORK}\\done`

const parentOf = (p) => p.slice(0, p.lastIndexOf('\\'))
const isUnder = (p, dir) => p === dir || p.startsWith(`${dir}\\`)

class Crash extends Error {}

/**
 * A folder tree of top-level items (each item a file or a whole folder,
 * moved as one, as `Rename` does) plus the work folders. `failRename` fails
 * the n-th rename (1-based), `crashAfterRenames` stops the process once that
 * many renames have succeeded, `locked` holds items open (no rename).
 */
class ModelFolder {
  constructor(items, { failRename = [], crashAfterRenames = null, locked = [] } = {}) {
    this.items = new Map(
      Object.entries(items).map(([name, label]) => [`${INSTDIR}\\${name}`, label])
    )
    this.dirs = new Set([INSTDIR])
    this.failRename = new Set(failRename)
    this.crashAfterRenames = crashAfterRenames
    this.locked = new Set(locked.map((name) => `${INSTDIR}\\${name}`))
    this.renames = 0
    this.attempts = 0
  }

  exists(p) {
    return this.items.has(p) || [...this.dirs].some((dir) => dir === p)
  }

  createDirectory(p) {
    for (let at = p; at.startsWith(INSTDIR); at = parentOf(at)) {
      this.dirs.add(at)
      if (at === INSTDIR) break
    }
  }

  removeTree(p) {
    for (const key of [...this.items.keys()]) if (isUnder(key, p)) this.items.delete(key)
    for (const dir of [...this.dirs]) if (isUnder(dir, p) && dir !== INSTDIR) this.dirs.delete(dir)
  }

  rename(from, to) {
    this.attempts += 1
    if (this.failRename.has(this.attempts)) return false
    if (this.locked.has(from)) return false
    if (!this.exists(from) || this.exists(to) || !this.dirs.has(parentOf(to))) return false
    if (this.items.has(from)) {
      const label = this.items.get(from)
      this.items.delete(from)
      this.items.set(to, label)
      for (const lock of [...this.locked]) {
        if (lock === from) throw new Error('a locked item moved')
      }
    } else {
      for (const key of [...this.items.keys()]) {
        if (isUnder(key, from)) {
          const label = this.items.get(key)
          this.items.delete(key)
          this.items.set(to + key.slice(from.length), label)
        }
      }
      for (const dir of [...this.dirs]) {
        if (isUnder(dir, from)) {
          this.dirs.delete(dir)
          this.dirs.add(to + dir.slice(from.length))
        }
      }
    }
    this.renames += 1
    if (this.crashAfterRenames !== null && this.renames >= this.crashAfterRenames) {
      throw new Crash(`cut off after ${this.renames} renames`)
    }
    return true
  }

  /** The installed top-level items: name -> label. */
  installed() {
    const out = {}
    for (const [key, label] of this.items) {
      if (parentOf(key) === INSTDIR) out[key.slice(INSTDIR.length + 1)] = label
    }
    return out
  }
}

/** The NSIS functions of a script: name -> body lines. */
function nsisFunctions(nsi) {
  const functions = {}
  const lines = nsi.split('\n')
  for (let index = 0; index < lines.length; index += 1) {
    const match = lines[index].match(/^Function (\S+)$/)
    if (!match) continue
    const body = []
    for (index += 1; lines[index] !== 'FunctionEnd'; index += 1) body.push(lines[index].trim())
    functions[match[1]] = body
  }
  return functions
}

const unquote = (token) => {
  assert.match(token, /^"[^"]*"$/)
  return token.slice(1, -1)
}

/**
 * Runs one NSIS function against the model. Knows only the instructions the
 * swap functions may use; anything else fails the test, so the functions
 * cannot grow an instruction this model does not run.
 */
function runNsisFunction(body, folder, vars) {
  let errors = false
  const jumpPast = (from, stopAtElse) => {
    let depth = 0
    for (let at = from + 1; at < body.length; at += 1) {
      const line = body[at]
      if (line.startsWith('${If}')) depth += 1
      else if (line === '${EndIf}') {
        if (depth === 0) return at
        depth -= 1
      } else if (line === '${Else}' && depth === 0 && stopAtElse) return at
    }
    throw new Error(`unbalanced \${If} at line ${from + 1}`)
  }
  const condition = (text) => {
    if (text === '${Errors}') {
      // IfErrors checks and clears the error flag.
      const was = errors
      errors = false
      return was
    }
    let match = text.match(/^\$\{FileExists\} ("[^"]*")$/)
    if (match) return folder.exists(unquote(match[1]))
    match = text.match(/^(\$\w+) == ("[^"]*")$/)
    if (match) return (vars[match[1]] ?? '') === unquote(match[2])
    throw new Error(`condition the model does not know: ${text}`)
  }
  for (let pc = 0; pc < body.length; pc += 1) {
    const line = body[pc]
    if (line === '' || line.startsWith(';') || /^\w+:$/.test(line) || line === '${EndIf}') continue
    let match
    if ((match = line.match(/^\$\{If\} (.+)$/))) {
      if (!condition(match[1])) pc = jumpPast(pc, true)
    } else if (line === '${Else}') {
      pc = jumpPast(pc, false)
    } else if (line === 'ClearErrors') {
      errors = false
    } else if ((match = line.match(/^Rename ("[^"]*") ("[^"]*")$/))) {
      if (!folder.rename(unquote(match[1]), unquote(match[2]))) errors = true
    } else if ((match = line.match(/^CreateDirectory ("[^"]*")$/))) {
      folder.createDirectory(unquote(match[1]))
    } else if ((match = line.match(/^StrCpy (\$\w+) ("[^"]*")$/))) {
      vars[match[1]] = unquote(match[2])
    } else if ((match = line.match(/^Goto (\w+)$/))) {
      pc = body.indexOf(`${match[1]}:`)
      assert.ok(pc >= 0, `no label ${match[1]}`)
    } else {
      throw new Error(`instruction the model does not know: ${line}`)
    }
  }
}

const NSI = renderNsisScript({
  version: '0.40.0',
  stagingDir: 'C:\\build\\win-unpacked',
  outputExe: 'C:\\build\\Videorc-0.40.0-win-x64.exe',
  iconPath: 'C:\\build\\win-unpacked\\resources\\icon.ico',
  year: 2026
})
const FUNCTIONS = nsisFunctions(NSI)

/**
 * One run of the installer's Install section after the folder checks and
 * StopInstalledProcesses, as gpui-windows-bundle.mjs writes it. Returns the
 * exit code; a `Crash` is the process cut off.
 */
function runUpdate(folder, staged, { stagingFails = false } = {}) {
  const vars = {}
  const call = (name) => runNsisFunction(FUNCTIONS[name], folder, vars)
  call('VideorcRecoverInterruptedUpdate')
  if (vars.$RestoreFailed === '1') return UPDATE_EXIT_CODES.restoreIncomplete
  folder.removeTree(WORK)
  if (stagingFails) {
    folder.removeTree(WORK)
    return UPDATE_EXIT_CODES.stagingFailed
  }
  folder.createDirectory(NEW)
  for (const [name, label] of Object.entries(staged)) folder.items.set(`${NEW}\\${name}`, label)
  folder.createDirectory(PREVIOUS)
  call('VideorcSwapIn')
  if (vars.$SwapFailed === '1') {
    call('VideorcRollBack')
    if (vars.$RestoreFailed === '1') return UPDATE_EXIT_CODES.restoreIncomplete
    folder.removeTree(WORK)
    return UPDATE_EXIT_CODES.restored
  }
  if (!folder.rename(PREVIOUS, DONE)) folder.removeTree(PREVIOUS)
  folder.removeTree(WORK)
  return UPDATE_EXIT_CODES.installed
}

const versionOf = (label) => Object.fromEntries(UPDATE_SWAP_ITEMS.map((name) => [name, label]))
const N = versionOf('N')
const NEXT = versionOf('N+1')

/** How many renames a clean update makes (two per item already installed). */
function cleanRenames(installed, staged) {
  const folder = new ModelFolder(installed)
  assert.equal(runUpdate(folder, staged), UPDATE_EXIT_CODES.installed)
  return folder.attempts
}

test('the swap functions use only what the model runs, and swap every item', () => {
  for (const name of ['VideorcRecoverInterruptedUpdate', 'VideorcSwapIn', 'VideorcRollBack']) {
    assert.ok(FUNCTIONS[name], name)
  }
  for (const name of UPDATE_SWAP_ITEMS) {
    assert.ok(
      FUNCTIONS.VideorcSwapIn.includes(`Rename "${NEW}\\${name}" "${INSTDIR}\\${name}"`),
      name
    )
  }
  // Videorc.exe first, the uninstaller last (the folder check needs one of them).
  assert.equal(UPDATE_SWAP_ITEMS[0], EXECUTABLE)
  assert.equal(UPDATE_SWAP_ITEMS.at(-1), UNINSTALLER_EXE)
})

test('N updates to N+1: every item swapped, the work folder gone', () => {
  const folder = new ModelFolder(N)
  assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.installed)
  assert.deepEqual(folder.installed(), NEXT)
  assert.equal(folder.exists(WORK), false)
  assert.equal(folder.attempts, UPDATE_SWAP_ITEMS.length * 2 + 1)
})

test('an Electron install (no backend, bridge or helper beside the app) updates to N+1', () => {
  const electron = {
    [EXECUTABLE]: 'electron',
    resources: 'electron',
    [UNINSTALLER_EXE]: 'electron'
  }
  const folder = new ModelFolder(electron)
  assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.installed)
  assert.deepEqual(folder.installed(), NEXT)
})

test('a failed write while staging leaves N exactly as it was, with no rename made', () => {
  const folder = new ModelFolder(N)
  assert.equal(runUpdate(folder, NEXT, { stagingFails: true }), UPDATE_EXIT_CODES.stagingFailed)
  assert.deepEqual(folder.installed(), N)
  assert.equal(folder.attempts, 0)
  assert.equal(folder.exists(WORK), false)
})

test('a rename failing at any step of the swap puts N back, item for item', () => {
  const swapRenames = UPDATE_SWAP_ITEMS.length * 2
  for (let step = 1; step <= swapRenames; step += 1) {
    const folder = new ModelFolder(N, { failRename: [step] })
    assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.restored, `step ${step}`)
    assert.deepEqual(folder.installed(), N, `step ${step}`)
    assert.equal(folder.exists(WORK), false, `step ${step}`)
  }
})

test('any one installed item held open (a locked file) leaves N runnable', () => {
  for (const name of UPDATE_SWAP_ITEMS) {
    const folder = new ModelFolder(N, { locked: [name] })
    assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.restored, name)
    assert.deepEqual(folder.installed(), N, name)
  }
})

test('items N+1 adds are taken out again when the swap fails after placing them', () => {
  const withoutBridge = { ...N }
  delete withoutBridge[BRIDGE]
  const swapRenames = cleanRenames(withoutBridge, NEXT) - 1
  for (let step = 1; step <= swapRenames; step += 1) {
    const folder = new ModelFolder(withoutBridge, { failRename: [step] })
    assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.restored, `step ${step}`)
    assert.deepEqual(folder.installed(), withoutBridge, `step ${step}`)
  }
})

test('when putting an item back fails too, the next run restores N first, then installs N+1', () => {
  const swapRenames = UPDATE_SWAP_ITEMS.length * 2
  for (let step = 1; step <= swapRenames; step += 1) {
    // Fail the swap at `step`, then the first rename of the rollback.
    const broken = new ModelFolder(N, { failRename: [step, step + 1] })
    const code = runUpdate(broken, NEXT)
    if (code === UPDATE_EXIT_CODES.restored) continue // the rollback had nothing to undo at that rename
    assert.equal(code, UPDATE_EXIT_CODES.restoreIncomplete, `step ${step}`)
    assert.ok(broken.exists(PREVIOUS), `step ${step}: previous\\ stays for the next run`)
    const folderOk = broken.installed()
    assert.ok(EXECUTABLE in folderOk || UNINSTALLER_EXE in folderOk, `step ${step}`)

    // A next run that cannot stage still puts N back.
    const restoreOnly = cloneFolder(broken)
    assert.equal(
      runUpdate(restoreOnly, NEXT, { stagingFails: true }),
      UPDATE_EXIT_CODES.stagingFailed
    )
    assert.deepEqual(restoreOnly.installed(), N, `step ${step}: restore only`)

    // A clean next run installs N+1.
    const retry = cloneFolder(broken)
    assert.equal(runUpdate(retry, NEXT), UPDATE_EXIT_CODES.installed, `step ${step}`)
    assert.deepEqual(retry.installed(), NEXT, `step ${step}: retry`)
  }
})

const sameItems = (a, b) => {
  const keys = Object.keys(a).sort()
  return (
    JSON.stringify(keys) === JSON.stringify(Object.keys(b).sort()) &&
    keys.every((key) => a[key] === b[key])
  )
}

function cloneFolder(folder) {
  const copy = new ModelFolder({})
  copy.items = new Map(folder.items)
  copy.dirs = new Set(folder.dirs)
  return copy
}

test('cut off after any rename (power loss), the folder is never a mix once setup runs again', () => {
  const total = cleanRenames(N, NEXT)
  for (let cut = 1; cut <= total; cut += 1) {
    const folder = new ModelFolder(N, { crashAfterRenames: cut })
    assert.throws(() => runUpdate(folder, NEXT), Crash, `cut ${cut}`)
    const left = folder.installed()
    // The folder check (ValidateInstallDirCandidate) still accepts it.
    assert.ok(EXECUTABLE in left || UNINSTALLER_EXE in left, `cut ${cut}: ${JSON.stringify(left)}`)

    // Setup that can only restore leaves exactly N or exactly N+1.
    const restoreOnly = cloneFolder(folder)
    assert.equal(
      runUpdate(restoreOnly, NEXT, { stagingFails: true }),
      UPDATE_EXIT_CODES.stagingFailed
    )
    const after = restoreOnly.installed()
    assert.ok(sameItems(after, N) || sameItems(after, NEXT), `cut ${cut}: ${JSON.stringify(after)}`)

    // Setup run again installs N+1.
    const retry = cloneFolder(folder)
    assert.equal(runUpdate(retry, NEXT), UPDATE_EXIT_CODES.installed, `cut ${cut}`)
    assert.deepEqual(retry.installed(), NEXT, `cut ${cut}`)
    assert.equal(retry.exists(WORK), false, `cut ${cut}`)
  }
})

test('a half-swapped install reads as N (resources and version.txt go after the binaries)', () => {
  const resources = UPDATE_SWAP_ITEMS.indexOf('resources')
  for (const binary of ['Videorc.exe', 'videorc-backend.exe']) {
    assert.ok(UPDATE_SWAP_ITEMS.indexOf(binary) < resources, binary)
  }
})

function findMakensis() {
  const candidates = [process.env.VIDEORC_MAKENSIS, 'makensis'].filter(Boolean)
  for (const candidate of candidates) {
    try {
      execFileSync(candidate, ['-VERSION'], { stdio: 'pipe' })
      return candidate
    } catch {
      // keep looking
    }
  }
  return null
}

const makensis = findMakensis()

test(
  'the installer with the swap compiles with makensis (write and prebuilt uninstaller modes)',
  { skip: makensis ? false : 'no makensis (set VIDEORC_MAKENSIS to run it)' },
  () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'videorc-nsis-swap-'))
    try {
      const staging = path.join(dir, 'win-unpacked')
      fs.mkdirSync(path.join(staging, 'resources'), { recursive: true })
      for (const name of ['Videorc.exe', 'videorc-backend.exe']) {
        fs.writeFileSync(path.join(staging, name), `stand-in ${name}`)
      }
      fs.writeFileSync(path.join(staging, 'resources', 'version.txt'), '0.40.0\n')
      const icon = path.join(root, 'apps/desktop/build-resources/icon.ico')
      const signedUninstaller = path.join(dir, 'Uninstall Videorc.exe')
      fs.writeFileSync(signedUninstaller, 'stand-in uninstaller')
      for (const uninstaller of [
        { mode: 'write' },
        { mode: 'prebuilt', file: signedUninstaller }
      ]) {
        const out = path.join(dir, `Videorc-${uninstaller.mode}.exe`)
        const nsiPath = path.join(dir, `${uninstaller.mode}.nsi`)
        fs.writeFileSync(
          nsiPath,
          renderNsisScript({
            version: '0.40.0',
            stagingDir: staging,
            outputExe: out,
            iconPath: icon,
            uninstaller
          }),
          'utf8'
        )
        // Warnings fail the build here: an unused function or label means the swap is not wired.
        execFileSync(makensis, ['-V2', '-WX', nsiPath], { stdio: 'pipe' })
        assert.ok(fs.statSync(out).size > 0, uninstaller.mode)
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  }
)
