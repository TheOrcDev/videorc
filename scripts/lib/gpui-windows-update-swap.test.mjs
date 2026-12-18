// Plan 260 WC-4.3 (gap B7): a failed Windows update leaves the installed
// version runnable. The installer's swap functions are read out of the real
// generated NSIS script and run, line by line, against a model install
// folder: every step failing in turn, every item held open, the staging
// write failing, and the process cut off after every step (and again while
// the next run puts things back). The section around the functions is
// mirrored by `runUpdate` below and pinned line by line in
// gpui-windows-bundle.test.mjs ("stages beside the installed version"). With
// a makensis on hand (`VIDEORC_MAKENSIS`) the script also compiles for real.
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
  WER_HELPER,
  renderNsisScript
} from './gpui-windows-bundle.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

const INSTDIR = '$INSTDIR'
const WORK = `${INSTDIR}\\${UPDATE_WORK_DIR}`
const NEW = `${WORK}\\new`
const PREVIOUS = `${WORK}\\previous`
const PLACING = `${WORK}\\placing`
const SWAPPED = `${WORK}\\swapped`
const DONE = `${WORK}\\done`

const parentOf = (p) => p.slice(0, p.lastIndexOf('\\'))
const isUnder = (p, dir) => p === dir || p.startsWith(`${dir}\\`)
const full = (p) => (p.startsWith(INSTDIR) ? p : `${INSTDIR}\\${p}`)

class Crash extends Error {}

/**
 * A folder tree: items (a file, or a whole folder moved as one, as `Rename`
 * does) with a label, and plain folders (the work folders and the marks).
 * - `failRename`: the n-th rename attempt fails (1-based).
 * - `failCreate`: creating these folders fails.
 * - `crashAfter`: the process stops once this many changes were made.
 * - `locked`: these paths are held open: they cannot be renamed or removed,
 *   nor can a folder holding one.
 */
class ModelFolder {
  constructor(
    items = {},
    { failRename = [], failCreate = [], crashAfter = null, locked = [] } = {}
  ) {
    this.items = new Map(Object.entries(items).map(([name, label]) => [full(name), label]))
    this.dirs = new Set([INSTDIR])
    this.failRename = new Set(failRename)
    this.failCreate = new Set(failCreate)
    this.crashAfter = crashAfter
    this.locked = new Set(locked.map(full))
    this.changes = 0
    this.renameAttempts = 0
  }

  changed() {
    this.changes += 1
    if (this.crashAfter !== null && this.changes >= this.crashAfter) {
      throw new Crash(`cut off after ${this.changes} changes`)
    }
  }

  exists(p) {
    return (
      this.items.has(p) ||
      this.dirs.has(p) ||
      [...this.items.keys()].some((key) => isUnder(key, p)) ||
      [...this.dirs].some((dir) => isUnder(dir, p))
    )
  }

  /** Whether `p` is held open, or a folder holding something held open. */
  holdsLock(p) {
    return [...this.locked].some((lock) => isUnder(lock, p) && this.items.has(lock))
  }

  hasChildren(dir) {
    return (
      [...this.items.keys()].some((key) => key !== dir && isUnder(key, dir)) ||
      [...this.dirs].some((other) => other !== dir && isUnder(other, dir))
    )
  }

  createDirectory(p) {
    if (this.failCreate.has(p)) return false
    if (this.dirs.has(p)) return true
    for (let at = p; at !== INSTDIR; at = parentOf(at)) this.dirs.add(at)
    this.changed()
    return true
  }

  /** `RMDir /r`: everything under `p` that is not held open goes. */
  removeTree(p) {
    let removed = false
    for (const key of [...this.items.keys()]) {
      if (isUnder(key, p) && !this.holdsLock(key)) {
        this.items.delete(key)
        removed = true
      }
    }
    for (const dir of [...this.dirs].sort((a, b) => b.length - a.length)) {
      if (dir !== INSTDIR && isUnder(dir, p) && !this.hasChildren(dir)) {
        this.dirs.delete(dir)
        removed = true
      }
    }
    if (removed) this.changed()
    return !this.exists(p)
  }

  /** `RMDir` (not recursive): an empty folder only. */
  removeEmptyDir(p) {
    if (!this.dirs.has(p) || this.hasChildren(p)) return false
    this.dirs.delete(p)
    this.changed()
    return true
  }

  rename(from, to) {
    this.renameAttempts += 1
    if (this.failRename.has(this.renameAttempts)) return false
    if (this.holdsLock(from)) return false
    if (!this.exists(from) || this.exists(to) || !this.dirs.has(parentOf(to))) return false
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
    this.changed()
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

  clone({ locked = [], crashAfter = null } = {}) {
    const copy = new ModelFolder({}, { locked, crashAfter })
    copy.items = new Map(this.items)
    copy.dirs = new Set(this.dirs)
    return copy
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
 * cannot grow an instruction this model does not run. `state` carries the
 * variables and the error flag (both global in NSIS) across `Call`s.
 */
function runNsisFunction(functions, name, folder, state) {
  const body = functions[name]
  assert.ok(body, `no function ${name}`)
  const jumpPast = (from, stopAtElse) => {
    let depth = 0
    for (let at = from + 1; at < body.length; at += 1) {
      const line = body[at]
      if (line.startsWith('${If}') || line.startsWith('${IfNot}')) depth += 1
      else if (line === '${EndIf}') {
        if (depth === 0) return at
        depth -= 1
      } else if (line === '${Else}' && depth === 0 && stopAtElse) return at
    }
    throw new Error(`unbalanced \${If} at line ${from + 1} of ${name}`)
  }
  const condition = (text) => {
    if (text === '${Errors}') {
      // IfErrors checks and clears the error flag.
      const was = state.errors
      state.errors = false
      return was
    }
    let match = text.match(/^\$\{FileExists\} ("[^"]*")$/)
    if (match) return folder.exists(unquote(match[1]))
    match = text.match(/^(\$\w+) == ("[^"]*")$/)
    if (match) return (state.vars[match[1]] ?? '') === unquote(match[2])
    throw new Error(`condition the model does not know: ${text}`)
  }
  for (let pc = 0; pc < body.length; pc += 1) {
    const line = body[pc]
    if (line === '' || line.startsWith(';') || /^\w+:$/.test(line) || line === '${EndIf}') continue
    let match
    if ((match = line.match(/^\$\{(If|IfNot)\} (.+)$/))) {
      const holds = condition(match[2])
      if (match[1] === 'If' ? !holds : holds) pc = jumpPast(pc, true)
    } else if (line === '${Else}') {
      pc = jumpPast(pc, false)
    } else if (line === 'ClearErrors') {
      state.errors = false
    } else if ((match = line.match(/^Rename ("[^"]*") ("[^"]*")$/))) {
      if (!folder.rename(unquote(match[1]), unquote(match[2]))) state.errors = true
    } else if ((match = line.match(/^CreateDirectory ("[^"]*")$/))) {
      if (!folder.createDirectory(unquote(match[1]))) state.errors = true
    } else if ((match = line.match(/^RMDir \/r ("[^"]*")$/))) {
      if (!folder.removeTree(unquote(match[1]))) state.errors = true
    } else if ((match = line.match(/^RMDir ("[^"]*")$/))) {
      if (!folder.removeEmptyDir(unquote(match[1]))) state.errors = true
    } else if ((match = line.match(/^StrCpy (\$\w+) ("[^"]*")$/))) {
      state.vars[match[1]] = unquote(match[2])
    } else if ((match = line.match(/^Goto (\w+)$/))) {
      pc = body.indexOf(`${match[1]}:`)
      assert.ok(pc >= 0, `no label ${match[1]} in ${name}`)
    } else if ((match = line.match(/^Call (\w+)$/))) {
      runNsisFunction(functions, match[1], folder, state)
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
  const state = { vars: {}, errors: false }
  const call = (name) => runNsisFunction(FUNCTIONS, name, folder, state)
  call('VideorcRecoverInterruptedUpdate')
  if (state.vars.$RestoreFailed === '1') return UPDATE_EXIT_CODES.restoreIncomplete
  call('VideorcClearWork')
  if (folder.exists(WORK)) return UPDATE_EXIT_CODES.stagingFailed
  if (stagingFails) {
    folder.removeTree(WORK)
    return UPDATE_EXIT_CODES.stagingFailed
  }
  folder.dirs.add(WORK)
  folder.dirs.add(NEW)
  for (const [name, label] of Object.entries(staged)) folder.items.set(`${NEW}\\${name}`, label)
  if (!folder.createDirectory(PREVIOUS)) {
    folder.removeTree(WORK)
    return UPDATE_EXIT_CODES.stagingFailed
  }
  call('VideorcSwapIn')
  if (state.vars.$SwapFailed === '1') {
    call('VideorcRestorePrevious')
    if (state.vars.$RestoreFailed === '1') return UPDATE_EXIT_CODES.restoreIncomplete
    call('VideorcClearWork')
    return UPDATE_EXIT_CODES.restored
  }
  folder.rename(PREVIOUS, DONE)
  call('VideorcClearWork')
  return UPDATE_EXIT_CODES.installed
}

const versionOf = (label, names = UPDATE_SWAP_ITEMS) =>
  Object.fromEntries(names.map((name) => [name, label]))
const N = versionOf('N')
const NEXT = versionOf('N+1')
const AFTER_NEXT = versionOf('N+2')
const withoutBridge = versionOf(
  'N',
  UPDATE_SWAP_ITEMS.filter((name) => name !== BRIDGE)
)
const fewest = versionOf(
  'N',
  UPDATE_SWAP_ITEMS.filter((name) => name !== BRIDGE && name !== WER_HELPER)
)
const electron = { [EXECUTABLE]: 'electron', resources: 'electron', [UNINSTALLER_EXE]: 'electron' }
/** Installs to start from: every item, one fewer, two fewer, an Electron folder. */
const STARTS = { full: N, 'no bridge': withoutBridge, 'no bridge or helper': fewest, electron }

const sameItems = (a, b) => {
  const keys = Object.keys(a).sort()
  return (
    JSON.stringify(keys) === JSON.stringify(Object.keys(b).sort()) &&
    keys.every((key) => a[key] === b[key])
  )
}

/** How many changes and renames a clean update makes. */
function cleanRun(installed, staged) {
  const folder = new ModelFolder(installed)
  assert.equal(runUpdate(folder, staged), UPDATE_EXIT_CODES.installed)
  return { changes: folder.changes, renames: folder.renameAttempts }
}

test('the swap functions use only what the model runs, and mark each item before placing it', () => {
  for (const name of [
    'VideorcSwapIn',
    'VideorcRestorePrevious',
    'VideorcRecoverInterruptedUpdate',
    'VideorcClearWork'
  ]) {
    assert.ok(FUNCTIONS[name], name)
  }
  const swap = FUNCTIONS.VideorcSwapIn
  for (const name of UPDATE_SWAP_ITEMS) {
    const placing = swap.indexOf(`CreateDirectory "${PLACING}\\${name}"`)
    assert.ok(swap.indexOf(`Rename "${INSTDIR}\\${name}" "${PREVIOUS}\\${name}"`) < placing, name)
    assert.ok(placing < swap.indexOf(`Rename "${NEW}\\${name}" "${INSTDIR}\\${name}"`), name)
  }
  assert.ok(
    swap.indexOf(`CreateDirectory "${SWAPPED}"`) >
      swap.indexOf(`Rename "${NEW}\\${UNINSTALLER_EXE}" "${INSTDIR}\\${UNINSTALLER_EXE}"`),
    'the swapped mark comes after the last item'
  )
  // Videorc.exe first, the uninstaller last (the folder check needs one of them).
  assert.equal(UPDATE_SWAP_ITEMS[0], EXECUTABLE)
  assert.equal(UPDATE_SWAP_ITEMS.at(-1), UNINSTALLER_EXE)
})

test('N updates to N+1 from every kind of install: every item swapped, the work folder gone', () => {
  for (const [kind, start] of Object.entries(STARTS)) {
    const folder = new ModelFolder(start)
    assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.installed, kind)
    assert.deepEqual(folder.installed(), NEXT, kind)
    assert.equal(folder.exists(WORK), false, kind)
  }
})

test('a failed write while staging leaves N exactly as it was, with no rename made', () => {
  const folder = new ModelFolder(N)
  assert.equal(runUpdate(folder, NEXT, { stagingFails: true }), UPDATE_EXIT_CODES.stagingFailed)
  assert.deepEqual(folder.installed(), N)
  assert.equal(folder.renameAttempts, 0)
  assert.equal(folder.exists(WORK), false)
})

test('any rename of the swap failing puts N back, item for item, from every kind of install', () => {
  for (const [kind, start] of Object.entries(STARTS)) {
    // The swap's renames come before the section's own rename of previous\.
    const swapRenames = cleanRun(start, NEXT).renames - 1
    for (let step = 1; step <= swapRenames; step += 1) {
      const folder = new ModelFolder(start, { failRename: [step] })
      assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.restored, `${kind} step ${step}`)
      assert.ok(sameItems(folder.installed(), start), `${kind} step ${step}`)
      assert.equal(folder.exists(WORK), false, `${kind} step ${step}`)
    }
  }
})

test('a mark that cannot be made (placing or swapped) puts N back too', () => {
  const marks = [PLACING, ...UPDATE_SWAP_ITEMS.map((name) => `${PLACING}\\${name}`), SWAPPED]
  for (const mark of marks) {
    const folder = new ModelFolder(N, { failCreate: [mark] })
    assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.restored, mark)
    assert.deepEqual(folder.installed(), N, mark)
  }
})

test('any one installed item held open (a locked file) leaves N runnable', () => {
  for (const name of UPDATE_SWAP_ITEMS) {
    const folder = new ModelFolder(N, { locked: [name] })
    assert.equal(runUpdate(folder, NEXT), UPDATE_EXIT_CODES.restored, name)
    assert.deepEqual(folder.installed(), N, name)
  }
})

test('when putting an item back fails too, the next run restores N first, then installs N+1', () => {
  for (const [kind, start] of Object.entries(STARTS)) {
    const swapRenames = cleanRun(start, NEXT).renames - 1
    for (let step = 1; step <= swapRenames; step += 1) {
      // Fail the swap at `step`, then the restore's first rename.
      const broken = new ModelFolder(start, { failRename: [step, step + 1] })
      const code = runUpdate(broken, NEXT)
      if (code === UPDATE_EXIT_CODES.restored) continue // the restore had nothing to rename first
      assert.equal(code, UPDATE_EXIT_CODES.restoreIncomplete, `${kind} step ${step}`)
      assert.ok(broken.exists(PREVIOUS), `${kind} step ${step}: previous\\ stays for the next run`)

      const restoreOnly = broken.clone()
      assert.equal(
        runUpdate(restoreOnly, NEXT, { stagingFails: true }),
        UPDATE_EXIT_CODES.stagingFailed,
        `${kind} step ${step}`
      )
      assert.ok(sameItems(restoreOnly.installed(), start), `${kind} step ${step}: restore only`)

      const retry = broken.clone()
      assert.equal(runUpdate(retry, NEXT), UPDATE_EXIT_CODES.installed, `${kind} step ${step}`)
      assert.deepEqual(retry.installed(), NEXT, `${kind} step ${step}: retry`)
    }
  }
})

test('cut off after any change (power loss), setup run again leaves exactly N or exactly N+1', () => {
  for (const [kind, start] of Object.entries(STARTS)) {
    const total = cleanRun(start, NEXT).changes
    for (let cut = 1; cut <= total; cut += 1) {
      const folder = new ModelFolder(start, { crashAfter: cut })
      assert.throws(() => runUpdate(folder, NEXT), Crash, `${kind} cut ${cut}`)
      const left = folder.installed()
      // The folder check (ValidateInstallDirCandidate) still accepts it.
      assert.ok(
        EXECUTABLE in left || UNINSTALLER_EXE in left,
        `${kind} cut ${cut}: ${JSON.stringify(left)}`
      )

      // Setup that can only restore: exactly N (items only N+1 has taken
      // out again) or, once the swapped mark is down, exactly N+1.
      const restoreOnly = folder.clone()
      assert.equal(
        runUpdate(restoreOnly, NEXT, { stagingFails: true }),
        UPDATE_EXIT_CODES.stagingFailed,
        `${kind} cut ${cut}`
      )
      const after = restoreOnly.installed()
      assert.ok(
        sameItems(after, start) || sameItems(after, NEXT),
        `${kind} cut ${cut}: ${JSON.stringify(after)}`
      )

      // Setup run again installs N+1.
      const retry = folder.clone()
      assert.equal(runUpdate(retry, NEXT), UPDATE_EXIT_CODES.installed, `${kind} cut ${cut}`)
      assert.deepEqual(retry.installed(), NEXT, `${kind} cut ${cut}`)
      assert.equal(retry.exists(WORK), false, `${kind} cut ${cut}`)
    }
  }
})

test('a run that puts things back, cut off in turn, is finished by the run after it', () => {
  for (const [kind, start] of Object.entries(STARTS)) {
    const total = cleanRun(start, NEXT).changes
    for (let cut = 1; cut <= total; cut += 1) {
      const first = new ModelFolder(start, { crashAfter: cut })
      assert.throws(() => runUpdate(first, NEXT), Crash)
      // The second run, restoring only, cut off after each of its own changes.
      for (let second = 1; ; second += 1) {
        const folder = first.clone({ crashAfter: second })
        try {
          runUpdate(folder, NEXT, { stagingFails: true })
          break // it finished before this cut
        } catch (error) {
          if (!(error instanceof Crash)) throw error
        }
        const label = `${kind} cut ${cut}, then ${second}`
        const third = folder.clone()
        runUpdate(third, NEXT, { stagingFails: true })
        const after = third.installed()
        assert.ok(
          sameItems(after, start) || sameItems(after, NEXT),
          `${label}: ${JSON.stringify(after)}`
        )
        const retry = folder.clone()
        assert.equal(runUpdate(retry, NEXT), UPDATE_EXIT_CODES.installed, label)
        assert.deepEqual(retry.installed(), NEXT, label)
      }
    }
  }
})

test('leftovers of a finished swap (an old Videorc.exe, part of resources) never go back over N+1', () => {
  // A finished swap whose previous\ could not be cleared: a held old Videorc.exe.
  const heldOld = `${PREVIOUS}\\${EXECUTABLE}`
  const first = new ModelFolder(N, { locked: [heldOld] })
  assert.equal(runUpdate(first, NEXT), UPDATE_EXIT_CODES.installed)
  assert.deepEqual(first.installed(), NEXT)
  assert.ok(first.exists(heldOld), 'the held leftover stays')
  assert.ok(first.exists(SWAPPED), 'and so does the swapped mark, while previous\\ is there')

  // The next update while it is still held: N+1 untouched, nothing staged.
  const stillHeld = first.clone({ locked: [heldOld] })
  assert.equal(runUpdate(stillHeld, AFTER_NEXT), UPDATE_EXIT_CODES.stagingFailed)
  assert.deepEqual(stillHeld.installed(), NEXT)
  assert.ok(stillHeld.exists(SWAPPED))

  // Released: the leftovers go and N+2 installs.
  const released = first.clone()
  assert.equal(runUpdate(released, AFTER_NEXT), UPDATE_EXIT_CODES.installed)
  assert.deepEqual(released.installed(), AFTER_NEXT)
  assert.equal(released.exists(WORK), false)

  // The same leftovers written out: an old Videorc.exe and a partial
  // resources folder in previous\, with the swapped mark.
  const leftovers = new ModelFolder(NEXT)
  for (const dir of [WORK, PREVIOUS, SWAPPED]) leftovers.dirs.add(dir)
  leftovers.items.set(`${PREVIOUS}\\${EXECUTABLE}`, 'N')
  leftovers.items.set(`${PREVIOUS}\\resources`, 'N (partial)')
  const restoreOnly = leftovers.clone()
  assert.equal(
    runUpdate(restoreOnly, AFTER_NEXT, { stagingFails: true }),
    UPDATE_EXIT_CODES.stagingFailed
  )
  assert.deepEqual(restoreOnly.installed(), NEXT)
  const update = leftovers.clone()
  assert.equal(runUpdate(update, AFTER_NEXT), UPDATE_EXIT_CODES.installed)
  assert.deepEqual(update.installed(), AFTER_NEXT)

  // Clearing the work folder never drops the mark while previous\ stands.
  const held = leftovers.clone({ locked: [`${PREVIOUS}\\resources`] })
  runNsisFunction(FUNCTIONS, 'VideorcClearWork', held, { vars: {}, errors: false })
  assert.ok(held.exists(`${PREVIOUS}\\resources`))
  assert.ok(held.exists(SWAPPED))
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
