// Trial (W154), never merged. FFmpeg opens a Mac camera with a 32 byte probe
// and guesses 1,000,000 pictures a second. #3442 no longer hides that guess
// from the encoder at 4K 60. This feeds the real Mac encoder a made-up input
// with the same guess, through the arguments the app builds, and reads the
// files. No camera; the screen is opened once, only to read what FFmpeg says
// about it, and nothing of it is kept.
import { spawnSync } from 'node:child_process'
import { mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

import { asOnMain, packetNumbers, withFilter, withStandIn } from './lib/trial-guessed-rate.mjs'

const directory = process.env.VIDEORC_TRIAL_DIR
const app = JSON.parse(readFileSync(process.env.VIDEORC_TRIAL_ARGS, 'utf8'))
// Another folder only to try the script itself on Linux.
const bin = resolve(process.env.VIDEORC_TRIAL_BIN ?? 'vendor/ffmpeg/current/bin')
const [ffmpeg, ffprobe] = [join(bin, 'ffmpeg'), join(bin, 'ffprobe')]
const SECONDS = 8
const PICTURES = SECONDS * 30
rmSync(directory, { recursive: true, force: true })
mkdirSync(directory, { recursive: true })

function run(program, args, timeout = 60000) {
  const { status, signal, stdout, stderr, error } = spawnSync(program, args, {
    timeout,
    maxBuffer: 1 << 30,
    encoding: 'utf8'
  })
  return { status: status ?? signal ?? String(error), stdout: stdout ?? '', stderr: stderr ?? '' }
}
const lines = (text, pattern) =>
  [...new Set(text.split(/[\r\n]+/).filter((line) => pattern.test(line)))].map((l) => l.trim())
const STREAM = /Stream #\d+:\d+.*Video/
const ODD =
  /not enough frames|estimate rate|warning|error|invalid|unsupported|too (large|high)|deprecated|failed/i

const results = { ffmpeg: run(ffmpeg, ['-version']).stdout.split('\n')[0], takes: [] }
const say = (label, value) =>
  console.log(`  ${label} ${typeof value === 'string' ? value : JSON.stringify(value)}`)
console.log(results.ffmpeg)

// 1. What does FFmpeg guess for the screen, with the app's own input options?
const input = app.take.slice(app.take.indexOf('-fflags'), app.take.indexOf('-i'))
const devices = run(ffmpeg, [
  '-hide_banner',
  '-f',
  'avfoundation',
  '-list_devices',
  'true',
  '-i',
  ''
])
const screen = /\[(\d+)\] Capture screen \d+/.exec(devices.stderr)?.[1]
const look = run(
  ffmpeg,
  ['-hide_banner', ...input, '-i', `${screen}:none`, '-t', '1', '-f', 'null', '-'],
  30000
)
results.screen = {
  exit: look.status,
  lines: lines(look.stderr, new RegExp(`${STREAM.source}|not enough frames|estimate rate`))
}
console.log('\n== the screen, opened as the app opens it')
say('INPUT', input.join(' '))
for (const line of results.screen.lines) say('SAYS', line)

// 2. The stand-in: 1080x1920 nv12, 30 a second, each time a little off, as a
// camera's are, in microseconds. The noise gives the encoder real work.
const clip = join(directory, 'clip.nut')
const made = run(
  ffmpeg,
  [
    ...['-hide_banner', '-loglevel', 'error', '-f', 'lavfi', '-i'],
    `testsrc2=s=1080x1920:r=30:d=${SECONDS},noise=alls=14:allf=t,format=nv12,settb=1/1000000,setpts='N*33333+mod(N*7919\\,5000)'`,
    // Without this the file names 30 a second, and FFmpeg has nothing to guess.
    ...['-vf', 'setpts=PTS:strip_fps=1'],
    ...[
      '-fps_mode',
      'passthrough',
      '-enc_time_base',
      '1:1000000',
      '-c:v',
      'rawvideo',
      '-f',
      'nut',
      clip
    ]
  ],
  240000
)
if (made.status !== 0) throw new Error(`no stand-in: ${made.stderr.slice(-800)}`)
const read = (file, stream = 'v:0') =>
  JSON.parse(
    run(ffprobe, [
      ...['-v', 'error', '-select_streams', stream, '-of', 'json', '-show_entries'],
      `packet=pts_time,dts_time,size,flags:stream=codec_name,profile,level,r_frame_rate,avg_frame_rate,time_base,duration,width,height:format=duration`,
      file
    ]).stdout || '{}'
  )
const given = packetNumbers(read(clip).packets)
results.given = { pictures: given.pictures, firstToLast: given.firstToLast, gapMs: given.gapMs }
console.log('\n== the stand-in')
say('GIVES', results.given)

const describe = (file) => {
  const { packets = [], streams = [], format } = read(file)
  const [{ duration: _own, ...stream } = {}] = streams
  const decoded = run(ffmpeg, [
    '-v',
    'error',
    '-xerror',
    '-i',
    file,
    '-map',
    '0:v:0',
    '-f',
    'framemd5',
    '-'
  ])
  const pictures = decoded.stdout.split('\n').filter((line) => line && !line.startsWith('#'))
  const sps = run(ffmpeg, [
    ...['-hide_banner', '-i', file, '-map', '0:v:0', '-c', 'copy', '-frames:v', '1'],
    ...['-bsf:v', 'trace_headers', '-f', 'null', '-']
  ]).stderr
  const field = (name) => Number(new RegExp(`\\b${name}\\b.*= (\\d+)`).exec(sps)?.[1] ?? NaN)
  return {
    stream,
    fileSeconds: Number(format?.duration),
    ...(packets.length > 1 ? packetNumbers(packets) : { pictures: packets.length }),
    encodedTiming: Object.fromEntries(
      [
        'level_idc',
        'timing_info_present_flag',
        'num_units_in_tick',
        'time_scale',
        'fixed_frame_rate_flag'
      ].map((name) => [name, field(name)])
    ),
    decodes: {
      exit: decoded.status,
      pictures: pictures.length,
      different: new Set(pictures.map((l) => l.split(',')[5])).size,
      complaints: decoded.stderr.trim().slice(0, 300)
    }
  }
}

/** Whether the Mac's own player opens the file and reads every picture. */
const played = (file) => {
  const source = `
import AVFoundation
let asset = AVURLAsset(url: URL(fileURLWithPath: "${file}"))
let track = asset.tracks(withMediaType: .video)[0]
let reader = try! AVAssetReader(asset: asset)
let output = AVAssetReaderTrackOutput(track: track, outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange])
reader.add(output)
reader.startReading()
var count = 0
while let sample = output.copyNextSampleBuffer() { if CMSampleBufferGetImageBuffer(sample) != nil { count += 1 } }
print("playable \\(asset.isPlayable), \\(count) pictures, says \\(track.nominalFrameRate) a second, \\(CMTimeGetSeconds(asset.duration)) s, ended \\(reader.status == .completed ? "well" : String(describing: reader.error))")
`
  const { status, stdout, stderr } = run('swift', ['-e', source], 120000)
  return status === 0 ? stdout.trim() : `failed (${status}): ${stderr.trim().slice(-300)}`
}

const GUESS = /1000k tbr/
function take(name, args) {
  console.log(`\n== ${name}`)
  const base = join(directory, name)
  const ring = join(directory, `${name}-ring`)
  mkdirSync(ring)
  const full = withStandIn(args, {
    camera: ['-re', '-f', 'nut', '-i', clip],
    sound: [
      '-re',
      '-f',
      'lavfi',
      '-i',
      `sine=r=48000:d=${SECONDS + 2},aformat=channel_layouts=stereo`
    ],
    take: base,
    ring
  })
  // Only to read what it says about its streams.
  const loud = full.with(full.indexOf('-loglevel') + 1, 'info')
  const begin = Date.now()
  const recorded = run(ffmpeg, loud, 90000)
  const said = lines(recorded.stderr, STREAM)
  const result = {
    name,
    exit: recorded.status,
    tookSeconds: (Date.now() - begin) / 1000,
    says: said,
    guessed: said.some((line) => line.startsWith('Stream #0:0') && GUESS.test(line)),
    odd: lines(recorded.stderr, ODD).slice(0, 12),
    args: full
  }
  say('EXIT', `${result.exit} after ${result.tookSeconds} s`)
  for (const line of said) say('SAYS', line)
  for (const line of result.odd) say('ODD', line)
  try {
    result.recorded = describe(`${base}.mkv`)
    say('RECORDED', result.recorded)
    const [top, bottom] = result.recorded.stream.r_frame_rate.split('/').map(Number)
    const chosen = top % bottom === 0 ? 'exportWholeRate' : 'exportOtherRate'
    const exported = run(
      ffmpeg,
      app[chosen].map((arg) => arg.replace('TAKE', base))
    )
    say('EXPORT', `${chosen}, exit ${exported.status} ${exported.stderr.trim().slice(0, 300)}`)
    result.export = {
      chosen,
      exit: exported.status,
      complaints: exported.stderr.trim().slice(0, 600)
    }
    result.exported = {
      ...describe(`${base}.mp4`),
      sound: Number(read(`${base}.mp4`, 'a:0').packets?.at(-1)?.pts_time)
    }
    say('EXPORTED', result.exported)
    result.plays = played(`${base}.mp4`)
    say('PLAYS', result.plays)
    const parts = readdirSync(ring)
      .filter((file) => file.endsWith('.ts'))
      .sort()
    if (parts.length > 0) {
      const packets = parts.flatMap((file) => read(join(ring, file)).packets ?? [])
      result.clips = { parts: parts.length, ...packetNumbers(packets) }
      say('CLIPS', result.clips)
    }
  } catch (error) {
    result.failed = String(error?.stack ?? error)
    say('FAILED', result.failed)
  }
  results.takes.push(result)
  writeFileSync(join(directory, 'results.json'), JSON.stringify(results, null, 2))
  for (const file of [`${base}.mkv`, `${base}.mp4`]) rmSync(file, { force: true })
  rmSync(ring, { recursive: true, force: true })
}

say('CLIP', `${statSync(clip).size} bytes`)
take('guessed', app.take)
take('guessed-with-clips', app.takeWithClips)
// The same pictures and arguments, but the encoder is told a true 30.
take('told-30', withFilter(app.take, 'fps=30'))
take('main', asOnMain(app.take))
rmSync(clip, { force: true })

const [guessed, clips, told] = results.takes
const problems = []
for (const one of [guessed, clips]) {
  if (!one.guessed) problems.push(`${one.name}: FFmpeg did not guess 1000k, so it proves nothing`)
  if (one.exit !== 0 || one.failed) problems.push(`${one.name}: it failed`)
  for (const [kind, file] of [
    ['recorded', one.recorded],
    ['exported', one.exported]
  ]) {
    if (!file) continue
    const wrong = []
    if (Math.abs(file.pictures - PICTURES) > PICTURES * 0.03)
      wrong.push(`${file.pictures} pictures of ${PICTURES}`)
    if (Math.abs(file.firstToLast - given.firstToLast) > 0.1)
      wrong.push(`${file.firstToLast} s of ${given.firstToLast}`)
    if (file.timesNotRising || file.dtsNotRising) wrong.push('times that do not rise')
    if (file.mostBetweenKeyframes > 2.1)
      wrong.push(`${file.mostBetweenKeyframes} s between keyframes`)
    if (file.stream?.level !== 52) wrong.push(`level ${file.stream?.level}`)
    if (file.decodes.exit !== 0 || file.decodes.pictures !== file.pictures)
      wrong.push('it does not decode whole')
    const share = file.megabitsPerSecond / told.recorded?.megabitsPerSecond
    if (!(share > 0.7 && share < 1.4))
      wrong.push(`${file.megabitsPerSecond} Mbit/s, told 30: ${told.recorded?.megabitsPerSecond}`)
    for (const text of wrong) problems.push(`${one.name}, ${kind}: ${text}`)
  }
}
results.problems = problems
writeFileSync(join(directory, 'results.json'), JSON.stringify(results, null, 2))
console.log(
  `\n== verdict\n  ${problems.length === 0 ? 'no harm found' : problems.map((p) => `PROBLEM ${p}`).join('\n  ')}`
)
if (problems.length > 0) process.exitCode = 1
