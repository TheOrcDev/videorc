// W199: reads a Windows PE file's subsystem and the DLLs it imports (the
// import table and the delay-load table), with no tool from the Windows SDK,
// so the GPUI package step can refuse a build that would not start on a
// clean Windows 11.
//
// The signed GPUI Beta (0.38.0) failed at launch with "VCRUNTIME140.dll was
// not found": Videorc.exe, videorc-backend.exe, videorc-mcp.exe and
// videorc_wer_helper.dll linked the Visual C++ runtime dynamically, which a
// clean Windows does not have (GitHub's runners and dev PCs do, so CI never
// saw it). `.cargo/config.toml` links the CRT statically; this check proves
// it on the bytes that ship. Videorc.exe also opened a console window beside
// the app (`SUBSYSTEM:CONSOLE`), so the app must be a GUI-subsystem binary.

import fs from 'node:fs'
import path from 'node:path'

export const IMAGE_SUBSYSTEM = Object.freeze({
  1: 'NATIVE',
  2: 'WINDOWS_GUI',
  3: 'WINDOWS_CUI',
  9: 'WINDOWS_CE_GUI',
  10: 'EFI_APPLICATION',
  16: 'WINDOWS_BOOT_APPLICATION'
})
export const SUBSYSTEM_WINDOWS_GUI = 2
export const SUBSYSTEM_WINDOWS_CUI = 3

const PE32_MAGIC = 0x10b
const PE32_PLUS_MAGIC = 0x20b
const IMPORT_DIRECTORY = 1
const DELAY_IMPORT_DIRECTORY = 13
const MAX_DESCRIPTORS = 4096
const MAX_NAME = 512

/**
 * The Visual C++ runtime DLLs a clean Windows 11 does not have. Any shipped
 * binary that imports one fails to start (0xC0000135) without the
 * Redistributable.
 */
export const VC_RUNTIME_DLL =
  /^(?:vcruntime\d+(?:_[a-z0-9_]+)?d?|msvcp\d+(?:_[a-z0-9_]+)?d?|concrt\d+d?|vccorlib\d+d?|vcomp\d+d?|ucrtbased)\.dll$/i

/**
 * The universal CRT's API sets. Windows 10 and 11 ship them, so they are not
 * missing on a clean machine; but a Rust binary that imports them was linked
 * with the dynamic CRT, so seeing one on our own binaries means
 * `+crt-static` did not apply.
 */
export const UCRT_API_SET_DLL = /^api-ms-win-crt-[a-z0-9-]+\.dll$/i

class PeFormatError extends Error {}

function u16(buffer, offset) {
  if (offset < 0 || offset + 2 > buffer.length)
    throw new PeFormatError(`read past the end at ${offset}`)
  return buffer.readUInt16LE(offset)
}

function u32(buffer, offset) {
  if (offset < 0 || offset + 4 > buffer.length)
    throw new PeFormatError(`read past the end at ${offset}`)
  return buffer.readUInt32LE(offset)
}

function u64(buffer, offset) {
  if (offset < 0 || offset + 8 > buffer.length)
    throw new PeFormatError(`read past the end at ${offset}`)
  return buffer.readBigUInt64LE(offset)
}

function readSections(buffer, start, count) {
  const sections = []
  for (let index = 0; index < count; index += 1) {
    const at = start + index * 40
    if (at + 40 > buffer.length) throw new PeFormatError('section table runs past the end')
    sections.push({
      name: buffer
        .subarray(at, at + 8)
        .toString('latin1')
        .replace(/\0+$/, ''),
      virtualSize: u32(buffer, at + 8),
      virtualAddress: u32(buffer, at + 12),
      rawSize: u32(buffer, at + 16),
      rawPointer: u32(buffer, at + 20)
    })
  }
  return sections
}

function rvaToOffset(sections, rva) {
  for (const section of sections) {
    const span = Math.max(section.virtualSize, section.rawSize)
    if (rva >= section.virtualAddress && rva < section.virtualAddress + span) {
      const delta = rva - section.virtualAddress
      if (delta >= section.rawSize) return null
      return section.rawPointer + delta
    }
  }
  return null
}

function readName(buffer, sections, rva) {
  const offset = rvaToOffset(sections, rva)
  if (offset === null || offset >= buffer.length) {
    throw new PeFormatError(`import name RVA 0x${rva.toString(16)} is outside every section`)
  }
  const end = buffer.indexOf(0, offset)
  const stop =
    end === -1 ? Math.min(buffer.length, offset + MAX_NAME) : Math.min(end, offset + MAX_NAME)
  return buffer.subarray(offset, stop).toString('latin1')
}

function readImportNames(buffer, sections, directory) {
  if (!directory || directory.rva === 0 || directory.size === 0) return []
  const start = rvaToOffset(sections, directory.rva)
  if (start === null) throw new PeFormatError('import directory is outside every section')
  const names = []
  for (let index = 0; index < MAX_DESCRIPTORS; index += 1) {
    const at = start + index * 20
    const originalFirstThunk = u32(buffer, at)
    const nameRva = u32(buffer, at + 12)
    const firstThunk = u32(buffer, at + 16)
    if (originalFirstThunk === 0 && nameRva === 0 && firstThunk === 0) return names
    names.push(readName(buffer, sections, nameRva))
  }
  throw new PeFormatError('import directory has no terminator')
}

function readDelayImportNames(buffer, sections, directory, imageBase) {
  if (!directory || directory.rva === 0 || directory.size === 0) return []
  const start = rvaToOffset(sections, directory.rva)
  if (start === null) throw new PeFormatError('delay-import directory is outside every section')
  const names = []
  for (let index = 0; index < MAX_DESCRIPTORS; index += 1) {
    const at = start + index * 32
    const attributes = u32(buffer, at)
    const nameField = u32(buffer, at + 4)
    const moduleHandle = u32(buffer, at + 8)
    const iat = u32(buffer, at + 12)
    if (attributes === 0 && nameField === 0 && moduleHandle === 0 && iat === 0) return names
    // Attribute bit 0 set: the fields are RVAs (every modern linker). Clear:
    // the old VC6 form, where they are virtual addresses.
    const nameRva = attributes & 1 ? nameField : Number(BigInt(nameField) - imageBase)
    names.push(readName(buffer, sections, nameRva))
  }
  throw new PeFormatError('delay-import directory has no terminator')
}

/**
 * Parses a PE image's headers and import tables.
 * @param {Buffer} buffer the whole file
 * @returns {{ machine: number, pe32Plus: boolean, dll: boolean, subsystem: number,
 *   subsystemName: string, imports: string[], delayImports: string[] }}
 */
export function parsePe(buffer) {
  if (!Buffer.isBuffer(buffer)) throw new TypeError('parsePe needs a Buffer')
  try {
    if (buffer.length < 64 || buffer[0] !== 0x4d || buffer[1] !== 0x5a) {
      throw new PeFormatError('no MZ header')
    }
    const peOffset = u32(buffer, 0x3c)
    if (u32(buffer, peOffset) !== 0x00004550) throw new PeFormatError('no PE signature')
    const coff = peOffset + 4
    const machine = u16(buffer, coff)
    const sectionCount = u16(buffer, coff + 2)
    const optionalSize = u16(buffer, coff + 16)
    const characteristics = u16(buffer, coff + 18)
    const optional = coff + 20
    const magic = u16(buffer, optional)
    if (magic !== PE32_MAGIC && magic !== PE32_PLUS_MAGIC) {
      throw new PeFormatError(`unknown optional header magic 0x${magic.toString(16)}`)
    }
    const pe32Plus = magic === PE32_PLUS_MAGIC
    const subsystem = u16(buffer, optional + 68)
    const imageBase = pe32Plus ? u64(buffer, optional + 24) : BigInt(u32(buffer, optional + 28))
    const directoryCount = u32(buffer, optional + (pe32Plus ? 108 : 92))
    const directoriesAt = optional + (pe32Plus ? 112 : 96)
    // An entry counts only when the header says it has it AND it lies inside
    // the optional header's own size (a corrupt NumberOfRvaAndSizes must not
    // read section bytes as a directory).
    const optionalEnd = optional + optionalSize
    const directory = (index) =>
      index < directoryCount && directoriesAt + (index + 1) * 8 <= optionalEnd
        ? {
            rva: u32(buffer, directoriesAt + index * 8),
            size: u32(buffer, directoriesAt + index * 8 + 4)
          }
        : null
    const sections = readSections(buffer, optional + optionalSize, sectionCount)
    return {
      machine,
      pe32Plus,
      dll: (characteristics & 0x2000) !== 0,
      subsystem,
      subsystemName: IMAGE_SUBSYSTEM[subsystem] ?? `UNKNOWN(${subsystem})`,
      imports: readImportNames(buffer, sections, directory(IMPORT_DIRECTORY)),
      delayImports: readDelayImportNames(
        buffer,
        sections,
        directory(DELAY_IMPORT_DIRECTORY),
        imageBase
      )
    }
  } catch (error) {
    if (error instanceof PeFormatError) throw new Error(`not a readable PE image: ${error.message}`)
    throw error
  }
}

/** {@link parsePe} on a file. */
export function readPeFile(file) {
  return parsePe(fs.readFileSync(file))
}

/**
 * What one shipped binary must not do.
 * @param {string} label the name to report
 * @param {ReturnType<typeof parsePe>} info
 * @param {{ staticCrt?: boolean, guiSubsystem?: boolean }} rules
 *   `staticCrt`: one of ours, built with `+crt-static`, so it may not import
 *   the UCRT API sets either; `guiSubsystem`: must be `SUBSYSTEM:WINDOWS`.
 * @returns {string[]} problems, empty when the binary passes
 */
export function runtimeProblems(label, info, { staticCrt = false, guiSubsystem = false } = {}) {
  const problems = []
  const all = [...info.imports, ...info.delayImports]
  const vc = [...new Set(all.filter((name) => VC_RUNTIME_DLL.test(name)))]
  if (vc.length > 0) {
    problems.push(
      `${label} imports the Visual C++ runtime (${vc.join(', ')}), which a clean Windows 11 does not have`
    )
  }
  if (staticCrt) {
    const ucrt = [...new Set(all.filter((name) => UCRT_API_SET_DLL.test(name)))]
    if (ucrt.length > 0) {
      problems.push(
        `${label} imports the dynamic universal CRT (${ucrt.slice(0, 3).join(', ')}${ucrt.length > 3 ? `, +${ucrt.length - 3} more` : ''}): it was not linked with +crt-static`
      )
    }
  }
  if (guiSubsystem && info.subsystem !== SUBSYSTEM_WINDOWS_GUI) {
    problems.push(
      `${label} is a ${info.subsystemName} binary; it must be WINDOWS_GUI or Windows opens a console window beside the app`
    )
  }
  return problems
}

/**
 * The rules for each PE in the GPUI Windows staging tree: our four Rust
 * binaries link the CRT statically and the app is a GUI binary; every other
 * shipped `.exe`/`.dll` (the bundled FFmpeg tools) may use the UCRT, which
 * Windows 10 and 11 include, but never the Visual C++ runtime.
 */
export function gpuiWindowsPeRules({ executable, ownBinaries }) {
  return (relative) => {
    const normalized = relative.split(path.sep).join('/')
    if (normalized === executable) return { staticCrt: true, guiSubsystem: true }
    if (ownBinaries.includes(normalized)) return { staticCrt: true, guiSubsystem: false }
    return { staticCrt: false, guiSubsystem: false }
  }
}

function listPeFiles(dir, base = dir) {
  const files = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) files.push(...listPeFiles(full, base))
    else if (entry.isFile() && /\.(?:exe|dll)$/i.test(entry.name)) {
      files.push(path.relative(base, full).split(path.sep).join('/'))
    }
  }
  return files.sort()
}

/**
 * Checks every `.exe` and `.dll` under a staging folder.
 * @param {string} stageDir
 * @param {(relative: string) => { staticCrt?: boolean, guiSubsystem?: boolean }} rulesFor
 * @param {string[]} required relative paths that must exist and be checked
 * @returns {{ checked: { path: string, subsystem: string, imports: string[] }[], problems: string[] }}
 */
export function checkStagedPeFiles(stageDir, rulesFor, required = []) {
  const problems = []
  const checked = []
  const files = listPeFiles(stageDir)
  for (const name of required) {
    if (!files.includes(name)) problems.push(`${name} is missing from ${stageDir}`)
  }
  for (const relative of files) {
    let info
    try {
      info = readPeFile(path.join(stageDir, ...relative.split('/')))
    } catch (error) {
      problems.push(`${relative}: ${error instanceof Error ? error.message : error}`)
      continue
    }
    checked.push({
      path: relative,
      subsystem: info.subsystemName,
      imports: [...info.imports, ...info.delayImports]
    })
    problems.push(...runtimeProblems(relative, info, rulesFor(relative)))
  }
  return { checked, problems }
}
