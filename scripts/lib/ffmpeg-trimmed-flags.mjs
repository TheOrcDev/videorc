// Plan 280 B5: single source of truth for Videorc's trimmed LGPL FFmpeg 8.1.2
// configure flags across Linux, Windows, and macOS.
//
// Starts from `--disable-everything --disable-autodetect --disable-gpl
// --disable-nonfree` and explicitly enables only the LGPL codecs, muxers,
// demuxers, parsers, bitstream filters, protocols, and filters Videorc uses
// (recording, RTMP/RTMPS streaming, replay buffer, Clean cut, Noise Cleanup,
// Camera Look, Chroma Key, Hide edges, Soundboard import, Video/image takeovers,
// Separate source recordings, Cloud clips, Repair and health checks, Fallback
// recording graphs, Imported recordings, and platform hardware capture/encode).
//
// CLI usage (prints one flag per line for bash `mapfile`):
//   node scripts/lib/ffmpeg-trimmed-flags.mjs --platform linux|windows|macos [--shared]

import { fileURLToPath } from 'node:url'
import path from 'node:path'

import { CAMERA_LOOK_FFMPEG_FILTERS } from './camera-look-ffmpeg-filters.mjs'
import { CHROMA_KEY_FFMPEG_FILTERS } from './chroma-key-ffmpeg-filters.mjs'
import { CLEAN_CUT_FFMPEG_FILTERS } from './clean-cut-ffmpeg-filters.mjs'

export const COMMON_ENCODERS = Object.freeze([
  'aac',
  'pcm_s16le',
  'pcm_s24le',
  'pcm_f32le',
  'mjpeg',
  'png',
  'rawvideo',
  'mpeg4',
  'ffv1',
  'wrapped_avframe'
])

export const COMMON_DECODERS = Object.freeze([
  // Video (recordings, cameras, takeovers, imported user media)
  'h264',
  'hevc',
  'vp8',
  'vp9',
  'av1',
  'mpeg4',
  'mpeg2video',
  'ffv1',
  'mjpeg',
  'prores',
  'qtrle',
  'dnxhd',
  'png',
  'webp',
  'gif',
  'bmp',
  'tiff',
  'rawvideo',
  'wrapped_avframe',
  // Audio (recordings, soundboard imports, takeovers, microphones)
  'aac',
  'mp3',
  'mp2',
  'opus',
  'vorbis',
  'speex',
  'flac',
  'alac',
  'ac3',
  'eac3',
  'pcm_u8',
  'pcm_s16le',
  'pcm_s16be',
  'pcm_s24le',
  'pcm_s24be',
  'pcm_s32le',
  'pcm_s32be',
  'pcm_f32le',
  'pcm_f32be',
  'pcm_f64le',
  'pcm_f64be',
  'pcm_alaw',
  'pcm_mulaw',
  'adpcm_ms',
  'adpcm_ima_wav'
])

export const COMMON_PARSERS = Object.freeze([
  'h264',
  'hevc',
  'vp8',
  'vp9',
  'av1',
  'mpeg4video',
  'mpegvideo',
  'mpegaudio',
  'aac',
  'aac_latm',
  'opus',
  'vorbis',
  'flac',
  'mjpeg',
  'png',
  'webp',
  'bmp',
  'gif'
])

export const COMMON_DEMUXERS = Object.freeze([
  'mov',
  'matroska',
  'mpegts',
  'flv',
  'hls',
  'ffmetadata',
  'ogg',
  'wav',
  'mp3',
  'flac',
  'aiff',
  'aac',
  'avi',
  'asf',
  'concat',
  'rawvideo',
  'pcm_u8',
  'pcm_s16le',
  'pcm_s24le',
  'pcm_s32le',
  'pcm_f32le',
  'image2',
  'image2pipe',
  'mjpeg',
  'mpjpeg',
  'image_png_pipe',
  'image_webp_pipe',
  'gif',
  'srt',
  'h264',
  'hevc'
])

export const COMMON_MUXERS = Object.freeze([
  'mp4',
  'mov',
  'ipod',
  'adts',
  'flac',
  'aiff',
  'webvtt',
  'matroska',
  'webm',
  'mpegts',
  'flv',
  'hls',
  'ffmetadata',
  'segment',
  'stream_segment',
  'tee',
  'fifo',
  'null',
  'rawvideo',
  'pcm_s16le',
  'pcm_s24le',
  'pcm_f32le',
  'wav',
  'ogg',
  'avi',
  'image2',
  'image2pipe',
  'mjpeg',
  'mpjpeg',
  'framemd5',
  'streamhash',
  'hash'
])

export const COMMON_PROTOCOLS = Object.freeze([
  'file',
  'pipe',
  'tcp',
  'udp',
  'tls',
  'rtmp',
  'rtmps',
  'http',
  'https',
  'concat',
  'data',
  'fd',
  'async',
  'crypto'
])

export const COMMON_BSFS = Object.freeze([
  'aac_adtstoasc',
  'h264_metadata',
  'setts',
  'h264_mp4toannexb',
  'hevc_mp4toannexb',
  'extract_extradata',
  'dump_extradata',
  'vp9_superframe'
])

export const COMMON_FILTERS = Object.freeze([
  ...new Set([
    ...CLEAN_CUT_FFMPEG_FILTERS,
    ...CAMERA_LOOK_FFMPEG_FILTERS,
    ...CHROMA_KEY_FFMPEG_FILTERS,
    // Noise Cleanup & audio processing
    'afftdn',
    'aresample',
    'aformat',
    'asetnsamples',
    'ashowinfo',
    'anullsrc',
    'aevalsrc',
    'anoisesrc',
    'sine',
    'anull',
    'null',
    'nullsrc',
    'color',
    'testsrc',
    'testsrc2',
    'smptebars',
    'noise',
    'copy',
    'acopy',
    'fps',
    'overlay',
    'pad',
    'crop',
    'transpose',
    'hflip',
    'vflip',
    // Takeover image/video import (storage.rs)
    'gblur',
    'colorchannelmixer',
    // Recording health checks & repair (repair.rs)
    'freezedetect',
    'astats',
    'minterpolate',
    // Fallback recording graph (recording.rs)
    'geq',
    'movie',
    'hstack',
    'vstack',
    'xstack',
    // Loudness, silence, signal analysis & smokes
    'volumedetect',
    'silencedetect',
    'silenceremove',
    'areverse',
    'signalstats',
    'metadata',
    'ametadata',
    'loudnorm',
    'ebur128',
    'volume',
    'amerge',
    'amix',
    'pan',
    'highpass',
    'lowpass',
    'bandpass',
    'acompressor',
    'showinfo',
    'select',
    'aselect',
    'thumbnail',
    'tile',
    'loop',
    'aloop',
    'apad',
    'adelay',
    'atempo',
    'settb',
    'asettb',
    'setsar',
    'setdar',
    'setparams',
    'fade',
    'tpad',
    'buffersrc',
    'buffersink',
    'abuffersrc',
    'abuffersink'
  ])
])

export const PLATFORM_CONFIG = Object.freeze({
  linux: {
    extraFlags: [
      '--enable-pthreads',
      '--enable-version3',
      '--enable-openssl',
      '--enable-zlib',
      '--enable-vaapi',
      '--enable-libdrm',
      '--enable-libopenh264',
      '--enable-libdav1d',
      '--enable-libpulse',
      '--enable-v4l2-m2m',
      '--disable-libx264',
      '--disable-libx265',
      '--disable-libfdk-aac'
    ],
    indevs: ['lavfi', 'v4l2', 'pulse'],
    encoders: ['libopenh264', 'h264_vaapi', 'hevc_vaapi'],
    decoders: ['libdav1d'],
    hwaccels: ['h264_vaapi', 'hevc_vaapi', 'vp9_vaapi', 'av1_vaapi'],
    filters: ['hwupload', 'hwdownload', 'scale_vaapi']
  },
  windows: {
    extraFlags: [
      '--enable-w32threads',
      '--enable-schannel',
      '--enable-zlib',
      '--enable-mediafoundation',
      '--enable-d3d11va',
      '--enable-libvpl',
      '--enable-libopenh264',
      '--enable-libdav1d',
      '--disable-libx264',
      '--disable-libx265',
      '--disable-libfdk-aac'
    ],
    indevs: ['lavfi', 'dshow', 'gdigrab'],
    encoders: ['h264_mf', 'hevc_mf', 'h264_qsv', 'libopenh264'],
    decoders: ['libdav1d'],
    hwaccels: [
      'h264_d3d11va',
      'h264_d3d11va2',
      'hevc_d3d11va',
      'hevc_d3d11va2',
      'vp9_d3d11va',
      'vp9_d3d11va2',
      'av1_d3d11va',
      'av1_d3d11va2'
    ],
    filters: ['ddagrab', 'hwdownload', 'hwupload']
  },
  macos: {
    extraFlags: [
      '--enable-pthreads',
      '--enable-version3',
      '--enable-openssl',
      '--enable-zlib',
      '--disable-xlib',
      '--disable-libxcb',
      '--disable-sdl2',
      '--enable-avfoundation',
      '--enable-audiotoolbox',
      '--enable-videotoolbox'
    ],
    indevs: ['lavfi', 'avfoundation'],
    encoders: ['h264_videotoolbox', 'hevc_videotoolbox', 'aac_at'],
    decoders: [],
    hwaccels: [
      'h264_videotoolbox',
      'hevc_videotoolbox',
      'vp9_videotoolbox',
      'av1_videotoolbox',
      'prores_videotoolbox'
    ],
    filters: []
  }
})

/**
 * Returns the explicit FFmpeg configure flags for `platform` (`linux`,
 * `windows`, or `macos`). All non-allowlisted components stay disabled.
 */
export function trimmedFfmpegConfigureFlags({ platform, shared = false } = {}) {
  const cfg = PLATFORM_CONFIG[platform]
  if (!cfg) {
    throw new Error(`Unsupported trimmed FFmpeg platform: ${platform}`)
  }
  const encoders = [...COMMON_ENCODERS, ...cfg.encoders]
  const decoders = [...COMMON_DECODERS, ...cfg.decoders]
  const filters = [...COMMON_FILTERS, ...cfg.filters]
  return [
    '--disable-everything',
    '--disable-autodetect',
    '--disable-doc',
    '--disable-debug',
    '--disable-ffplay',
    '--disable-gpl',
    '--disable-nonfree',
    shared ? '--enable-shared' : '--disable-shared',
    shared ? '--disable-static' : '--enable-static',
    '--enable-ffmpeg',
    '--enable-ffprobe',
    '--enable-avdevice',
    '--enable-network',
    ...cfg.extraFlags,
    `--enable-indev=${cfg.indevs.join(',')}`,
    `--enable-encoder=${encoders.join(',')}`,
    `--enable-decoder=${decoders.join(',')}`,
    `--enable-parser=${COMMON_PARSERS.join(',')}`,
    `--enable-demuxer=${COMMON_DEMUXERS.join(',')}`,
    `--enable-muxer=${COMMON_MUXERS.join(',')}`,
    `--enable-protocol=${COMMON_PROTOCOLS.join(',')}`,
    `--enable-bsf=${COMMON_BSFS.join(',')}`,
    ...(cfg.hwaccels.length > 0 ? [`--enable-hwaccel=${cfg.hwaccels.join(',')}`] : []),
    `--enable-filter=${filters.join(',')}`
  ]
}

/**
 * Fails closed when FFmpeg's `configure` silently ignores an explicit
 * `--enable-*` or `--disable-*` component name (e.g., typo or renamed filter).
 */
export function verifyTrimmedConfigureOutput(output) {
  const unmatched = String(output ?? '').match(
    /^WARNING: Option --(?:enable|disable)-[^\r\n]*did not match anything[^\r\n]*$/m
  )
  if (unmatched) {
    throw new Error(`Trimmed FFmpeg configure rejected an explicit component: ${unmatched[0]}`)
  }
}

// FFmpeg configure component names whose runtime CLI listing uses a different
// alias (`buffersrc` -> `buffer`, `abuffersrc` -> `abuffer`, `pcm_*` -> `s16le`
// etc., `matroska` -> `matroska`, `mov` -> `mov,mp4,m4a,...`).
const RUNTIME_FILTER_ALIAS = Object.freeze({
  buffersrc: 'buffer',
  abuffersrc: 'abuffer'
})

const RUNTIME_FORMAT_ALIAS = Object.freeze({
  pcm_u8: 'u8',
  pcm_s16le: 's16le',
  pcm_s24le: 's24le',
  pcm_s32le: 's32le',
  pcm_f32le: 'f32le',
  image_png_pipe: 'png_pipe',
  image_webp_pipe: 'webp_pipe'
})

const RUNTIME_BSF_ALIAS = Object.freeze({
  dump_extradata: 'dump_extra'
})

function listedSecondColumnNames(output) {
  const names = new Set()
  for (const rawLine of String(output ?? '').split(/\r?\n/)) {
    const tokens = rawLine.trim().split(/\s+/)
    if (tokens.length < 2) continue
    for (const alias of tokens[1].split(',')) {
      if (alias) names.add(alias)
    }
  }
  return names
}

function listedSingleColumnNames(output) {
  const names = new Set()
  for (const rawLine of String(output ?? '').split(/\r?\n/)) {
    const token = rawLine.trim()
    if (!token || token.endsWith(':')) continue
    names.add(token)
  }
  return names
}

/**
 * Verifies that a compiled FFmpeg binary actually exposes every allowlisted
 * encoder, decoder, filter, muxer, demuxer, bitstream filter, and protocol for
 * `platform`. Catches silent configure dependency drops (e.g., missing headers
 * causing `ddagrab` or `h264_qsv` to be skipped without an unmatched warning).
 */
export function verifyTrimmedRuntimeCapabilities({
  platform,
  encodersOutput,
  decodersOutput,
  filtersOutput,
  muxersOutput,
  demuxersOutput,
  bitstreamFiltersOutput,
  protocolsOutput
}) {
  const cfg = PLATFORM_CONFIG[platform]
  if (!cfg) {
    throw new Error(`Unsupported trimmed FFmpeg platform: ${platform}`)
  }
  const missing = []
  const encoders = listedSecondColumnNames(encodersOutput)
  for (const name of [...COMMON_ENCODERS, ...cfg.encoders]) {
    if (!encoders.has(name)) missing.push(`encoder:${name}`)
  }
  const decoders = listedSecondColumnNames(decodersOutput)
  for (const name of [...COMMON_DECODERS, ...cfg.decoders]) {
    if (!decoders.has(name)) missing.push(`decoder:${name}`)
  }
  const filters = listedSecondColumnNames(filtersOutput)
  for (const name of [...COMMON_FILTERS, ...cfg.filters]) {
    const expected = RUNTIME_FILTER_ALIAS[name] ?? name
    if (!filters.has(expected)) missing.push(`filter:${name}`)
  }
  const muxers = listedSecondColumnNames(muxersOutput)
  for (const name of COMMON_MUXERS) {
    const expected = RUNTIME_FORMAT_ALIAS[name] ?? name
    if (!muxers.has(expected)) missing.push(`muxer:${name}`)
  }
  const demuxers = listedSecondColumnNames(demuxersOutput)
  for (const name of COMMON_DEMUXERS) {
    const expected = RUNTIME_FORMAT_ALIAS[name] ?? name
    if (!demuxers.has(expected)) missing.push(`demuxer:${name}`)
  }
  const bsfs = listedSingleColumnNames(bitstreamFiltersOutput)
  for (const name of COMMON_BSFS) {
    const expected = RUNTIME_BSF_ALIAS[name] ?? name
    if (!bsfs.has(expected)) missing.push(`bsf:${name}`)
  }
  const protocols = listedSingleColumnNames(protocolsOutput)
  for (const name of COMMON_PROTOCOLS) {
    if (!protocols.has(name)) missing.push(`protocol:${name}`)
  }
  if (missing.length > 0) {
    throw new Error(
      `Trimmed ${platform} FFmpeg is missing allowlisted runtime components: ${missing.join(', ')}`
    )
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2)
  const platformIndex = args.indexOf('--platform')
  const platform = platformIndex >= 0 ? args[platformIndex + 1] : null
  const shared = args.includes('--shared')
  const checkLogIndex = args.indexOf('--check-configure-log')
  const verifyBinIndex = args.indexOf('--verify-binary')
  if (checkLogIndex >= 0) {
    const fs = await import('node:fs')
    const logPath = args[checkLogIndex + 1]
    verifyTrimmedConfigureOutput(fs.readFileSync(logPath, 'utf8'))
  } else if (verifyBinIndex >= 0) {
    const { execFileSync } = await import('node:child_process')
    const ffmpegBin = args[verifyBinIndex + 1]
    const run = (flag) =>
      execFileSync(ffmpegBin, ['-hide_banner', flag], {
        encoding: 'utf8',
        maxBuffer: 16 * 1024 * 1024,
        stdio: ['ignore', 'pipe', 'pipe']
      })
    verifyTrimmedRuntimeCapabilities({
      platform,
      encodersOutput: run('-encoders'),
      decodersOutput: run('-decoders'),
      filtersOutput: run('-filters'),
      muxersOutput: run('-muxers'),
      demuxersOutput: run('-demuxers'),
      bitstreamFiltersOutput: run('-bsfs'),
      protocolsOutput: run('-protocols')
    })
  } else {
    for (const flag of trimmedFfmpegConfigureFlags({ platform, shared })) {
      console.log(flag)
    }
  }
}
