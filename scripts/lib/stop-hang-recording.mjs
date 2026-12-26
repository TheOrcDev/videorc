/**
 * Facts about a recording FFmpeg had not finished, without its pictures or
 * sound: is it complete or cut? Used by the stop-hang trap.
 */
import { closeSync, fstatSync, openSync, readSync } from 'node:fs'

const MKV_PARTS = {
  '1a45dfa3': 'EBML header',
  '114d9b74': 'SeekHead',
  '1549a966': 'Info',
  '1654ae6b': 'Tracks',
  '1254c367': 'Tags',
  '1f43b675': 'Cluster',
  '1c53bb6b': 'Cues',
  '1941a469': 'Attachments',
  '1043a770': 'Chapters',
  ec: 'Void'
}
const MKV_SEGMENT = '18538067'
/** Kept in the report, and read at all: a damaged file must never keep us here. */
const MAX_PARTS = 200
const MAX_SCANNED_PARTS = 20_000

/** An EBML size, or null for "unknown": the writer never came back to it. */
function ebmlSize(bytes, at) {
  const first = bytes[at]
  if (!first) return { length: 1, size: undefined }
  const length = Math.clz32(first) - 23
  let size = first & (0xff >> length)
  let ones = size === 0xff >> length
  for (let i = 1; i < length; i += 1) {
    ones &&= bytes[at + i] === 0xff
    size = size * 256 + bytes[at + i]
  }
  return { length, size: ones ? null : size }
}

/** One part's header at `bytes[0]`: name, header length, body length. */
function mkvPart(bytes) {
  const idLength = Math.clz32(bytes[0]) - 23
  if (idLength < 1 || idLength > 4) return null
  const id = bytes.subarray(0, idLength).toString('hex')
  const { length, size } = ebmlSize(bytes, idLength)
  if (size === undefined) return null
  return { id, name: MKV_PARTS[id] ?? `0x${id}`, header: idLength + length, body: size }
}

function mp4Part(bytes) {
  const name = bytes.toString('latin1', 4, 8)
  if (!/^[\w ]{4}$/.test(name)) return null
  const short = bytes.readUInt32BE(0)
  if (short === 1) {
    // A 64-bit size: 0 while the writer has not filled it in.
    const long = bytes.readBigUInt64BE(8)
    return long < 16n ? null : { name, header: 16, body: Number(long) - 16 }
  }
  if (short > 1 && short < 8) return null
  return { name, header: 8, body: short === 0 ? null : short - 8 }
}

/**
 * The container's parts in order, each with its size in bytes and, where it
 * applies, `open` (its size was never filled in) or `missing` bytes at the end.
 */
export function containerParts(path) {
  const file = openSync(path, 'r')
  try {
    const bytes = fstatSync(file).size
    const parts = []
    const result = { bytes, kind: 'unknown', parts, partCount: 0 }
    const head = Buffer.alloc(16)
    let at = 0
    while (at < bytes) {
      head.fill(0)
      readSync(file, head, 0, head.length, at)
      if (at === 0) result.kind = head.readUInt32BE(0) === 0x1a45dfa3 ? 'mkv' : 'mp4'
      const part = result.kind === 'mkv' ? mkvPart(head) : mp4Part(head)
      if (!part || parts.length >= MAX_SCANNED_PARTS) {
        parts.push({ name: 'unreadable', at, bytes: bytes - at })
        break
      }
      if (part.id === MKV_SEGMENT) {
        // Everything else lives inside; a finished file has its size here.
        result.segmentSizeFilledIn = part.body !== null
        at += part.header
        continue
      }
      const end = part.body === null ? bytes : at + part.header + part.body
      parts.push({
        name: part.name,
        at,
        bytes: Math.min(end, bytes) - at,
        ...(part.body === null ? { open: true } : {}),
        ...(end > bytes ? { missing: end - bytes } : {})
      })
      at = end
    }
    result.partCount = parts.length
    result.hasIndex = parts.some(({ name }) => name === 'Cues' || name === 'moov')
    result.complete =
      result.hasIndex &&
      result.segmentSizeFilledIn !== false &&
      parts.every(({ name, open, missing }) => name !== 'unreadable' && !open && !missing)
    if (parts.length > MAX_PARTS) parts.splice(5, parts.length - MAX_PARTS)
    return result
  } finally {
    closeSync(file)
  }
}

/** ffprobe's packet and stream list: the last moment of every track. */
export function lastTimestamps(probe) {
  const kinds = new Map((probe.streams ?? []).map((stream) => [stream.index, stream.codec_type]))
  const tracks = new Map()
  for (const packet of probe.packets ?? []) {
    const track = tracks.get(packet.stream_index) ?? { packets: 0, lastSeconds: null }
    const seconds = Number(packet.pts_time ?? packet.dts_time)
    track.packets += 1
    if (Number.isFinite(seconds))
      track.lastSeconds = Math.max(track.lastSeconds ?? seconds, seconds)
    tracks.set(packet.stream_index, track)
  }
  return [...kinds].map(([index, kind]) => ({
    track: index,
    kind,
    ...(tracks.get(index) ?? { packets: 0, lastSeconds: null })
  }))
}

/** `run` answers `{ ok, code, stdout, stderr }`. Only facts, never content. */
export async function recordingFacts(path, { run, ffmpeg, ffprobe }) {
  const input = ['-v', 'error']
  const [probe, read] = await Promise.all([
    run(ffprobe, [
      ...input,
      ...['-of', 'json', '-show_entries'],
      'stream=index,codec_type:packet=stream_index,pts_time,dts_time',
      path
    ]),
    run(ffmpeg, [...input, '-nostdin', '-i', path, '-map', '0', '-f', 'null', '-'])
  ])
  let tracks = null
  try {
    tracks = lastTimestamps(JSON.parse(probe.stdout))
  } catch {
    // ffprobe could not open it: `tracks` stays null.
  }
  const complaints = read.stderr.split('\n').filter((line) => line.trim()).length
  return {
    container: containerParts(path),
    tracks,
    ffmpegReadsToTheEnd: read.ok && complaints === 0,
    ffmpegExit: read.code,
    ffmpegComplaints: complaints
  }
}
