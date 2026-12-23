import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createHash } from 'node:crypto'
import { test } from 'node:test'
import {
  CAPTURE_FLAGS,
  verifyCaptureConfigureOutput,
  hasDshowClockProtocol,
  peImports,
  verifySystemImports,
  verifyNormalizedCapture,
  verifyWindowsCaptureManifest,
  windowsCaptureProbeFailureMessage
} from '../ffmpeg-capture-windows.mjs'

function pe(dll = 'KERNEL32.dll') {
  const bytes = Buffer.alloc(1024)
  bytes.write('MZ')
  bytes.writeUInt32LE(0x80, 0x3c)
  bytes.write('PE\0\0', 0x80)
  bytes.writeUInt16LE(0x8664, 0x84)
  bytes.writeUInt16LE(1, 0x86)
  bytes.writeUInt16LE(240, 0x94)
  const optional = 0x98
  bytes.writeUInt16LE(0x20b, optional)
  bytes.writeUInt32LE(16, optional + 108)
  bytes.writeUInt32LE(0x1000, optional + 120)
  bytes.writeUInt32LE(40, optional + 124)
  const section = optional + 240
  bytes.writeUInt32LE(0x1000, section + 12)
  bytes.writeUInt32LE(512, section + 16)
  bytes.writeUInt32LE(512, section + 20)
  bytes.writeUInt32LE(0x1080, 512 + 12)
  bytes.write(dll + '\0', 640)
  return bytes
}
function tone(rate) {
  const bytes = Buffer.alloc(4800 * 8)
  for (let frame = 0; frame < 4800; frame++) {
    const sample = 0.12 * Math.sin((2 * Math.PI * 997 * frame) / rate)
    bytes.writeFloatLE(sample, frame * 8)
    bytes.writeFloatLE(sample, frame * 8 + 4)
  }
  return bytes
}

test('capture worker requires exact protocol, static minimal recipe, and measured48k stereo', () => {
  const help =
    '  -videorc_audio_clock <boolean> export exact packet capture clock metadata (Videorc DShow clock protocol 1) (default false)'
  assert.equal(hasDshowClockProtocol(help), true)
  for (const bad of [
    '',
    help.replace('protocol 1)', 'protocol 10)'),
    help.replace('protocol 1)', 'protocol 0)')
  ])
    assert.equal(hasDshowClockProtocol(bad), false)
  for (const required of [
    '--disable-network',
    '--disable-gpl',
    '--disable-nonfree',
    '--enable-static',
    '--extra-ldflags=-static'
  ])
    assert.ok(CAPTURE_FLAGS.includes(required))
  assert.ok(Math.abs(verifyNormalizedCapture(tone(48000)).measuredFrequency - 997) < 1)
  assert.throws(() => verifyNormalizedCapture(tone(44100)), /48 kHz/)
  assert.throws(() => verifyNormalizedCapture(Buffer.alloc(4800 * 8)), /tone/)
  const invalid = tone(48000)
  invalid.writeFloatLE(NaN, 32)
  assert.throws(() => verifyNormalizedCapture(invalid), /invalid stereo/)
  assert.throws(() => verifyNormalizedCapture(tone(48000).subarray(1)), /complete stereo/)
})

test('actual PE import table refuses wrong architecture malformed ranges and compiler runtime DLLs', () => {
  assert.deepEqual(peImports(pe()), ['kernel32.dll'])
  verifySystemImports(peImports(pe()))
  assert.throws(() => verifySystemImports(peImports(pe('libwinpthread-1.dll'))), /unbundled/)
  assert.throws(() => verifySystemImports(peImports(pe('msys-2.0.dll'))), /unbundled/)
  const arm = pe()
  arm.writeUInt16LE(0xaa64, 0x84)
  assert.throws(() => peImports(arm), /x64/)
  const small = pe()
  small.writeUInt16LE(16, 0x94)
  assert.throws(() => peImports(small), /Truncated/)
  const outside = pe()
  outside.writeUInt32LE(0x2000, 512 + 12)
  assert.throws(() => peImports(outside), /outside/)
  assert.throws(() => peImports(pe().subarray(0, 500)), /Malformed/)
})

test('capture manifests bind source recipe patch executable license and actual system dependencies', () => {
  const bundle = mkdtempSync(join(tmpdir(), 'videorc-capture-manifest-'))
  const hash = (value) => createHash('sha256').update(value).digest('hex')
  const patch = 'maintained exact patch'
  const expected = {
    version: '8.1.2',
    sourceSha256: 'source-hash',
    protocol: 1,
    configureFlags: CAPTURE_FLAGS,
    patchSha256: hash(patch),
    recipeSha256: 'recipe-hash'
  }
  const manifest = { ...expected, executableSha256: hash(pe()) }
  try {
    mkdirSync(join(bundle, 'bin'))
    mkdirSync(join(bundle, 'capture/source-patches'), { recursive: true })
    writeFileSync(join(bundle, 'bin/ffmpeg-capture.exe'), pe())
    writeFileSync(join(bundle, 'capture/MANIFEST.json'), JSON.stringify(manifest))
    writeFileSync(join(bundle, 'capture/source-patches/dshow-capture-clock.patch'), patch)
    writeFileSync(join(bundle, 'capture/LICENSE.txt'), 'GNU LESSER GENERAL PUBLIC LICENSE')
    writeFileSync(join(bundle, 'capture/TOOLCHAIN.txt'), 'GCC and make versions')
    assert.deepEqual(verifyWindowsCaptureManifest(bundle, expected).dependencies, ['kernel32.dll'])
    for (const key of [
      'version',
      'sourceSha256',
      'protocol',
      'configureFlags',
      'patchSha256',
      'recipeSha256',
      'executableSha256'
    ]) {
      writeFileSync(
        join(bundle, 'capture/MANIFEST.json'),
        JSON.stringify({ ...manifest, [key]: 'wrong' })
      )
      assert.throws(() => verifyWindowsCaptureManifest(bundle, expected), /match/)
    }
    // A signed release bundle: Authenticode rewrote the executable, so only its
    // hash may differ; every other field is still enforced.
    writeFileSync(
      join(bundle, 'capture/MANIFEST.json'),
      JSON.stringify({ ...manifest, executableSha256: 'signed-bytes' })
    )
    assert.throws(() => verifyWindowsCaptureManifest(bundle, expected), /hash/)
    assert.deepEqual(
      verifyWindowsCaptureManifest(bundle, expected, { signed: true }).dependencies,
      ['kernel32.dll']
    )
    writeFileSync(
      join(bundle, 'capture/MANIFEST.json'),
      JSON.stringify({ ...manifest, executableSha256: 'signed-bytes', recipeSha256: 'wrong' })
    )
    assert.throws(() => verifyWindowsCaptureManifest(bundle, expected, { signed: true }), /match/)
    writeFileSync(join(bundle, 'capture/MANIFEST.json'), JSON.stringify(manifest))
    writeFileSync(join(bundle, 'capture/source-patches/dshow-capture-clock.patch'), 'wrong patch')
    assert.throws(() => verifyWindowsCaptureManifest(bundle, expected), /patch/)
    rmSync(join(bundle, 'capture/MANIFEST.json'))
    assert.throws(() => verifyWindowsCaptureManifest(bundle, expected), /ENOENT/)
  } finally {
    rmSync(bundle, { recursive: true, force: true })
  }
})

test('capture probe names a missing MANIFEST as the cold rebuild path, not a silent packaging skip', () => {
  const bundle = 'D:\\a\\videorc\\videorc\\vendor\\ffmpeg\\windows-x64'
  const missing = windowsCaptureProbeFailureMessage(bundle, {
    code: 'ENOENT',
    path: `${bundle}\\capture\\MANIFEST.json`,
    message: `ENOENT: no such file or directory, open '${bundle}\\capture\\MANIFEST.json'`
  })
  assert.match(missing, /not built yet/)
  assert.match(missing, /Building from the pinned Windows capture source/)
  assert.match(missing, /refuse to continue without a verified worker/)
  assert.doesNotMatch(missing, /ENOENT: no such file/)

  const mismatch = windowsCaptureProbeFailureMessage(
    bundle,
    new Error('Capture worker hash does not match its manifest.')
  )
  assert.match(mismatch, /Capture worker check failed/)
  assert.match(mismatch, /hash does not match/)
})

test('build wrapper carries current Node into MSYS2 without installing machine tooling', () => {
  const wrapper = readFileSync(
    new URL('../build-ffmpeg-capture-windows.mjs', import.meta.url),
    'utf8'
  )
  const recipe = readFileSync(
    new URL('../build-ffmpeg-capture-windows.sh', import.meta.url),
    'utf8'
  )
  assert.match(wrapper, /VIDEORC_NODE_EXECUTABLE: process\.execPath/)
  assert.match(recipe, /NODE_EXE="\$\(cygpath -u/)
  assert.doesNotMatch(wrapper, /pacman|winget|choco/)
})

test('capture configure rejects unknown components before compilation and enables the PCM muxer', () => {
  assert.ok(CAPTURE_FLAGS.includes('--enable-muxer=pcm_f32le'))
  assert.ok(!CAPTURE_FLAGS.includes('--enable-muxer=f32le'))
  verifyCaptureConfigureOutput('Enabled muxers:\npcm_f32le\n')
  for (const option of ['--enable-muxer=f32le', '--disable-filter=missing']) {
    assert.throws(
      () =>
        verifyCaptureConfigureOutput(`configuration
WARNING: Option ${option} did not match anything
`),
      /explicit component/
    )
  }
})

test('the DirectShow clock patch accepts an unticked clock and drops pre-roll', () => {
  // Field Intel SST microphone, first packet: clock_hr=S_FALSE and a sample
  // time 10 ms before the graph start. IReferenceClock::GetTime answers
  // S_FALSE, with a valid time, when its 1 ms tick has not advanced since the
  // wave capture filter's own read.
  const patch = readFileSync(
    new URL('../patches/dshow-capture-clock.patch', import.meta.url),
    'utf8'
  )
  assert.match(patch, /\(clock_hr != S_OK && clock_hr != S_FALSE\)/)
  assert.match(patch, /\(clock_hr == S_OK \|\| clock_hr == S_FALSE\)/)
  assert.doesNotMatch(patch, /clock_hr != S_OK \|\|/)
  assert.doesNotMatch(patch, /&& clock_hr == S_OK &&/)
  // The pre-roll buffer is dropped, not refused: it must not start the PCM
  // timeline 18 ms off the delivery-stamped buffers after it.
  assert.match(
    patch,
    /\(hr == S_OK \|\| hr == VFW_S_NO_STOP_TIME\) && sampletime < 0\)\n\+\s+return S_OK;/
  )
})

test('every refused DirectShow clock record names the check it failed', () => {
  // A field stop 32 s into an idle session printed a bare INVALID record, so
  // a starved capture thread could not be told from a broken device.
  const patch = readFileSync(
    new URL('../patches/dshow-capture-clock.patch', import.meta.url),
    'utf8'
  )
  assert.doesNotMatch(patch, /VIDEORC_DSHOW_CLOCK_INVALID\\n/)
  for (const reason of [
    'receive-times',
    'buffer',
    'missing',
    'status',
    'sample-time',
    'delivery-delay',
    'wall-bracket',
    'format',
    'packet-length',
    'packet-mismatch'
  ])
    assert.ok(patch.includes(`"${reason}"`) || patch.includes(`reason=${reason}`), reason)
  assert.match(patch, /capture_clock\.valid = !capture_clock\.invalid;/)
})

test('the worker refuses a late or long DirectShow packet only where the backend does', () => {
  // The worker kept 100 ms caps after the backend's `dshow_anchor` moved to
  // 1 s (plan 195 S2). A loaded laptop delivered Intel SST buffers 102-267 ms
  // late, and each one stopped the microphone for 3-15 s of a recording. The
  // backend's 100 ms age check drops a stale packet; the worker must not
  // refuse one first.
  const patch = readFileSync(
    new URL('../patches/dshow-capture-clock.patch', import.meta.url),
    'utf8'
  )
  const adapter = readFileSync(
    new URL('../../crates/videorc-backend/src/audio_capture_adapter.rs', import.meta.url),
    'utf8'
  )
  assert.match(adapter, /\|\| graph - sample > 10_000_000\n/)
  assert.match(patch, /graphtime - sampletime > 10000000\)/)
  assert.match(adapter, /\|\| frames > rate\n/)
  assert.match(patch, /if \(capture_clock\.frames > capture_clock\.rate\)/)
  assert.doesNotMatch(patch, /frames \* 10 >/)
  // Both sides cap the wall bracket at 1 ms; the worker reads it again after a
  // preemption instead of refusing the packet (a 1.07 ms bracket stopped one).
  assert.match(adapter, /\|\| after - before > 10_000\n/)
  assert.match(patch, /after - before > 10000\)/)
  assert.match(
    patch,
    /\} while \(--bracket_reads > 0 &&\n\+\s+videorc_filetime\(wall_after\) - videorc_filetime\(wall_before\) > 10000\);/
  )
})

test('the worker asks for 16 capture buffers and keeps 20 ms ones when a filter refuses', () => {
  const patch = readFileSync(
    new URL('../patches/dshow-capture-clock.patch', import.meta.url),
    'utf8'
  )
  const adapter = readFileSync(
    new URL('../../crates/videorc-backend/src/audio_capture_adapter.rs', import.meta.url),
    'utf8'
  )
  const count = Number(
    /"videorc_audio_buffers",.*OFFSET\(videorc_audio_buffers\), AV_OPT_TYPE_INT, \{\.i64=(\d+)\}/.exec(
      patch
    )?.[1]
  )
  assert.equal(count, 16)
  // 0 and -1 leave the count to the filter; neither asks for zero buffers.
  assert.match(
    patch,
    /if \(ctx->videorc_audio_clock && ctx->videorc_audio_buffers > 0\)\n\+\s+props\.cBuffers = ctx->videorc_audio_buffers;/
  )
  // A refused count is taken back and the size asked for again: the filter's
  // default size can be 500 ms, which the backend drops as stale. The whole
  // branch is matched, so only a request without a count can give up early.
  assert.match(
    patch,
    /\+\s+if \(IAMBufferNegotiation_SuggestAllocatorProperties\(buffer_negotiation, &props\) != S_OK\) \{\n\+\s+if \(props\.cBuffers == -1\)\n\+\s+goto end;\n(?:\+\s+\/?\*.*\n)*\+\s+props\.cBuffers = -1;\n\+\s+if \(IAMBufferNegotiation_SuggestAllocatorProperties\(buffer_negotiation, &props\) != S_OK\)\n\+\s+goto end;\n\+\s+\}\n/
  )
  // FFmpeg drops from 62 % of -rtbufsize: every capture buffer must fit below
  // that at 48 kHz float stereo.
  const milliseconds = Number(/"-audio_buffer_size",\s+"(\d+)"/.exec(adapter)?.[1])
  const rtbufsize = Number(/"-rtbufsize",\s+"(\d+)"/.exec(adapter)?.[1])
  assert.ok((count * milliseconds * 48000 * 8) / 1000 < rtbufsize * 0.62)
})
