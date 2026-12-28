import { spawnSync } from 'node:child_process'

// True when the ffmpeg binary can actually run. Used to skip the ffmpeg-spawning
// integration tests where no binary is present. Where VIDEORC_REQUIRE_FFMPEG is
// '1' (the hosted Node test job, which has the pinned one), a missing binary
// throws, so the test file fails instead. The Rust tests read the same variable.
export function ffmpegAvailable(
  ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg',
  required = process.env.VIDEORC_REQUIRE_FFMPEG === '1'
) {
  let runs = false
  try {
    runs = spawnSync(ffmpegPath, ['-version'], { stdio: 'ignore' }).status === 0
  } catch {
    runs = false
  }
  if (!runs && required) {
    throw new Error(`VIDEORC_REQUIRE_FFMPEG is set, but ${ffmpegPath} does not run`)
  }
  return runs
}

// Video codec args for synthetic H.264 fixtures, picked from what this ffmpeg
// can actually encode. The vendored Linux FFmpeg is LGPL (OpenH264, no
// libx264), and `docs/linux-dev-loop.md` points VIDEORC_SMOKE_FFMPEG_PATH at
// it, so a hardcoded `-c:v libx264` failed every fixture there. The Windows
// LGPL pin is only required to have Media Foundation's `h264_mf` (#1081),
// encoded with the quality args the repair path ships on it.
const FIXTURE_H264_ENCODERS = [
  ['libx264', ['-c:v', 'libx264', '-preset', 'ultrafast']],
  ['libopenh264', ['-c:v', 'libopenh264', '-b:v', '4M']],
  ['h264_videotoolbox', ['-c:v', 'h264_videotoolbox', '-b:v', '4M']],
  ['h264_mf', ['-c:v', 'h264_mf', '-rate_control', 'quality', '-quality', '90']]
]

export function fixtureH264EncoderArgsFor(encodersOutput) {
  const names = new Set(
    String(encodersOutput)
      .split('\n')
      .map((line) => line.trim().split(/\s+/)[1])
      .filter(Boolean)
  )
  return FIXTURE_H264_ENCODERS.find(([name]) => names.has(name))?.[1] ?? null
}

export function fixtureH264EncoderArgs(
  ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
) {
  let output = ''
  try {
    output =
      spawnSync(ffmpegPath, ['-hide_banner', '-encoders'], { encoding: 'utf8', timeout: 10000 })
        .stdout ?? ''
  } catch {
    output = ''
  }
  return fixtureH264EncoderArgsFor(output) ?? ['-c:v', 'libx264', '-preset', 'ultrafast']
}
