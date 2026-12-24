import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import { CAMERA_LOOK_FFMPEG_FILTERS, GPL_ONLY_EQ_FILTER } from './camera-look-ffmpeg-filters.mjs'
import { CHROMA_KEY_FFMPEG_FILTERS } from './chroma-key-ffmpeg-filters.mjs'
import { CLEAN_CUT_FFMPEG_FILTERS } from './clean-cut-ffmpeg-filters.mjs'
import {
  REQUIRED_LINUX_FFMPEG_BITSTREAM_FILTERS,
  REQUIRED_LINUX_FFMPEG_CONFIGURATION,
  REQUIRED_LINUX_FFMPEG_DEMUXERS,
  REQUIRED_LINUX_FFMPEG_FILTERS,
  REQUIRED_LINUX_FFMPEG_MUXERS,
  REQUIRED_LINUX_H264_ENCODERS
} from './ffmpeg-linux-pin.mjs'
import {
  COMMON_BSFS,
  COMMON_DECODERS,
  COMMON_DEMUXERS,
  COMMON_ENCODERS,
  COMMON_FILTERS,
  COMMON_MUXERS,
  COMMON_PROTOCOLS,
  PLATFORM_CONFIG,
  trimmedFfmpegConfigureFlags,
  verifyTrimmedConfigureOutput,
  verifyTrimmedRuntimeCapabilities
} from './ffmpeg-trimmed-flags.mjs'
import {
  REQUIRED_WINDOWS_FFMPEG_BITSTREAM_FILTERS,
  REQUIRED_WINDOWS_FFMPEG_DEMUXERS,
  REQUIRED_WINDOWS_FFMPEG_ENCODERS,
  REQUIRED_WINDOWS_FFMPEG_FILTERS,
  REQUIRED_WINDOWS_FFMPEG_MUXERS,
  REQUIRED_WINDOWS_FFMPEG_PROTOCOLS
} from './windows-ffmpeg-capabilities.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')

function csvList(flags, prefix) {
  const entry = flags.find((f) => f.startsWith(prefix))
  assert.ok(entry, `missing ${prefix} flag`)
  return entry.slice(prefix.length).split(',')
}

async function listRustFiles(dir) {
  const entries = await readdir(dir, { withFileTypes: true })
  const files = []
  for (const entry of entries) {
    const full = join(dir, entry.name)
    if (entry.isDirectory()) {
      files.push(...(await listRustFiles(full)))
    } else if (entry.name.endsWith('.rs')) {
      files.push(full)
    }
  }
  return files
}

describe('trimmedFfmpegConfigureFlags (plan 280 B5)', () => {
  for (const platform of ['linux', 'windows', 'macos']) {
    it(`${platform}: stays strictly LGPL, starts from --disable-everything, and excludes GPL/nonfree components`, () => {
      const flags = trimmedFfmpegConfigureFlags({ platform })
      assert.ok(flags.includes('--disable-everything'))
      assert.ok(flags.includes('--disable-autodetect'))
      assert.ok(flags.includes('--disable-gpl'))
      assert.ok(flags.includes('--disable-nonfree'))
      assert.ok(!flags.includes('--enable-gpl'))
      assert.ok(!flags.includes('--enable-nonfree'))

      const filters = csvList(flags, '--enable-filter=')
      assert.ok(!filters.includes(GPL_ONLY_EQ_FILTER), 'must never enable GPL-only eq filter')
      for (const required of [
        ...CLEAN_CUT_FFMPEG_FILTERS,
        ...CAMERA_LOOK_FFMPEG_FILTERS,
        ...CHROMA_KEY_FFMPEG_FILTERS,
        'afftdn',
        'volumedetect',
        'pan',
        'select',
        'gblur',
        'colorchannelmixer',
        'freezedetect',
        'astats',
        'minterpolate',
        'asetnsamples',
        'geq',
        'movie',
        'hstack',
        'vstack',
        'signalstats',
        'metadata',
        'ametadata',
        'anoisesrc',
        'noise',
        'bandpass',
        'xstack'
      ]) {
        assert.ok(filters.includes(required), `${platform}: missing filter ${required}`)
      }

      const encoders = csvList(flags, '--enable-encoder=')
      assert.ok(!encoders.includes('libx264'))
      assert.ok(!encoders.includes('libx265'))
      assert.ok(!encoders.includes('libfdk_aac'))
      assert.ok(encoders.includes('wrapped_avframe'))

      const decoders = csvList(flags, '--enable-decoder=')
      for (const dec of ['wrapped_avframe', 'qtrle', 'dnxhd', 'speex', 'adpcm_ms', 'adpcm_ima_wav']) {
        assert.ok(decoders.includes(dec), `${platform}: missing decoder ${dec}`)
      }

      const bsfs = csvList(flags, '--enable-bsf=')
      for (const bsf of ['aac_adtstoasc', 'h264_metadata', 'setts']) {
        assert.ok(bsfs.includes(bsf), `${platform}: missing bsf ${bsf}`)
      }

      const muxers = csvList(flags, '--enable-muxer=')
      for (const muxer of [
        'mp4',
        'ipod',
        'matroska',
        'mpegts',
        'flv',
        'segment',
        'fifo',
        'hls',
        'ffmetadata',
        'mpjpeg'
      ]) {
        assert.ok(muxers.includes(muxer), `${platform}: missing muxer ${muxer}`)
      }

      const protocols = csvList(flags, '--enable-protocol=')
      for (const proto of ['file', 'pipe', 'rtmp', 'rtmps', 'tls', 'http', 'https']) {
        assert.ok(protocols.includes(proto), `${platform}: missing protocol ${proto}`)
      }
    })
  }

  it('linux: satisfies every required Linux capability policy item plus libdav1d', () => {
    const flags = trimmedFfmpegConfigureFlags({ platform: 'linux' })
    for (const cfgFlag of REQUIRED_LINUX_FFMPEG_CONFIGURATION) {
      assert.ok(flags.includes(cfgFlag), `missing Linux configure flag ${cfgFlag}`)
    }
    assert.ok(flags.includes('--enable-libdav1d'))
    const encoders = csvList(flags, '--enable-encoder=')
    for (const enc of REQUIRED_LINUX_H264_ENCODERS) {
      assert.ok(encoders.includes(enc), `missing Linux encoder ${enc}`)
    }
    const decoders = csvList(flags, '--enable-decoder=')
    assert.ok(decoders.includes('libdav1d'))
    const filters = csvList(flags, '--enable-filter=')
    for (const filter of REQUIRED_LINUX_FFMPEG_FILTERS) {
      assert.ok(filters.includes(filter), `missing Linux filter ${filter}`)
    }
    const muxers = csvList(flags, '--enable-muxer=')
    for (const muxer of REQUIRED_LINUX_FFMPEG_MUXERS) {
      assert.ok(muxers.includes(muxer), `missing Linux muxer ${muxer}`)
    }
    const demuxers = csvList(flags, '--enable-demuxer=')
    for (const demuxer of REQUIRED_LINUX_FFMPEG_DEMUXERS) {
      assert.ok(demuxers.includes(demuxer), `missing Linux demuxer ${demuxer}`)
    }
    const bsfs = csvList(flags, '--enable-bsf=')
    for (const bsf of REQUIRED_LINUX_FFMPEG_BITSTREAM_FILTERS) {
      assert.ok(bsfs.includes(bsf), `missing Linux bsf ${bsf}`)
    }
  })

  it('windows: satisfies every required Windows capability policy item plus h264_qsv, ddagrab, hwdownload, and libdav1d', () => {
    const flags = trimmedFfmpegConfigureFlags({ platform: 'windows' })
    assert.ok(flags.includes('--enable-schannel'))
    assert.ok(flags.includes('--enable-mediafoundation'))
    assert.ok(flags.includes('--enable-d3d11va'))
    assert.ok(flags.includes('--enable-libvpl'))
    assert.ok(flags.includes('--enable-libopenh264'))
    assert.ok(flags.includes('--enable-libdav1d'))
    const encoders = csvList(flags, '--enable-encoder=')
    for (const enc of [...REQUIRED_WINDOWS_FFMPEG_ENCODERS, 'h264_qsv', 'libopenh264']) {
      assert.ok(encoders.includes(enc), `missing Windows encoder ${enc}`)
    }
    const decoders = csvList(flags, '--enable-decoder=')
    assert.ok(decoders.includes('libdav1d'))
    const filters = csvList(flags, '--enable-filter=')
    for (const filter of [...REQUIRED_WINDOWS_FFMPEG_FILTERS, 'ddagrab', 'hwdownload']) {
      assert.ok(filters.includes(filter), `missing Windows filter ${filter}`)
    }
    const muxers = csvList(flags, '--enable-muxer=')
    for (const muxer of REQUIRED_WINDOWS_FFMPEG_MUXERS) {
      assert.ok(muxers.includes(muxer), `missing Windows muxer ${muxer}`)
    }
    const demuxers = csvList(flags, '--enable-demuxer=')
    for (const demuxer of REQUIRED_WINDOWS_FFMPEG_DEMUXERS) {
      assert.ok(demuxers.includes(demuxer), `missing Windows demuxer ${demuxer}`)
    }
    const bsfs = csvList(flags, '--enable-bsf=')
    for (const bsf of REQUIRED_WINDOWS_FFMPEG_BITSTREAM_FILTERS) {
      assert.ok(bsfs.includes(bsf), `missing Windows bsf ${bsf}`)
    }
    const protocols = csvList(flags, '--enable-protocol=')
    for (const proto of REQUIRED_WINDOWS_FFMPEG_PROTOCOLS) {
      assert.ok(protocols.includes(proto), `missing Windows protocol ${proto}`)
    }
  })

  it('rejects unknown platforms and unmatched configure warnings', () => {
    assert.throws(() => trimmedFfmpegConfigureFlags({ platform: 'solaris' }), /Unsupported/)
    assert.doesNotThrow(() => verifyTrimmedConfigureOutput('License: LGPL version 3 or later\n'))
    assert.throws(
      () =>
        verifyTrimmedConfigureOutput(
          'WARNING: Option --enable-filter=bogus did not match anything\n'
        ),
      /rejected an explicit component/
    )
  })

  it('verifyTrimmedRuntimeCapabilities passes when all allowlisted components are listed and throws on any drop', () => {
    const cfg = PLATFORM_CONFIG.windows
    const formatAlias = {
      pcm_u8: 'u8',
      pcm_s16le: 's16le',
      pcm_s24le: 's24le',
      pcm_s32le: 's32le',
      pcm_f32le: 'f32le',
      image_png_pipe: 'png_pipe',
      image_webp_pipe: 'webp_pipe'
    }
    const filterAlias = { buffersrc: 'buffer', abuffersrc: 'abuffer' }
    const bsfAlias = { dump_extradata: 'dump_extra' }
    const makeList = (items, alias = {}) =>
      items.map((name) => ` V..... ${alias[name] ?? name} desc`).join('\n')
    const base = {
      platform: 'windows',
      encodersOutput: makeList([...COMMON_ENCODERS, ...cfg.encoders]),
      decodersOutput: makeList([...COMMON_DECODERS, ...cfg.decoders]),
      filtersOutput: makeList([...COMMON_FILTERS, ...cfg.filters], filterAlias),
      muxersOutput: makeList(COMMON_MUXERS, formatAlias),
      demuxersOutput: makeList(COMMON_DEMUXERS, formatAlias),
      bitstreamFiltersOutput: `Bitstream filters:\n${COMMON_BSFS.map((n) => bsfAlias[n] ?? n).join('\n')}\n`,
      protocolsOutput: `Supported file protocols:\nInput:\n${COMMON_PROTOCOLS.join('\n')}\n`
    }
    assert.doesNotThrow(() => verifyTrimmedRuntimeCapabilities(base))
    assert.throws(
      () =>
        verifyTrimmedRuntimeCapabilities({
          ...base,
          filtersOutput: base.filtersOutput.replace(' ddagrab ', ' other ')
        }),
      /filter:ddagrab/
    )
    assert.throws(
      () =>
        verifyTrimmedRuntimeCapabilities({
          ...base,
          encodersOutput: base.encodersOutput.replace(' h264_qsv ', ' other ')
        }),
      /encoder:h264_qsv/
    )
  })

  it('keeps vendor/ffmpeg/trimmed-pin.json valid with 64-hex SHA-256 hashes', async () => {
    const pin = JSON.parse(
      await readFile(join(repoRoot, 'vendor', 'ffmpeg', 'trimmed-pin.json'), 'utf8')
    )
    assert.equal(pin.schemaVersion, 1)
    for (const name of ['ffmpeg', 'openssl', 'openh264', 'dav1d', 'libvpl', 'zlib', 'nasm']) {
      assert.match(pin[name]?.version ?? '', /^\d+\.\d+\.\d+$/, `${name} version`)
      assert.match(pin[name]?.url ?? '', /^https:\/\//, `${name} url`)
      assert.match(pin[name]?.sha256 ?? '', /^[0-9a-f]{64}$/, `${name} sha256`)
    }
  })

  it('keeps every FFmpeg format, encoder, bitstream filter, and filter used in videorc-backend in the trimmed allowlist', async () => {
    const backendSrc = join(repoRoot, 'crates', 'videorc-backend', 'src')
    const files = await listRustFiles(backendSrc)
    assert.ok(files.length > 20, 'expected backend Rust source files')

    const allMuxers = new Set(COMMON_MUXERS)
    const allDemuxers = new Set(COMMON_DEMUXERS)
    const allIndevs = new Set([
      ...PLATFORM_CONFIG.linux.indevs,
      ...PLATFORM_CONFIG.windows.indevs,
      ...PLATFORM_CONFIG.macos.indevs
    ])
    const allEncoders = new Set([
      ...COMMON_ENCODERS,
      ...PLATFORM_CONFIG.linux.encoders,
      ...PLATFORM_CONFIG.windows.encoders,
      ...PLATFORM_CONFIG.macos.encoders
    ])
    const allFilters = new Set([
      ...COMMON_FILTERS,
      ...PLATFORM_CONFIG.linux.filters,
      ...PLATFORM_CONFIG.windows.filters,
      ...PLATFORM_CONFIG.macos.filters
    ])
    const allBsfs = new Set(COMMON_BSFS)

    const formatAliases = new Map([
      ['f32le', 'pcm_f32le'],
      ['s16le', 'pcm_s16le'],
      ['s24le', 'pcm_s24le'],
      ['s32le', 'pcm_s32le'],
      ['u8', 'pcm_u8']
    ])
    // Test-only or explicitly GPL encoders never bundled in shipped LGPL FFmpeg.
    const ignoredTestOnlyEncoders = new Set(['copy', 'libx264', 'libx265', 'libopus', 'libmp3lame'])

    // Real FFmpeg filter names to flag if introduced anywhere in backend filter
    // strings without being added to scripts/lib/ffmpeg-trimmed-flags.mjs.
    const knownFfmpegFilters = new Set([
      ...allFilters,
      'alimiter',
      'allrgb',
      'alphamerge',
      'amovie',
      'anullsink',
      'ass',
      'atadenoise',
      'avgblur',
      'bandpass',
      'bandreject',
      'biquad',
      'blackdetect',
      'blackframe',
      'blend',
      'chromahold',
      'chromakey',
      'chromashift',
      'colorkey',
      'colorlevels',
      'colormatrix',
      'curves',
      'dblur',
      'deband',
      'deblock',
      'deflicker',
      'dejudder',
      'delogo',
      'deshake',
      'detelecine',
      'drawbox',
      'drawgrid',
      'drawtext',
      'dynaudnorm',
      'edgedetect',
      'equalizer',
      'extractplanes',
      'fieldmatch',
      'fifo',
      'afifo',
      'framerate',
      'gradfun',
      'haldclut',
      'histeq',
      'hqdn3d',
      'hqx',
      'hue',
      'huesaturation',
      'idet',
      'interlace',
      'kerndeint',
      'lenscorrection',
      'limiter',
      'lut',
      'lut1d',
      'lut3d',
      'lutrgb',
      'lutyuv',
      'maskedmerge',
      'mcdeint',
      'mergeplanes',
      'negate',
      'nlmeans',
      'noise',
      'normalize',
      'owdenoise',
      'palettegen',
      'paletteuse',
      'perspective',
      'pp',
      'premultiply',
      'psnr',
      'pullup',
      'removelogo',
      'reverse',
      'rotate',
      'sab',
      'scale2ref',
      'scdet',
      'scroll',
      'setfield',
      'setrange',
      'shuffleframes',
      'shuffleplanes',
      'sidechaincompress',
      'sidechaingate',
      'smartblur',
      'sobel',
      'spp',
      'ssim',
      'stereo3d',
      'subtitles',
      'super2xsai',
      'swaprect',
      'swapuv',
      'telecine',
      'tmix',
      'tonemap',
      'unpremultiply',
      'unsharp',
      'uspp',
      'vaguedenoiser',
      'vfrdet',
      'vibrance',
      'vidstabdetect',
      'vidstabtransform',
      'vignette',
      'vmafmotion',
      'w3fdif',
      'xfade',
      'yadif',
      'zoompan'
    ])
    // Filters explicitly tested as ABSENT in production backend assertions
    // (recording.rs asserts CAPTURE_AUDIO_FILTER does not contain them).
    const explicitlyForbiddenInBackend = new Set(['dynaudnorm', 'alimiter'])
    // Placeholder strings in unit tests that are not real filter expressions.
    const ignoredTestFilterPlaceholders = new Set(['graph'])

    const missingFormats = []
    const missingEncoders = []
    const missingBsfs = []
    const missingFilters = []
    let matchedFormatCalls = 0
    let matchedEncoderCalls = 0

    const checkFormat = (raw, rel) => {
      matchedFormatCalls += 1
      const mapped = formatAliases.get(raw) ?? raw
      if (!allMuxers.has(mapped) && !allDemuxers.has(mapped) && !allIndevs.has(mapped)) {
        missingFormats.push(`${rel}: -f ${raw}`)
      }
    }
    const checkEncoder = (enc, rel) => {
      matchedEncoderCalls += 1
      if (!ignoredTestOnlyEncoders.has(enc) && !allEncoders.has(enc)) {
        missingEncoders.push(`${rel}: -c ${enc}`)
      }
    }

    for (const file of files) {
      const content = await readFile(file, 'utf8')
      const rel = file.slice(repoRoot.length + 1)

      for (const m of content.matchAll(
        /"-f"(?:\.to_string\(\)|\.into\(\))?\s*,\s*(?:OsString::from\()?"([a-z0-9_]+)"/g
      )) {
        checkFormat(m[1], rel)
      }
      for (const m of content.matchAll(/\.arg\("-f"\)\s*\.arg\("([a-z0-9_]+)"\)/g)) {
        checkFormat(m[1], rel)
      }

      for (const m of content.matchAll(
        /"-c:[va]"(?:\.to_string\(\)|\.into\(\))?\s*,\s*(?:OsString::from\()?"([a-z0-9_]+)"/g
      )) {
        checkEncoder(m[1], rel)
      }
      for (const m of content.matchAll(/\.arg\("-c:[va]"\)\s*\.arg\("([a-z0-9_]+)"\)/g)) {
        checkEncoder(m[1], rel)
      }

      for (const m of content.matchAll(/codec:\s*"([a-z0-9_]+)"/g)) {
        const enc = m[1]
        if (enc.startsWith('h264_') || enc.startsWith('hevc_') || enc === 'libopenh264') {
          checkEncoder(enc, rel)
        }
      }

      for (const m of content.matchAll(
        /"-bsf(?::[va])?"(?:\.to_string\(\)|\.into\(\))?\s*,\s*(?:OsString::from\()?"([a-z0-9_]+)/g
      )) {
        const bsf = m[1]
        if (!allBsfs.has(bsf)) {
          missingBsfs.push(`${rel}: -bsf ${bsf}`)
        }
      }

      // Direct literal -vf / -af / -filter_complex arguments: parse EVERY
      // filter name (with or without `=`), even if outside knownFfmpegFilters.
      const literalFilterRegexes = [
        /"-(?:vf|af|filter_complex)"(?:\.to_string\(\)|\.into\(\))?\s*,\s*(?:OsString::from\()?"([^"]+)"/g,
        /\.arg\("-(?:vf|af|filter_complex)"\)\s*\.arg\("([^"]+)"\)/g
      ]
      for (const re of literalFilterRegexes) {
        for (const m of content.matchAll(re)) {
          for (const segment of m[1].split(/[;,]/)) {
            const stripped = segment.replace(/\[[^\]]*\]/g, '').trim()
            if (!stripped) continue
            const fname = stripped.split(/[=:\s]/)[0]
            if (
              /^[a-z][a-z0-9_]+$/.test(fname) &&
              !ignoredTestFilterPlaceholders.has(fname) &&
              !allFilters.has(fname)
            ) {
              missingFilters.push(`${rel}: literal filter ${fname}`)
            }
          }
        }
      }

      // Dynamically assembled filter expressions (format!(...), concat!(...),
      // push_str(...)): check both `name=` and bare `,name` / `]name` filters.
      const lines = content.split('\n')
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i]
        const trimmed = line.trim()
        if (trimmed.startsWith('//') || trimmed.startsWith('assert!(!')) continue
        for (const m of line.matchAll(/(?:["',;\]]\s*)([a-z][a-z0-9_]{2,})=/g)) {
          const cand = m[1]
          if (
            knownFfmpegFilters.has(cand) &&
            !explicitlyForbiddenInBackend.has(cand) &&
            !allFilters.has(cand)
          ) {
            missingFilters.push(`${rel}:${i + 1}: ${cand}`)
          }
        }
        // Bare no-argument filters inside quoted filter chains (e.g. `",hwupload"`, `"]vflip["`).
        for (const qm of line.matchAll(/"([^"]+)"/g)) {
          const lit = qm[1]
          if (!/[,;\]]/.test(lit)) continue
          for (const m of lit.matchAll(/(?:^|[,;\]])([a-z][a-z0-9_]{3,})(?=$|[,;\[])/g)) {
            const cand = m[1]
            if (
              knownFfmpegFilters.has(cand) &&
              !explicitlyForbiddenInBackend.has(cand) &&
              !allFilters.has(cand)
            ) {
              missingFilters.push(`${rel}:${i + 1}: ${cand}`)
            }
          }
        }
      }
    }

    assert.ok(
      matchedFormatCalls >= 60,
      `expected scanner to inspect >= 60 backend -f calls, saw ${matchedFormatCalls}`
    )
    assert.ok(
      matchedEncoderCalls >= 30,
      `expected scanner to inspect >= 30 backend encoder calls, saw ${matchedEncoderCalls}`
    )
    assert.deepEqual(missingFormats, [], `Backend uses -f formats missing from allowlist: ${missingFormats.join(', ')}`)
    assert.deepEqual(missingEncoders, [], `Backend uses encoders missing from allowlist: ${missingEncoders.join(', ')}`)
    assert.deepEqual(missingBsfs, [], `Backend uses bsfs missing from allowlist: ${missingBsfs.join(', ')}`)
    assert.deepEqual(missingFilters, [], `Backend uses filters missing from allowlist: ${missingFilters.join(', ')}`)
  })

  it('release workflows cache only SHA-256-verified source tarballs and linux.yml installs FFmpeg deps before building', async () => {
    const winSign = await readFile(
      join(repoRoot, '.github', 'workflows', 'sign-windows-alpha.yml'),
      'utf8'
    )
    assert.ok(winSign.includes('path: vendor/ffmpeg/_src'))
    assert.ok(!winSign.includes('vendor/ffmpeg/windows-x64'))
    assert.ok(winSign.includes('node scripts/fetch-ffmpeg-windows.mjs --force'))
    assert.ok(winSign.includes('mingw-w64-ucrt-x86_64-meson'))
    assert.ok(winSign.includes('mingw-w64-ucrt-x86_64-cmake'))

    const winRel = await readFile(
      join(repoRoot, '.github', 'workflows', 'release-windows-alpha.yml'),
      'utf8'
    )
    assert.ok(winRel.includes('path: vendor/ffmpeg/_src'))
    assert.ok(!winRel.includes('vendor/ffmpeg/windows-x64'))
    assert.ok(!winRel.includes('windows-pin.json'))
    assert.ok(winRel.includes('mingw-w64-ucrt-x86_64-meson'))

    const linuxRel = await readFile(
      join(repoRoot, '.github', 'workflows', 'release-linux-alpha.yml'),
      'utf8'
    )
    assert.ok(linuxRel.includes('path: vendor/ffmpeg/_src'))
    assert.ok(!linuxRel.includes('vendor/ffmpeg/linux-x64'))
    assert.ok(linuxRel.includes('node scripts/fetch-ffmpeg-linux.mjs --force'))
    assert.ok(linuxRel.includes('meson'))
    assert.ok(linuxRel.includes('ninja-build'))

    const linuxCi = await readFile(join(repoRoot, '.github', 'workflows', 'linux.yml'), 'utf8')
    assert.ok(!linuxCi.includes('linux-pin.json'), 'linux.yml must not key cache on old linux-pin.json')
    assert.ok(linuxCi.includes('trimmed-pin.json'))
    assert.ok(linuxCi.includes('libva-dev'))
    assert.ok(linuxCi.includes('libdrm-dev'))
    assert.ok(linuxCi.includes('libpulse-dev'))
    assert.ok(linuxCi.includes('nasm'))
    assert.ok(linuxCi.includes('meson'))
    assert.ok(linuxCi.includes('ninja-build'))
    const installIdx = linuxCi.indexOf('Install backend and GPUI platform headers')
    const fetchIdx = linuxCi.indexOf('Fetch and verify pinned Linux FFmpeg')
    assert.ok(installIdx > 0 && fetchIdx > installIdx, 'linux.yml must install headers/nasm/meson BEFORE building FFmpeg')

    for (const wfName of ['gpui-windows.yml', 'windows.yml']) {
      const wf = await readFile(join(repoRoot, '.github', 'workflows', wfName), 'utf8')
      assert.ok(wf.includes('scripts/build-ffmpeg-windows.mjs'), `${wfName} cache key must include build-ffmpeg-windows.mjs`)
      assert.ok(wf.includes('mingw-w64-ucrt-x86_64-meson'), `${wfName} must install MSYS2 meson`)
      assert.ok(wf.includes('mingw-w64-ucrt-x86_64-cmake'), `${wfName} must install MSYS2 cmake`)
    }
  })
})
