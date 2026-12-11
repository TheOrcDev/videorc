import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

import {
  SUBSYSTEM_WINDOWS_CUI,
  SUBSYSTEM_WINDOWS_GUI,
  UCRT_API_SET_DLL,
  VC_RUNTIME_DLL,
  checkStagedPeFiles,
  gpuiWindowsPeRules,
  parsePe,
  readPeFile,
  runtimeProblems
} from './windows-pe-imports.mjs'

/**
 * A minimal but well-formed PE image: DOS stub, PE header, an optional header
 * (PE32+ or PE32), one `.idata` section whose raw data sits at a different
 * file offset than its RVA (so RVA mapping is exercised), an import table and
 * an optional delay-load table.
 */
function buildPe({
  subsystem = SUBSYSTEM_WINDOWS_GUI,
  imports = [],
  delayImports = [],
  pe32Plus = true,
  dll = false,
  delayAttributesRva = true,
  imageBase = pe32Plus ? 0x140000000n : 0x400000n
} = {}) {
  const fileAlignment = 0x200
  const sectionRva = 0x3000
  const optionalSize = pe32Plus ? 240 : 224
  const peOffset = 0x80
  const headerEnd = peOffset + 4 + 20 + optionalSize + 40
  const rawPointer = Math.ceil(headerEnd / fileAlignment) * fileAlignment

  // Lay out the section: import descriptors, delay descriptors, then names.
  const importTableAt = 0
  const importTableSize = (imports.length + 1) * 20
  const delayTableAt = importTableAt + importTableSize
  const delayTableSize = delayImports.length > 0 ? (delayImports.length + 1) * 32 : 0
  let namesAt = delayTableAt + delayTableSize
  const names = new Map()
  for (const name of [...imports, ...delayImports]) {
    if (names.has(name)) continue
    names.set(name, namesAt)
    namesAt += Buffer.byteLength(name, 'latin1') + 1
  }
  const rawSize = Math.ceil(Math.max(namesAt, 1) / fileAlignment) * fileAlignment
  const buffer = Buffer.alloc(rawPointer + rawSize)

  buffer.write('MZ', 0, 'latin1')
  buffer.writeUInt32LE(peOffset, 0x3c)
  buffer.writeUInt32LE(0x00004550, peOffset)
  const coff = peOffset + 4
  buffer.writeUInt16LE(pe32Plus ? 0x8664 : 0x14c, coff)
  buffer.writeUInt16LE(1, coff + 2)
  buffer.writeUInt16LE(optionalSize, coff + 16)
  buffer.writeUInt16LE(0x0022 | (dll ? 0x2000 : 0), coff + 18)
  const optional = coff + 20
  buffer.writeUInt16LE(pe32Plus ? 0x20b : 0x10b, optional)
  if (pe32Plus) buffer.writeBigUInt64LE(imageBase, optional + 24)
  else buffer.writeUInt32LE(Number(imageBase), optional + 28)
  buffer.writeUInt16LE(subsystem, optional + 68)
  buffer.writeUInt32LE(16, optional + (pe32Plus ? 108 : 92))
  const directories = optional + (pe32Plus ? 112 : 96)
  buffer.writeUInt32LE(sectionRva + importTableAt, directories + 8)
  buffer.writeUInt32LE(importTableSize, directories + 12)
  if (delayTableSize > 0) {
    buffer.writeUInt32LE(sectionRva + delayTableAt, directories + 13 * 8)
    buffer.writeUInt32LE(delayTableSize, directories + 13 * 8 + 4)
  }

  const section = optional + optionalSize
  buffer.write('.idata', section, 'latin1')
  buffer.writeUInt32LE(namesAt, section + 8)
  buffer.writeUInt32LE(sectionRva, section + 12)
  buffer.writeUInt32LE(rawSize, section + 16)
  buffer.writeUInt32LE(rawPointer, section + 20)

  imports.forEach((name, index) => {
    const at = rawPointer + importTableAt + index * 20
    buffer.writeUInt32LE(sectionRva + 0x10, at) // OriginalFirstThunk: any non-zero
    buffer.writeUInt32LE(sectionRva + names.get(name), at + 12)
    buffer.writeUInt32LE(sectionRva + 0x10, at + 16)
  })
  delayImports.forEach((name, index) => {
    const at = rawPointer + delayTableAt + index * 32
    const nameRva = sectionRva + names.get(name)
    buffer.writeUInt32LE(delayAttributesRva ? 1 : 0, at)
    buffer.writeUInt32LE(delayAttributesRva ? nameRva : Number(imageBase) + nameRva, at + 4)
    buffer.writeUInt32LE(sectionRva + 0x20, at + 12)
  })
  for (const [name, offset] of names) buffer.write(`${name}\0`, rawPointer + offset, 'latin1')
  return buffer
}

// What main's 0.38.0 binaries imported (W199's clean-VM report, trimmed).
const MAIN_APP_IMPORTS = [
  'USER32.dll',
  'KERNEL32.dll',
  'd3d11.dll',
  'VCRUNTIME140.dll',
  'api-ms-win-crt-math-l1-1-0.dll',
  'api-ms-win-crt-runtime-l1-1-0.dll',
  'api-ms-win-crt-heap-l1-1-0.dll',
  'api-ms-win-crt-stdio-l1-1-0.dll'
]
const STATIC_APP_IMPORTS = [
  'USER32.dll',
  'KERNEL32.dll',
  'd3d11.dll',
  'api-ms-win-core-synch-l1-2-0.dll'
]
const FFMPEG_IMPORTS = [
  'KERNEL32.dll',
  'bcrypt.dll',
  'api-ms-win-crt-runtime-l1-1-0.dll',
  'api-ms-win-crt-stdio-l1-1-0.dll'
]

test('parsePe reads the subsystem and the import names of a PE32+ image', () => {
  const info = parsePe(buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: MAIN_APP_IMPORTS }))
  assert.equal(info.pe32Plus, true)
  assert.equal(info.machine, 0x8664)
  assert.equal(info.dll, false)
  assert.equal(info.subsystem, SUBSYSTEM_WINDOWS_CUI)
  assert.equal(info.subsystemName, 'WINDOWS_CUI')
  assert.deepEqual(info.imports, MAIN_APP_IMPORTS)
  assert.deepEqual(info.delayImports, [])
})

test('parsePe reads PE32 images, DLL images and the delay-load table (RVA and VA forms)', () => {
  const pe32 = parsePe(
    buildPe({
      pe32Plus: false,
      dll: true,
      imports: ['KERNEL32.dll'],
      delayImports: ['VCRUNTIME140_1.dll']
    })
  )
  assert.equal(pe32.pe32Plus, false)
  assert.equal(pe32.dll, true)
  assert.deepEqual(pe32.imports, ['KERNEL32.dll'])
  assert.deepEqual(pe32.delayImports, ['VCRUNTIME140_1.dll'])

  const vc6 = parsePe(
    buildPe({
      pe32Plus: false,
      imports: ['KERNEL32.dll'],
      delayImports: ['MSVCP140.dll', 'dwmapi.dll'],
      delayAttributesRva: false
    })
  )
  assert.deepEqual(vc6.delayImports, ['MSVCP140.dll', 'dwmapi.dll'])
})

test('parsePe refuses files that are not PE images, and truncated ones', () => {
  assert.throws(() => parsePe(Buffer.from('\x7fELF' + '\0'.repeat(100), 'latin1')), /no MZ header/)
  const noPe = buildPe({ imports: ['KERNEL32.dll'] })
  noPe.writeUInt32LE(0x12345678, 0x80)
  assert.throws(() => parsePe(noPe), /no PE signature/)
  const truncated = buildPe({ imports: ['KERNEL32.dll'] }).subarray(0, 0x150)
  assert.throws(() => parsePe(truncated), /not a readable PE image/)
  const outside = buildPe({ imports: ['KERNEL32.dll'] })
  // An import directory RVA that no section maps.
  outside.writeUInt32LE(0x900000, 0x80 + 4 + 20 + 112 + 8)
  assert.throws(() => parsePe(outside), /import directory is outside every section/)
  assert.throws(() => parsePe(Buffer.from('MZ')), /no MZ header/)
})

test('a directory entry beyond the optional header size is not read (a corrupt directory count)', () => {
  // PE32+: directories start 112 bytes into the optional header, 8 bytes each.
  // Shrink the optional header so entry 1 (imports) no longer fits, and claim
  // all 16 entries: the import directory must read as absent, not as bytes past
  // the header. The section table moves with the size, so rebuild it there.
  const pe = buildPe({ imports: ['VCRUNTIME140.dll'] })
  const coff = 0x80 + 4
  const optional = coff + 20
  const shrunk = 112 + 8 // room for entry 0 only
  pe.copy(pe, optional + shrunk, optional + 240, optional + 240 + 40)
  pe.writeUInt16LE(shrunk, coff + 16)
  const info = parsePe(pe)
  assert.deepEqual(info.imports, [])
})

test('the runtime patterns match the Visual C++ runtime and the UCRT API sets only', () => {
  for (const name of [
    'VCRUNTIME140.dll',
    'vcruntime140_1.dll',
    'vcruntime140_threads.dll',
    'VCRUNTIME140_THREADS.dll',
    'MSVCP140.dll',
    'msvcp140_atomic_wait.dll',
    'MSVCP140_1.dll',
    'concrt140.dll',
    'vcruntime140d.dll',
    'ucrtbased.dll'
  ]) {
    assert.ok(VC_RUNTIME_DLL.test(name), name)
  }
  for (const name of [
    'KERNEL32.dll',
    'ucrtbase.dll',
    'api-ms-win-crt-heap-l1-1-0.dll',
    'msvcrt.dll',
    'd3dcompiler_47.dll'
  ]) {
    assert.ok(!VC_RUNTIME_DLL.test(name), name)
  }
  assert.ok(UCRT_API_SET_DLL.test('api-ms-win-crt-runtime-l1-1-0.dll'))
  assert.ok(!UCRT_API_SET_DLL.test('api-ms-win-core-synch-l1-2-0.dll'))
})

test("runtimeProblems fails main's 0.38.0 app and passes a static-CRT GUI build", () => {
  const main = parsePe(buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: MAIN_APP_IMPORTS }))
  const problems = runtimeProblems('Videorc.exe', main, { staticCrt: true, guiSubsystem: true })
  assert.equal(problems.length, 3)
  assert.match(problems[0], /Videorc\.exe imports the Visual C\+\+ runtime \(VCRUNTIME140\.dll\)/)
  assert.match(problems[1], /dynamic universal CRT \(api-ms-win-crt-math-l1-1-0\.dll, .*\+1 more\)/)
  assert.match(problems[2], /WINDOWS_CUI binary; it must be WINDOWS_GUI/)

  const fixed = parsePe(buildPe({ subsystem: SUBSYSTEM_WINDOWS_GUI, imports: STATIC_APP_IMPORTS }))
  assert.deepEqual(
    runtimeProblems('Videorc.exe', fixed, { staticCrt: true, guiSubsystem: true }),
    []
  )
})

test('runtimeProblems catches a Visual C++ runtime import in the delay-load table', () => {
  const info = parsePe(buildPe({ imports: STATIC_APP_IMPORTS, delayImports: ['MSVCP140.dll'] }))
  assert.match(
    runtimeProblems('videorc-backend.exe', info, { staticCrt: true })[0],
    /MSVCP140\.dll/
  )
})

test('a console backend passes; the bundled FFmpeg may use the UCRT but not the VC runtime', () => {
  const backend = parsePe(
    buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: STATIC_APP_IMPORTS })
  )
  assert.deepEqual(runtimeProblems('videorc-backend.exe', backend, { staticCrt: true }), [])
  const ffmpeg = parsePe(buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: FFMPEG_IMPORTS }))
  assert.deepEqual(runtimeProblems('resources/ffmpeg/bin/ffmpeg.exe', ffmpeg), [])
  const ffmpegVc = parsePe(
    buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: [...FFMPEG_IMPORTS, 'VCRUNTIME140.dll'] })
  )
  assert.equal(runtimeProblems('resources/ffmpeg/bin/ffmpeg.exe', ffmpegVc).length, 1)
})

function stage(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'videorc-pe-stage-'))
  for (const [relative, bytes] of Object.entries(files)) {
    const target = path.join(dir, ...relative.split('/'))
    fs.mkdirSync(path.dirname(target), { recursive: true })
    fs.writeFileSync(target, bytes)
  }
  return dir
}

const RULES = gpuiWindowsPeRules({
  executable: 'Videorc.exe',
  ownBinaries: ['Videorc.exe', 'videorc-backend.exe', 'videorc-mcp.exe', 'videorc_wer_helper.dll']
})
const REQUIRED = ['Videorc.exe', 'videorc-backend.exe']

test('checkStagedPeFiles passes a fixed staging folder and names each binary it read', (t) => {
  const dir = stage({
    'Videorc.exe': buildPe({ imports: STATIC_APP_IMPORTS }),
    'videorc-backend.exe': buildPe({
      subsystem: SUBSYSTEM_WINDOWS_CUI,
      imports: STATIC_APP_IMPORTS
    }),
    'videorc-mcp.exe': buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: ['KERNEL32.dll'] }),
    'videorc_wer_helper.dll': buildPe({ dll: true, imports: ['KERNEL32.dll', 'dbghelp.dll'] }),
    'resources/ffmpeg/bin/ffmpeg.exe': buildPe({
      subsystem: SUBSYSTEM_WINDOWS_CUI,
      imports: FFMPEG_IMPORTS
    }),
    'resources/icon.ico': Buffer.from('not a PE')
  })
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  const result = checkStagedPeFiles(dir, RULES, REQUIRED)
  assert.deepEqual(result.problems, [])
  assert.deepEqual(
    result.checked.map((entry) => entry.path),
    [
      'Videorc.exe',
      'resources/ffmpeg/bin/ffmpeg.exe',
      'videorc-backend.exe',
      'videorc-mcp.exe',
      'videorc_wer_helper.dll'
    ]
  )
  assert.equal(result.checked[0].subsystem, 'WINDOWS_GUI')
})

test("checkStagedPeFiles fails main's staging folder, a missing app and an unreadable binary", (t) => {
  const dir = stage({
    'Videorc.exe': buildPe({ subsystem: SUBSYSTEM_WINDOWS_CUI, imports: MAIN_APP_IMPORTS }),
    'videorc-mcp.exe': buildPe({
      subsystem: SUBSYSTEM_WINDOWS_CUI,
      imports: ['KERNEL32.dll', 'VCRUNTIME140.dll']
    }),
    'videorc_wer_helper.dll': Buffer.from('garbage that is not a PE image at all')
  })
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  const { problems } = checkStagedPeFiles(dir, RULES, REQUIRED)
  assert.ok(problems.some((line) => /videorc-backend\.exe is missing/.test(line)))
  assert.ok(problems.some((line) => /^Videorc\.exe imports the Visual C\+\+ runtime/.test(line)))
  assert.ok(problems.some((line) => /^Videorc\.exe is a WINDOWS_CUI binary/.test(line)))
  assert.ok(
    problems.some((line) => /^videorc-mcp\.exe imports the Visual C\+\+ runtime/.test(line))
  )
  assert.ok(problems.some((line) => /^videorc_wer_helper\.dll: not a readable PE image/.test(line)))
})

test('readPeFile reads from disk', (t) => {
  const dir = stage({ 'a.exe': buildPe({ imports: ['KERNEL32.dll'] }) })
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  assert.deepEqual(readPeFile(path.join(dir, 'a.exe')).imports, ['KERNEL32.dll'])
})
