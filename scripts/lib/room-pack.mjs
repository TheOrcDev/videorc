// Packing a room background: a still picture of a room with a few small films
// laid over it, and lights that swell and fade (docs/live-backgrounds.md).
//
// This file is the rules, without files or processes; scripts/pack-room.mjs
// reads the pictures and runs FFmpeg.

export const ROOM_FPS = 30
/** The outer pixels of a film that never change and equal the still. */
export const ROOM_STILL_BORDER = 24
/** The app blends a film into the still over this many outer pixels. */
export const ROOM_BLEND = 16
export const ROOM_MAX_LOOPS = 6
export const ROOM_MAX_LIGHTS = 3
/** width x height x pictures of all films together. */
export const ROOM_MAX_FILM_PIXELS = 550_000_000
/** The widest picture every graphics chip we support takes. */
export const ROOM_MAX_STRIP_WIDTH = 4096

const NAME = /^[a-z][a-z0-9-]{0,31}$/

const isWhole = (value) => Number.isInteger(value) && value >= 0

/** Everything wrong with a room.json, as sentences; empty when it is fine. */
export function roomProblems(room) {
  const problems = []
  const say = (text) => problems.push(text)
  if (!NAME.test(room?.name ?? '')) say('name must be small letters, digits and dashes.')
  const [width, height] = Array.isArray(room?.size) ? room.size : []
  if (!isWhole(width) || !isWhole(height) || width < 16 || height < 16) {
    return [...problems, 'size must be [width, height].']
  }
  if (room.fps !== ROOM_FPS) say(`fps must be ${ROOM_FPS}.`)
  const loops = room.loops ?? []
  const lights = room.lights ?? []
  if (loops.length < 1 || loops.length > ROOM_MAX_LOOPS) {
    say(`A room has 1 to ${ROOM_MAX_LOOPS} films, this one ${loops.length}.`)
  }
  if (lights.length > ROOM_MAX_LIGHTS) {
    say(`A room has at most ${ROOM_MAX_LIGHTS} lights, this one ${lights.length}.`)
  }
  const names = [...loops, ...lights].map(({ name }) => name)
  for (const name of names) {
    if (!NAME.test(name ?? '')) say(`"${name}" must be small letters, digits and dashes.`)
  }
  if (new Set(names).size !== names.length) say('Two parts have the same name.')
  for (const { name, x, y, w, h, frames } of loops) {
    if (![x, y, w, h, frames].every(isWhole) || !w || !h) {
      say(`${name}: x, y, w, h and frames must be whole numbers.`)
      continue
    }
    if (x % 2 || y % 2) say(`${name}: x and y must be even.`)
    if (w % 2 || h % 2) say(`${name}: w and h must be even.`)
    if (x + w > width || y + h > height) say(`${name}: reaches outside the picture.`)
    if (frames < 2) say(`${name}: needs at least two pictures.`)
  }
  loops.forEach((a, index) => {
    for (const b of loops.slice(index + 1)) {
      if (a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h) {
        say(`${a.name} and ${b.name} overlap.`)
      }
    }
  })
  const pixels = filmPixels(loops)
  if (pixels > ROOM_MAX_FILM_PIXELS) {
    say(
      `The films have ${Math.round(pixels / 1e6)} million pixels together, at most ${ROOM_MAX_FILM_PIXELS / 1e6} are allowed.`
    )
  }
  const strip = loops.reduce((sum, { w }) => sum + (w || 0), 0)
  if (strip > ROOM_MAX_STRIP_WIDTH) {
    say(`The films are ${strip} pixels wide side by side, at most ${ROOM_MAX_STRIP_WIDTH} fit.`)
  }
  for (const { name, seconds, values } of lights) {
    if (!(seconds > 0)) say(`${name}: seconds must be above 0.`)
    if (!Array.isArray(values) || values.length < 2) {
      say(`${name}: needs at least two values.`)
    } else if (!values.every((value) => value >= 0 && value <= 1)) {
      say(`${name}: values must be between 0 and 1.`)
    } else if (seconds > 0 && fastestChange(values, seconds) > 0.6) {
      say(`${name}: changes too fast; dark to bright takes at least two seconds.`)
    }
  }
  return problems
}

export function filmPixels(loops) {
  return loops.reduce((sum, { w, h, frames }) => sum + w * h * frames || sum, 0)
}

/** The steepest step of a light's curve, per second, its end to its start too. */
export function fastestChange(values, seconds) {
  const step = seconds / values.length
  return Math.max(
    ...values.map((value, index) => Math.abs(values[(index + 1) % values.length] - value) / step)
  )
}

/** Whether a pixel of a film lies in the border that has to stay still. An
 *  edge on the picture's own edge needs none. */
export function inStillBorder({ x, y, w, h }, [width, height], px, py) {
  return (
    (x > 0 && px < ROOM_STILL_BORDER) ||
    (x + w < width && px >= w - ROOM_STILL_BORDER) ||
    (y > 0 && py < ROOM_STILL_BORDER) ||
    (y + h < height && py >= h - ROOM_STILL_BORDER)
  )
}

/** What one picture of a film shows against another: how far apart on average
 *  and at most (0 to 255), in the whole picture or where `where` says. */
export function pictureDifference(a, b, width, where = null) {
  let sum = 0
  let most = 0
  let count = 0
  for (let at = 0; at < a.length; at += 3) {
    const pixel = at / 3
    if (where && !where(pixel % width, Math.floor(pixel / width))) continue
    const apart = Math.max(
      Math.abs(a[at] - b[at]),
      Math.abs(a[at + 1] - b[at + 1]),
      Math.abs(a[at + 2] - b[at + 2])
    )
    sum += apart
    most = Math.max(most, apart)
    count += 1
  }
  return { mean: count ? sum / count : 0, most }
}

/** FFmpeg's arguments for one film: H.264 every FFmpeg we ship can read, in
 *  the colours the app's shader turns back (BT.709, video range). */
export function filmArguments({ pictures, output, crf }) {
  return [
    '-hide_banner',
    '-loglevel',
    'error',
    '-y',
    '-framerate',
    String(ROOM_FPS),
    '-start_number',
    '1',
    '-i',
    pictures,
    '-vf',
    'scale=out_color_matrix=bt709:out_range=tv,format=yuv420p',
    '-an',
    '-c:v',
    'libx264',
    '-preset',
    'veryslow',
    '-crf',
    String(crf),
    '-profile:v',
    'high',
    '-g',
    '300',
    '-colorspace',
    'bt709',
    '-color_primaries',
    'bt709',
    '-color_trc',
    'bt709',
    '-color_range',
    'tv',
    '-map_metadata',
    '-1',
    '-movflags',
    '+faststart',
    output
  ]
}

/** What the app reads: where each film and light lies, and their files. The
 * still is the background's poster, named as every live background's is. */
export function roomManifest(room, look) {
  return {
    version: 1,
    name: room.name,
    size: room.size,
    fps: ROOM_FPS,
    still: `live-${room.name}-${look}.webp`,
    loops: room.loops.map(({ name, x, y, w, h, frames }) => ({
      file: `room-${room.name}-${name}.mp4`,
      x,
      y,
      w,
      h,
      frames
    })),
    lights: (room.lights ?? []).map(({ name, seconds, values }) => ({
      file: `room-${room.name}-${name}.webp`,
      seconds,
      values
    }))
  }
}
