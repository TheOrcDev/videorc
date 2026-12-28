// Packs a room background's parts into the files the app ships.
//
//   node scripts/pack-room.mjs <parts folder> <output folder> --look daylight [--crf 18] [--still-quality 96] [--check-only]
//
// The parts folder holds room.json, plate.png, loops/<name>/0001.png and
// lights/<name>.png. Every rule that can be measured is measured first (a
// film's still border, its first picture against the still, its end against its
// start), so a fault shows here and not on somebody's stream. FFmpeg with
// libx264 and libwebp is needed on this computer; the app only reads.

import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { parseArgs } from 'node:util'

import {
  filmArguments,
  filmPixels,
  inStillBorder,
  pictureDifference,
  roomManifest,
  roomProblems
} from './lib/room-pack.mjs'

const { values: options, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    crf: { type: 'string', default: '18' },
    look: { type: 'string', default: 'daylight' },
    'still-quality': { type: 'string', default: '96' },
    'check-only': { type: 'boolean', default: false }
  }
})
if (positionals.length !== 2) {
  console.error('Usage: node scripts/pack-room.mjs <parts folder> <output folder>')
  process.exit(2)
}
const [parts, output] = positionals.map((path) => resolve(path))
const ffmpeg = process.env.VIDEORC_PACK_FFMPEG_PATH ?? 'ffmpeg'
const quiet = ['-hide_banner', '-loglevel', 'error']

const room = JSON.parse(readFileSync(join(parts, 'room.json'), 'utf8'))
const problems = roomProblems(room)
if (problems.length) fail(problems)

const [width, height] = room.size
const picture = (loop, number) =>
  join(parts, 'loops', loop.name, `${String(number).padStart(4, '0')}.png`)

for (const loop of room.loops) {
  const folder = join(parts, 'loops', loop.name)
  const found = existsSync(folder)
    ? readdirSync(folder).filter((name) => /^\d{4}\.png$/.test(name)).length
    : 0
  if (found !== loop.frames || !existsSync(picture(loop, loop.frames))) {
    problems.push(`${loop.name}: ${found} pictures found, room.json says ${loop.frames}.`)
  }
}
if (problems.length) fail(problems)

for (const loop of room.loops) await checkFilm(loop)
if (problems.length) fail(problems)
if (options['check-only']) process.exit(0)

mkdirSync(output, { recursive: true })
const manifest = roomManifest(room, options.look)
run([
  '-y',
  '-i',
  join(parts, 'plate.png'),
  '-frames:v',
  '1',
  '-pix_fmt',
  'bgra',
  '-c:v',
  'libwebp',
  '-quality',
  options['still-quality'],
  '-compression_level',
  '6',
  join(output, manifest.still)
])
await Promise.all(
  room.loops.map((loop, index) =>
    runAsync(
      filmArguments({
        pictures: join(parts, 'loops', loop.name, '%04d.png'),
        output: join(output, manifest.loops[index].file),
        crf: Number(options.crf)
      })
    )
  )
)
for (const [index, light] of (room.lights ?? []).entries()) {
  packLight(join(parts, 'lights', `${light.name}.png`), join(output, manifest.lights[index].file))
}
const list = `room-${room.name}.json`
writeFileSync(join(output, list), `${JSON.stringify(manifest)}\n`)

let total = 0
for (const file of [
  manifest.still,
  ...manifest.loops.map(({ file }) => file),
  ...manifest.lights.map(({ file }) => file),
  list
]) {
  const { size } = statSync(join(output, file))
  total += size
  console.log(`${(size / 1e6).toFixed(2).padStart(7)} MB  ${file}`)
}
console.log(
  `${(total / 1e6).toFixed(2).padStart(7)} MB  together, ${Math.round(filmPixels(room.loops) / 1e6)} million film pixels`
)

/** The film's border stands still and is the still; its end meets its start. */
async function checkFilm(loop) {
  const { name, x, y, w, h, frames } = loop
  const still = read(
    join(parts, 'plate.png'),
    `scale=${width}:${height}:flags=area,crop=${w}:${h}:${x}:${y}`
  )
  const border = (px, py) => inStillBorder(loop, room.size, px, py)
  let first = null
  let before = null
  let moved = 0
  let largestStep = 0
  let borderStep = 0
  await eachPicture(join(parts, 'loops', name, '%04d.png'), w * h * 3, (now) => {
    if (!first) {
      first = now
      const all = pictureDifference(now, still, w)
      const edge = pictureDifference(now, still, w, border)
      console.log(
        `${name}: first picture against the still ${all.mean.toFixed(2)} on average, its border ${edge.mean.toFixed(2)} (at most ${edge.most})`
      )
      if (all.mean > 2) problems.push(`${name}: its first picture is not what the still shows.`)
      if (edge.mean > 1 || edge.most > 12)
        problems.push(`${name}: its border is not what the still shows.`)
    } else {
      const step = pictureDifference(now, before, w).mean
      moved += step
      largestStep = Math.max(largestStep, step)
      borderStep = Math.max(borderStep, pictureDifference(now, first, w, border).most)
    }
    before = now
  })
  const seam = pictureDifference(before, first, w).mean
  const usual = moved / (frames - 1)
  console.log(
    `${name}: from picture to picture ${usual.toFixed(3)} on average, at most ${largestStep.toFixed(3)}; from the last to the first ${seam.toFixed(3)}; border moves by ${borderStep}`
  )
  if (borderStep > 2) problems.push(`${name}: its border does not stand still.`)
  if (seam > Math.max(largestStep * 1.25, usual * 2, 0.05)) {
    problems.push(`${name}: jumps from its last picture to its first.`)
  }
}

/** A light picture is linear; it is kept in sRGB steps, as fine in the dark as
 *  the eye needs, and the app turns it back. */
function packLight(from, to) {
  const raw = capture([
    ...quiet,
    '-i',
    from,
    '-vf',
    'scale=960:540:flags=area,format=rgb48le',
    '-f',
    'rawvideo',
    '-'
  ])
  const bytes = Buffer.alloc(raw.length / 2)
  for (let at = 0; at < bytes.length; at += 1) {
    const light = raw.readUInt16LE(at * 2) / 65535
    const step = light <= 0.0031308 ? light * 12.92 : 1.055 * light ** (1 / 2.4) - 0.055
    bytes[at] = Math.round(step * 255)
  }
  run(
    [
      '-y',
      '-f',
      'rawvideo',
      '-pix_fmt',
      'rgb24',
      '-s',
      '960x540',
      '-i',
      '-',
      '-c:v',
      'libwebp',
      '-quality',
      '90',
      to
    ],
    bytes
  )
}

function read(file, filter) {
  return capture([...quiet, '-i', file, '-vf', `${filter},format=rgb24`, '-f', 'rawvideo', '-'])
}

function capture(args) {
  const done = spawnSync(ffmpeg, args, { maxBuffer: 1 << 28 })
  if (done.status !== 0) fail([`FFmpeg: ${done.stderr?.toString().trim() || done.error?.message}`])
  return done.stdout
}

function run(args, input) {
  const done = spawnSync(ffmpeg, [...quiet, ...args], { input, maxBuffer: 1 << 20 })
  if (done.status !== 0) fail([`FFmpeg: ${done.stderr?.toString().trim() || done.error?.message}`])
}

function runAsync(args) {
  return new Promise((done) => {
    const child = spawn(ffmpeg, args, { stdio: ['ignore', 'ignore', 'inherit'] })
    child.on('error', (error) => fail([`FFmpeg: ${error.message}`]))
    child.on('exit', (code) => (code === 0 ? done() : fail([`FFmpeg ended with ${code}.`])))
  })
}

/** Hands each picture of a numbered row on as RGB bytes, one after the other. */
async function eachPicture(pattern, size, use) {
  const child = spawn(
    ffmpeg,
    [...quiet, '-start_number', '1', '-i', pattern, '-vf', 'format=rgb24', '-f', 'rawvideo', '-'],
    { stdio: ['ignore', 'pipe', 'inherit'] }
  )
  let held = Buffer.alloc(size)
  let filled = 0
  for await (const chunk of child.stdout) {
    let at = 0
    while (at < chunk.length) {
      const taken = chunk.copy(held, filled, at)
      at += taken
      filled += taken
      if (filled === size) {
        use(held)
        held = Buffer.alloc(size)
        filled = 0
      }
    }
  }
  if (filled) fail(['A picture of the row has another size than room.json says.'])
}

function fail(reasons) {
  for (const reason of reasons) console.error(`FAIL: ${reason}`)
  process.exit(1)
}
