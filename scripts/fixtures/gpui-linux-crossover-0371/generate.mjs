#!/usr/bin/env node
// Plan 262 C8: deterministic, zero-dependency generator for a synthetic
// Electron 0.37.1-alpha.1 (commit 3aeaf6516, pre-S1.4) Chromium localStorage
// LevelDB folder.
//
// Writes:
//   - 000004.ldb      Level-0 LevelDB SSTable (uncompressed blocks, valid
//                     metaindex/index/footer and masked CRC32C checksums)
//   - 000005.log      newer LevelDB WAL (32 KiB block framing, masked CRC32C)
//                     that updates videorc.theme -> light, adds UTF-16LE
//                     videorc.scenes.v2, and tombstones videorc.deletedPad
//   - MANIFEST-000001 LevelDB VersionEdit log naming 000004.ldb and log 5
//   - CURRENT         pointing at MANIFEST-000001
//
// Usage:
//   node scripts/fixtures/gpui-linux-crossover-0371/generate.mjs [--out <dir>]

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const FIXTURE_DIR = path.dirname(fileURLToPath(import.meta.url))
export const DEFAULT_PROFILE_PATH = path.join(FIXTURE_DIR, 'profile.json')
export const DEFAULT_LEVELDB_DIR = path.join(FIXTURE_DIR, 'leveldb')

const LOG_BLOCK_SIZE = 32 * 1024
const LOG_HEADER_SIZE = 7
const TABLE_MAGIC = 0xdb4775248b80fb57n
const TABLE_FOOTER_SIZE = 48
const DATA_BLOCK_TARGET_BYTES = 4096
const RESTART_INTERVAL = 16
const MASK_DELTA = 0xa282ead8

// Precomputed Castagnoli (CRC-32C) lookup table (reversed polynomial 0x82f63b78).
const CRC32C_TABLE = new Uint32Array(256)
for (let index = 0; index < 256; index += 1) {
  let value = index
  for (let bit = 0; bit < 8; bit += 1) {
    value = value & 1 ? (value >>> 1) ^ 0x82f63b78 : value >>> 1
  }
  CRC32C_TABLE[index] = value >>> 0
}

/** Standard CRC-32C (Castagnoli) over `bytes`. */
export function crc32c(bytes) {
  let crc = 0xffffffff
  for (let index = 0; index < bytes.length; index += 1) {
    crc = CRC32C_TABLE[(crc ^ bytes[index]) & 0xff] ^ (crc >>> 8)
  }
  return (crc ^ 0xffffffff) >>> 0
}

/** LevelDB's stored checksum: crc32c rotated right 15 bits + 0xa282ead8. */
export function maskedCrc32c(bytes) {
  const crc = crc32c(bytes)
  return ((((crc >>> 15) | (crc << 17)) >>> 0) + MASK_DELTA) >>> 0
}

/** Encodes a non-negative integer (number or bigint) as a LevelDB varint. */
export function encodeVarint(value) {
  let n = BigInt(value)
  if (n < 0n) throw new Error(`varint must be non-negative: ${value}`)
  const out = []
  while (n >= 0x80n) {
    out.push(Number((n & 0x7fn) | 0x80n))
    n >>= 7n
  }
  out.push(Number(n))
  return Buffer.from(out)
}

function lengthPrefixed(buffer) {
  return Buffer.concat([encodeVarint(buffer.length), buffer])
}

/**
 * Encodes `text` as Chromium's DOM storage string:
 * - `0x01` + Latin-1 bytes when every code unit is <= 0x00ff
 * - `0x00` + UTF-16LE bytes otherwise (e.g. emoji scene names)
 */
export function encodeChromiumString(text) {
  let latin1 = true
  for (let index = 0; index < text.length; index += 1) {
    if (text.charCodeAt(index) > 0xff) {
      latin1 = false
      break
    }
  }
  if (latin1) {
    const buf = Buffer.alloc(1 + text.length)
    buf[0] = 1
    for (let index = 0; index < text.length; index += 1) {
      buf[1 + index] = text.charCodeAt(index)
    }
    return buf
  }
  const utf16 = Buffer.from(text, 'utf16le')
  return Buffer.concat([Buffer.from([0]), utf16])
}

/** Chromium `localStorage` LevelDB key for `origin` (e.g. `file://`) and `name`. */
export function encodeOriginStorageKey(origin, name) {
  return Buffer.concat([Buffer.from(`_${origin}\x00`, 'utf8'), encodeChromiumString(name)])
}

/** Encodes LevelDB's InternalKey: user_key || ((seq << 8) | type) as 64-bit LE. */
function encodeInternalKey(userKey, sequence, type) {
  const trailer = Buffer.alloc(8)
  trailer.writeBigUInt64LE((BigInt(sequence) << 8n) | BigInt(type), 0)
  return Buffer.concat([userKey, trailer])
}

/** Builds one LevelDB log file (manifest or WAL) from an array of record Buffers. */
function buildLogFile(records) {
  const chunks = []
  let blockOffset = 0
  for (const record of records) {
    let offset = 0
    let first = true
    do {
      const remainingBlock = LOG_BLOCK_SIZE - blockOffset
      if (remainingBlock < LOG_HEADER_SIZE) {
        if (remainingBlock > 0) chunks.push(Buffer.alloc(remainingBlock))
        blockOffset = 0
      }
      const avail = LOG_BLOCK_SIZE - blockOffset - LOG_HEADER_SIZE
      const remainingData = record.length - offset
      const fragmentLen = Math.min(avail, remainingData)
      const last = offset + fragmentLen === record.length
      let type
      if (first && last) type = 1
      else if (first) type = 2
      else if (last) type = 4
      else type = 3
      const fragment = record.subarray(offset, offset + fragmentLen)
      const typeAndData = Buffer.concat([Buffer.from([type]), fragment])
      const header = Buffer.alloc(LOG_HEADER_SIZE)
      header.writeUInt32LE(maskedCrc32c(typeAndData), 0)
      header.writeUInt16LE(fragmentLen, 4)
      header[6] = type
      chunks.push(header, fragment)
      blockOffset += LOG_HEADER_SIZE + fragmentLen
      if (blockOffset === LOG_BLOCK_SIZE) blockOffset = 0
      offset += fragmentLen
      first = false
    } while (offset < record.length)
  }
  return Buffer.concat(chunks)
}

/** Builds one LevelDB SSTable block plus its uncompressed trailer and masked CRC32C. */
function buildTableBlock(entries) {
  const parts = []
  // LevelDB's BlockBuilder always puts restart point 0 at offset 0, even for an empty block.
  const restarts = [0]
  let offset = 0
  for (let index = 0; index < entries.length; index += 1) {
    const { key, value } = entries[index]
    if (index > 0 && index % RESTART_INTERVAL === 0) restarts.push(offset)
    const entry = Buffer.concat([
      encodeVarint(0),
      encodeVarint(key.length),
      encodeVarint(value.length),
      key,
      value
    ])
    parts.push(entry)
    offset += entry.length
  }
  const footer = Buffer.alloc((restarts.length + 1) * 4)
  for (let index = 0; index < restarts.length; index += 1) {
    footer.writeUInt32LE(restarts[index], index * 4)
  }
  footer.writeUInt32LE(restarts.length, restarts.length * 4)
  parts.push(footer)
  const content = Buffer.concat(parts)
  const compressionAndContent = Buffer.concat([content, Buffer.from([0])])
  const crc = Buffer.alloc(4)
  crc.writeUInt32LE(maskedCrc32c(compressionAndContent), 0)
  return {
    contentSize: content.length,
    buffer: Buffer.concat([compressionAndContent, crc])
  }
}

/** Builds one LevelDB `.ldb` SSTable from sorted `{ internalKey, value }` entries. */
function buildSstable(sortedEntries) {
  const parts = []
  const indexEntries = []
  let offset = 0
  let current = []
  let currentBytes = 0
  const flushDataBlock = () => {
    if (current.length === 0) return
    const block = buildTableBlock(current)
    const handle = Buffer.concat([encodeVarint(offset), encodeVarint(block.contentSize)])
    indexEntries.push({ key: current[current.length - 1].key, value: handle })
    parts.push(block.buffer)
    offset += block.buffer.length
    current = []
    currentBytes = 0
  }
  for (const item of sortedEntries) {
    current.push({ key: item.internalKey, value: item.value })
    currentBytes += item.internalKey.length + item.value.length + 12
    if (currentBytes >= DATA_BLOCK_TARGET_BYTES) flushDataBlock()
  }
  flushDataBlock()

  const metaOffset = offset
  const metaBlock = buildTableBlock([])
  parts.push(metaBlock.buffer)
  offset += metaBlock.buffer.length

  const indexOffset = offset
  const indexBlock = buildTableBlock(indexEntries)
  parts.push(indexBlock.buffer)
  offset += indexBlock.buffer.length

  const handles = Buffer.concat([
    encodeVarint(metaOffset),
    encodeVarint(metaBlock.contentSize),
    encodeVarint(indexOffset),
    encodeVarint(indexBlock.contentSize)
  ])
  const footer = Buffer.alloc(TABLE_FOOTER_SIZE)
  handles.copy(footer, 0)
  footer.writeBigUInt64LE(TABLE_MAGIC, 40)
  parts.push(footer)

  return Buffer.concat(parts)
}

/** Encodes a LevelDB WriteBatch record for the WAL. */
function buildWriteBatch(startSequence, ops) {
  const header = Buffer.alloc(12)
  header.writeBigUInt64LE(BigInt(startSequence), 0)
  header.writeUInt32LE(ops.length, 8)
  const parts = [header]
  for (const op of ops) {
    if (op.type === 'put') {
      parts.push(Buffer.from([1]), lengthPrefixed(op.key), lengthPrefixed(op.value))
    } else if (op.type === 'delete') {
      parts.push(Buffer.from([0]), lengthPrefixed(op.key))
    } else {
      throw new Error(`unknown op type: ${op.type}`)
    }
  }
  return Buffer.concat(parts)
}

/** Loads the checked-in synthetic 0.37.1-alpha.1 profile spec (`profile.json`). */
export function loadUnmigrated0371Profile(profilePath = DEFAULT_PROFILE_PATH) {
  return JSON.parse(fs.readFileSync(profilePath, 'utf8'))
}

/**
 * Returns the exact expected `videorc.*` map that the importer must recover
 * from `profile` (tableEntries overlaid by walPutEntries minus walDeleteKeys).
 */
export function expectedMigratedEntries(profile) {
  const entries = { ...profile.tableEntries, ...profile.walPutEntries }
  for (const deleted of profile.walDeleteKeys ?? []) {
    delete entries[deleted]
  }
  return Object.fromEntries(
    Object.entries(entries).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
  )
}

/**
 * Produces the deterministic bytes of a Chromium `Local Storage/leveldb`
 * folder from `profile` as a map of `{ filename: Buffer }`.
 */
export function buildUnmigrated0371LevelDbFiles(profile = loadUnmigrated0371Profile()) {
  let seq = 1n
  const tableItems = [
    { userKey: Buffer.from('VERSION', 'utf8'), value: Buffer.from('1', 'utf8') },
    { userKey: Buffer.from('META:file://', 'utf8'), value: Buffer.from([0x08, 0x01]) }
  ]
  for (const [key, value] of Object.entries(profile.tableEntries)) {
    tableItems.push({
      userKey: encodeOriginStorageKey('file://', key),
      value: encodeChromiumString(value)
    })
  }
  for (const [key, value] of Object.entries(profile.ignoredFileOriginEntries ?? {})) {
    tableItems.push({
      userKey: encodeOriginStorageKey('file://', key),
      value: encodeChromiumString(value)
    })
  }
  for (const item of profile.otherOriginEntries ?? []) {
    tableItems.push({
      userKey: encodeOriginStorageKey(item.origin, item.key),
      value: encodeChromiumString(item.value)
    })
  }
  tableItems.sort((a, b) => Buffer.compare(a.userKey, b.userKey))
  const sortedTable = tableItems.map((item) => {
    const internalKey = encodeInternalKey(item.userKey, seq, 1)
    seq += 1n
    return { internalKey, value: item.value }
  })
  const ldbBytes = buildSstable(sortedTable)

  const walOps = []
  for (const [key, value] of Object.entries(profile.walPutEntries ?? {})) {
    walOps.push({
      type: 'put',
      key: encodeOriginStorageKey('file://', key),
      value: encodeChromiumString(value)
    })
  }
  for (const key of profile.walDeleteKeys ?? []) {
    walOps.push({
      type: 'delete',
      key: encodeOriginStorageKey('file://', key)
    })
  }
  const walStartSeq = seq
  const walBatch = buildWriteBatch(walStartSeq, walOps)
  const walBytes = buildLogFile([walBatch])
  const lastSequence = walStartSeq + BigInt(walOps.length) - 1n

  const tableNumber = 4
  const logNumber = 5
  const nextFileNumber = 6
  const manifestEdit = Buffer.concat([
    encodeVarint(1),
    lengthPrefixed(Buffer.from('leveldb.BytewiseComparator', 'utf8')),
    encodeVarint(2),
    encodeVarint(logNumber),
    encodeVarint(3),
    encodeVarint(nextFileNumber),
    encodeVarint(4),
    encodeVarint(lastSequence),
    encodeVarint(7),
    encodeVarint(0),
    encodeVarint(tableNumber),
    encodeVarint(ldbBytes.length),
    lengthPrefixed(sortedTable[0].internalKey),
    lengthPrefixed(sortedTable[sortedTable.length - 1].internalKey)
  ])
  const manifestBytes = buildLogFile([manifestEdit])
  const currentBytes = Buffer.from('MANIFEST-000001\n', 'utf8')

  return {
    '000004.ldb': ldbBytes,
    '000005.log': walBytes,
    CURRENT: currentBytes,
    'MANIFEST-000001': manifestBytes
  }
}

/** Writes the synthetic 0.37.1-alpha.1 LevelDB folder into `outDir`. */
export function writeUnmigrated0371LevelDb(
  outDir = DEFAULT_LEVELDB_DIR,
  { profile = loadUnmigrated0371Profile(), includeLockFile = false } = {}
) {
  const files = buildUnmigrated0371LevelDbFiles(profile)
  fs.mkdirSync(outDir, { recursive: true })
  for (const [name, bytes] of Object.entries(files)) {
    fs.writeFileSync(path.join(outDir, name), bytes)
  }
  if (includeLockFile) {
    fs.writeFileSync(path.join(outDir, 'LOCK'), Buffer.alloc(0))
  }
  return files
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2)
  let outDir = DEFAULT_LEVELDB_DIR
  let includeLockFile = false
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === '--out') {
      outDir = path.resolve(args[++index])
    } else if (args[index] === '--with-lock') {
      includeLockFile = true
    } else {
      throw new Error(`unknown argument: ${args[index]}`)
    }
  }
  const files = writeUnmigrated0371LevelDb(outDir, { includeLockFile })
  const summary = Object.entries(files)
    .map(([name, bytes]) => `${name} (${bytes.length} B)`)
    .join(', ')
  console.log(`wrote synthetic 0.37.1-alpha.1 LevelDB fixture to ${outDir}: ${summary}`)
}
