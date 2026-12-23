import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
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
  trimmedFfmpegConfigureFlags,
  verifyTrimmedConfigureOutput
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
        'select'
      ]) {
        assert.ok(filters.includes(required), `${platform}: missing filter ${required}`)
      }

      const encoders = csvList(flags, '--enable-encoder=')
      assert.ok(!encoders.includes('libx264'))
      assert.ok(!encoders.includes('libx265'))
      assert.ok(!encoders.includes('libfdk_aac'))
      assert.ok(encoders.includes('wrapped_avframe'))

      const decoders = csvList(flags, '--enable-decoder=')
      assert.ok(decoders.includes('wrapped_avframe'))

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
        'ffmetadata'
      ]) {
        assert.ok(muxers.includes(muxer), `${platform}: missing muxer ${muxer}`)
      }

      const protocols = csvList(flags, '--enable-protocol=')
      for (const proto of ['file', 'pipe', 'rtmp', 'rtmps', 'tls', 'http', 'https', 'hls']) {
        assert.ok(protocols.includes(proto), `${platform}: missing protocol ${proto}`)
      }
    })
  }

  it('linux: satisfies every required Linux capability policy item', () => {
    const flags = trimmedFfmpegConfigureFlags({ platform: 'linux' })
    for (const cfgFlag of REQUIRED_LINUX_FFMPEG_CONFIGURATION) {
      assert.ok(flags.includes(cfgFlag), `missing Linux configure flag ${cfgFlag}`)
    }
    const encoders = csvList(flags, '--enable-encoder=')
    for (const enc of REQUIRED_LINUX_H264_ENCODERS) {
      assert.ok(encoders.includes(enc), `missing Linux encoder ${enc}`)
    }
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

  it('windows: satisfies every required Windows capability policy item', () => {
    const flags = trimmedFfmpegConfigureFlags({ platform: 'windows' })
    assert.ok(flags.includes('--enable-schannel'))
    assert.ok(flags.includes('--enable-mediafoundation'))
    assert.ok(flags.includes('--enable-libopenh264'))
    const encoders = csvList(flags, '--enable-encoder=')
    for (const enc of REQUIRED_WINDOWS_FFMPEG_ENCODERS) {
      assert.ok(encoders.includes(enc), `missing Windows encoder ${enc}`)
    }
    const filters = csvList(flags, '--enable-filter=')
    for (const filter of REQUIRED_WINDOWS_FFMPEG_FILTERS) {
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

  it('keeps vendor/ffmpeg/trimmed-pin.json valid with 64-hex SHA-256 hashes', async () => {
    const pin = JSON.parse(
      await readFile(join(repoRoot, 'vendor', 'ffmpeg', 'trimmed-pin.json'), 'utf8')
    )
    assert.equal(pin.schemaVersion, 1)
    for (const name of ['ffmpeg', 'openssl', 'openh264', 'zlib']) {
      assert.match(pin[name]?.version ?? '', /^\d+\.\d+\.\d+$/, `${name} version`)
      assert.match(pin[name]?.url ?? '', /^https:\/\//, `${name} url`)
      assert.match(pin[name]?.sha256 ?? '', /^[0-9a-f]{64}$/, `${name} sha256`)
    }
  })
})
