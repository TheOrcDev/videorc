#!/usr/bin/env node
// Separate source recordings fixture smoke (plan 157).
//
// No camera or microphone is needed. Two backend fixture tests run first:
//
//   - `compositor::scene_switch_tests::source_iso_artifact_fixture` renders a
//     camera-in-screen scene through the production publisher with the ISO
//     legs armed and dumps every frame of the Combined, Screen and Camera
//     legs (CPU and Metal on macOS);
//   - `session_audio::mix_tests::source_iso_audio_artifact_fixture` runs the
//     real audio bus with a 440 Hz microphone and a 1 kHz system source
//     through the production tap wiring and dumps the PCM each muxer reads
//     (the bus FIFO for Combined, the role taps for Screen and Camera).
//
// This smoke encodes each leg into a real file beside the others, with the
// routed PCM of its role, then proves:
//
//   - the take gate passes (role files present, canvas, audio titles, drift),
//   - the Camera file is the fixture camera's own 4:3 size on the 16:9 canvas
//     and reaches every edge: no pillarbox or letterbox (plan 200 D2),
//   - each file's decoded audio carries its role's source and nothing else
//     (Screen = system tone, Camera = microphone tone, Combined = both),
//   - every decoded frame of every file matches the compositor reference
//     (the Screen file has no camera inset; the Camera file is camera-only),
//   - a second camera that is in no scene has its own file, with the same
//     microphone (plan 279 M7),
//   - each file passes the honest recording analyzer,
//   - a swapped title pairing is rejected by the take gate, and swapped
//     samples under the right titles are rejected by the audio source gate.
//
// Device acceptance with a real camera still happens through the packaged app
// (`pnpm smoke:separate-source-take -- <combined-file>`).

import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, renameSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { fixtureH264EncoderArgs } from './lib/ffmpeg-available.mjs'
import { runSmokeCargoTest } from './lib/smoke-cargo-test.mjs'
import { spawnProcessGroup } from './lib/process-group.mjs'
import { analyzeRecording, writeReports } from './lib/recording-analyzer.mjs'
import { assertSceneSwitchPixels } from './lib/scene-switch-pixels.mjs'
import {
  ROLE_AUDIO_TITLES,
  TAKE_ROLES,
  roleOfFile,
  evaluateRoleAudioSources,
  evaluateTake,
  summarizeRoleProbe,
  takeSiblingPaths,
  toneAmplitude
} from './lib/separate-source-take-gates.mjs'

const root = resolve(import.meta.dirname, '..')
const directory = mkdtempSync(join(tmpdir(), 'videorc-separate-source-fixture-'))
const ffmpeg = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
// The H.264 encoder this FFmpeg actually has: libx264 at CRF 12 where it
// exists, else OpenH264 (the vendored LGPL Linux build has no libx264) or
// Media Foundation (the vendored LGPL Windows build).
const FIXTURE_VIDEO_CODEC_ARGS = (() => {
  const args = fixtureH264EncoderArgs(ffmpeg)
  return args.includes('libx264') ? [...args, '-crf', '12'] : args
})()
const ffprobe = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const WIDTH = 64
const HEIGHT = 36
// Mirrors `source_iso_artifact_fixture` (plan 200 D2): the Camera file is the
// fixture camera's own 4:3 size, not the 16:9 canvas.
const CAMERA_WIDTH = 48
const CAMERA_HEIGHT = 36
const FPS = 30
// Mirrors `source_iso_audio_artifact_fixture` in `session_audio.rs`.
const MICROPHONE_HZ = 440
const SYSTEM_HZ = 1000
const EXPECTED_LEVELS = { microphone: 0.5, system: 0.3 }
// The fixture's steady second (bus frames 48000..96000): whole cycles of
// both tones, past the system attach ramp.
const ANALYSIS_FRAMES = { start: 48000, end: 96000 }
// Plan 279 M7: a second camera, in no scene, with a file of its own.
const FILES = [...TAKE_ROLES, 'camera-2']
const canvas = { width: WIDTH, height: HEIGHT, fps: FPS }
const cameraVideo = { width: CAMERA_WIDTH, height: CAMERA_HEIGHT }
const expected = {
  roles: FILES,
  video: canvas,
  cameraVideos: { camera: cameraVideo, 'camera-2': { width: WIDTH, height: HEIGHT } }
}
/** The raster each role's frames were dumped at. */
const roleSize = (role) =>
  role === 'camera'
    ? { width: CAMERA_WIDTH, height: CAMERA_HEIGHT }
    : { width: WIDTH, height: HEIGHT }

console.log(`Separate source fixture evidence: ${directory}`)
await runSmokeCargoTest(
  [
    'test',
    '-p',
    'videorc-backend',
    '--bin',
    'videorc-backend',
    '--',
    '--exact',
    'compositor::scene_switch_tests::source_iso_artifact_fixture',
    'session_audio::mix_tests::source_iso_audio_artifact_fixture',
    '--nocapture'
  ],
  { cwd: root, env: { ...process.env, VIDEORC_SOURCE_ISO_ARTIFACT_DIR: directory } }
)
for (const role of FILES) {
  if (!existsSync(audioPcm(role))) {
    throw new Error(`the backend audio fixture did not dump ${audioPcm(role)}`)
  }
}

for (const mode of process.platform === 'darwin' ? ['cpu', 'metal'] : ['cpu']) {
  const paths = takeSiblingPaths(join(directory, `${mode}-take.mp4`), FILES)
  for (const role of FILES) {
    await encodeRole(mode, role, role, paths[role])
  }

  // 1. The take gate on the real files.
  const take = evaluateTake(probeTake(paths), expected)
  if (!take.pass) throw new Error(`${mode}: take gate failed: ${take.failures.join('; ')}`)
  console.log(`${mode}: take gate PASS (${FILES.length} files)`)

  // 2. Each file's samples carry its role's source, whatever its title says.
  const levels = Object.fromEntries(FILES.map((role) => [role, sourceLevels(paths[role])]))
  const sources = evaluateRoleAudioSources(levels, EXPECTED_LEVELS, { roles: FILES })
  if (!sources.pass) {
    throw new Error(`${mode}: audio source gate failed: ${sources.failures.join('; ')}`)
  }
  console.log(`${mode}: audio source gate PASS ${describeLevels(levels)}`)

  // 3. Every decoded frame matches the compositor reference per role.
  for (const role of FILES) {
    const decoded = spawnSync(
      ffmpeg,
      [
        '-v',
        'error',
        '-i',
        paths[role],
        '-map',
        '0:v:0',
        '-pix_fmt',
        'yuv420p',
        '-fps_mode',
        'passthrough',
        '-f',
        'rawvideo',
        'pipe:1'
      ],
      { maxBuffer: 64 * 1024 * 1024 }
    )
    if (decoded.status !== 0) {
      throw new Error(decoded.stderr?.toString() ?? String(decoded.error))
    }
    const pixels = assertSceneSwitchPixels(
      readFileSync(join(directory, `${mode}-${role}.yuv`)),
      decoded.stdout,
      { ...roleSize(role), label: paths[role] }
    )
    if (role === 'camera') assertEdgeToEdge(decoded.stdout, paths[role])
    // 4. Honest final-file analysis per role.
    const quality = await analyzeRecording(paths[role], {
      ffmpegPath: ffmpeg,
      ffprobePath: ffprobe,
      intendedFps: FPS,
      expectAudio: true,
      // The fixture holds static sources; the frame comparison above proves
      // the content identity, so freezes are not a defect here.
      gates: { requireMotion: false }
    })
    writeReports(quality)
    if (!quality.verdict.pass) {
      throw new Error(`${paths[role]}: ${quality.verdict.failures.join('; ')}`)
    }
    console.log(
      `${paths[role]}: PASS ${pixels.frames} frames, worst mean error ${pixels.worstMean.toFixed(2)}`
    )
  }

  // 5. A swapped title pairing must be rejected by name.
  const swapped = join(directory, `${mode}-swap.tmp`)
  renameSync(paths.screen, swapped)
  renameSync(paths.camera, paths.screen)
  renameSync(swapped, paths.camera)
  const swappedTake = evaluateTake(probeTake(paths), expected)
  if (
    swappedTake.pass ||
    !swappedTake.failures.some((line) => /screen file carries the camera audio track/.test(line))
  ) {
    throw new Error(
      `${mode}: swapped audio pairing was not rejected: ${swappedTake.failures.join('; ') || 'pass'}`
    )
  }
  // Restore the files for the evidence directory.
  renameSync(paths.screen, swapped)
  renameSync(paths.camera, paths.screen)
  renameSync(swapped, paths.camera)
  console.log(`${mode}: swapped title pairing rejected (${swappedTake.failures.length} failures)`)

  // 6. Swapped samples under the RIGHT titles: the take gate cannot see it,
  // the audio source gate must.
  const misrouted = {
    screen: join(directory, `${mode}-misrouted-screen.mp4`),
    camera: join(directory, `${mode}-misrouted-camera.mp4`)
  }
  await encodeRole(mode, 'screen', 'camera', misrouted.screen)
  await encodeRole(mode, 'camera', 'screen', misrouted.camera)
  const isoRoles = ['screen', 'camera']
  const misroutedTake = evaluateTake(probeTake(misrouted), {
    roles: isoRoles,
    video: canvas,
    cameraVideo
  })
  if (!misroutedTake.pass) {
    throw new Error(
      `${mode}: the misrouted fixture should pass the title gate: ${misroutedTake.failures.join('; ')}`
    )
  }
  const misroutedSources = evaluateRoleAudioSources(
    Object.fromEntries(isoRoles.map((role) => [role, sourceLevels(misrouted[role])])),
    EXPECTED_LEVELS,
    { roles: isoRoles }
  )
  if (
    misroutedSources.pass ||
    !misroutedSources.failures.some((line) =>
      /screen file carries the camera audio samples/.test(line)
    )
  ) {
    throw new Error(
      `${mode}: swapped samples were not rejected: ${misroutedSources.failures.join('; ') || 'pass'}`
    )
  }
  console.log(
    `${mode}: swapped samples rejected under the right titles (${misroutedSources.failures.length} failures)`
  )
}
console.log('separate-source-fixture: PASS')

function audioPcm(role) {
  return join(directory, `audio-${role}.f32le`)
}

/**
 * Plan 200 D2: the Camera file reaches every edge. A pillarbox or letterbox
 * paints black corners; the fixture camera is one colour per frame, so each
 * corner's luma must match the frame's centre.
 */
function assertEdgeToEdge(decoded, label) {
  const { width, height } = roleSize('camera')
  const frameBytes = width * height + 2 * Math.ceil(width / 2) * Math.ceil(height / 2)
  for (let offset = 0; offset + frameBytes <= decoded.length; offset += frameBytes) {
    const luma = (x, y) => decoded[offset + y * width + x]
    const centre = luma(width >> 1, height >> 1)
    for (const [x, y] of [
      [0, 0],
      [width - 1, 0],
      [0, height - 1],
      [width - 1, height - 1]
    ]) {
      if (Math.abs(luma(x, y) - centre) > 6) {
        throw new Error(
          `${label}: frame ${offset / frameBytes} corner ${x},${y} is ${luma(x, y)}, centre ${centre}: the Camera file is boxed`
        )
      }
    }
  }
}

/** Encodes `videoRole`'s frames with `audioRole`'s routed PCM, titled for `videoRole`. */
function encodeRole(mode, videoRole, audioRole, output) {
  return run(ffmpeg, [
    '-hide_banner',
    '-loglevel',
    'error',
    '-y',
    '-f',
    'rawvideo',
    '-pixel_format',
    'yuv420p',
    '-video_size',
    `${roleSize(videoRole).width}x${roleSize(videoRole).height}`,
    '-framerate',
    String(FPS),
    '-color_range',
    'tv',
    '-colorspace',
    'bt709',
    '-color_primaries',
    'bt709',
    '-color_trc',
    'bt709',
    '-i',
    join(directory, `${mode}-${videoRole}.yuv`),
    // The PCM the role's muxer read, in the muxer's input format.
    '-f',
    'f32le',
    '-ar',
    '48000',
    '-ac',
    '2',
    '-i',
    audioPcm(audioRole),
    '-map',
    '0:v',
    '-map',
    '1:a',
    ...FIXTURE_VIDEO_CODEC_ARGS,
    '-pix_fmt',
    'yuv420p',
    '-color_range',
    'tv',
    '-colorspace',
    'bt709',
    '-color_primaries',
    'bt709',
    '-color_trc',
    'bt709',
    '-c:a',
    'aac',
    // Both tags, exactly as source_iso.rs writes them: `title` for MKV
    // players, `handler_name` so the MP4 export keeps the role.
    '-metadata:s:a:0',
    `title=${ROLE_AUDIO_TITLES[roleOfFile(videoRole)]}`,
    '-metadata:s:a:0',
    `handler_name=${ROLE_AUDIO_TITLES[roleOfFile(videoRole)]}`,
    '-shortest',
    output
  ])
}

/** Tone levels of the microphone and system fixture sources in one file. */
function sourceLevels(filePath) {
  const decoded = spawnSync(
    ffmpeg,
    [
      '-v',
      'error',
      '-i',
      filePath,
      '-map',
      '0:a:0',
      '-ac',
      '2',
      '-ar',
      '48000',
      '-f',
      'f32le',
      'pipe:1'
    ],
    { maxBuffer: 64 * 1024 * 1024 }
  )
  if (decoded.status !== 0) {
    throw new Error(`audio decode failed for ${filePath}: ${decoded.stderr?.toString()}`)
  }
  // Copy into a fresh buffer: Float32Array needs a 4-byte aligned offset.
  const samples = new Float32Array(new Uint8Array(decoded.stdout).buffer)
  const window = samples.subarray(ANALYSIS_FRAMES.start * 2, ANALYSIS_FRAMES.end * 2)
  if (window.length < (ANALYSIS_FRAMES.end - ANALYSIS_FRAMES.start) * 2) {
    throw new Error(`${filePath}: decoded only ${samples.length / 2} audio frames`)
  }
  return {
    microphone: toneAmplitude(window, { frequency: MICROPHONE_HZ }),
    system: toneAmplitude(window, { frequency: SYSTEM_HZ })
  }
}

function describeLevels(levels) {
  return Object.entries(levels)
    .map(
      ([role, level]) =>
        `${role} mic ${level.microphone.toFixed(3)} / system ${level.system.toFixed(3)}`
    )
    .join(', ')
}

function probeTake(paths) {
  return Object.fromEntries(
    Object.entries(paths).map(([role, filePath]) => [role, summarizeRoleProbe(probeRaw(filePath))])
  )
}

function probeRaw(filePath) {
  const result = spawnSync(ffprobe, [
    '-v',
    'error',
    '-show_format',
    '-show_streams',
    '-of',
    'json',
    filePath
  ])
  if (result.status !== 0) {
    throw new Error(`ffprobe failed for ${filePath}: ${result.stderr?.toString()}`)
  }
  return JSON.parse(result.stdout.toString())
}

async function run(command, args, env = process.env) {
  const { result } = spawnProcessGroup(command, args, {
    cwd: root,
    env,
    stdio: 'inherit',
    timeoutMs: 600000
  })
  const { status, signal, error } = await result
  if (error) throw error
  if (status !== 0) throw new Error(`${command} exited ${status ?? signal}`)
}
