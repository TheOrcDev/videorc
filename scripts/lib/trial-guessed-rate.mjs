// The pure parts of trial-guessed-rate.mjs (W154, never merged).

/** What the app writes before the camera's name and the sound's path. */
const CAMERA = ['-f', 'avfoundation', '-pixel_format', 'nv12', '-framerate', '60', '-i', '0:none']

/** Puts a stand-in for the camera and the sound; everything else stays the app's. */
export function withStandIn(args, { camera, sound, take, ring }) {
  const at = args.findIndex((_, start) => CAMERA.every((arg, i) => args[start + i] === arg))
  if (at < 0) throw new Error(`no camera input in: ${args.join(' ')}`)
  const out = [...args.slice(0, at), ...camera, ...args.slice(at + CAMERA.length)]
  const soundAt = out.indexOf('SOUND')
  const from = out.lastIndexOf('f32le', soundAt) - 1
  if (soundAt < 0 || out[from] !== '-f' || out[soundAt - 1] !== '-i')
    throw new Error(`no sound input in: ${args.join(' ')}`)
  out.splice(from, soundAt - from + 1, ...sound)
  return out.map((arg) => arg.replace('TAKE', take).replace(/^RING/, ring))
}

/** `-filter_complex` with one more filter where main had its `fps=60`. */
export function withFilter(args, extra) {
  const at = args.indexOf('-filter_complex') + 1
  const graph = args[at]
  if (graph.split('[v];').length !== 2) throw new Error(`no [v] in: ${graph}`)
  return args.with(at, graph.replace('[v];', `,${extra}[v];`))
}

/** The arguments main has today: a clock in the graph, and `-r`. */
export function asOnMain(args) {
  const out = withFilter(args, 'fps=60')
  for (;;) {
    const at = out.findIndex((arg, i) => arg === '-fps_mode' && out[i + 1] === 'vfr')
    if (at < 0) return out
    out.splice(at, 2)
    // Before this output's pixel format, as the app writes it.
    out.splice(out.lastIndexOf('-pix_fmt', at), 0, '-r', '60')
  }
}

const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)] ?? null
const round = (value, digits = 2) => (Number.isFinite(value) ? Number(value.toFixed(digits)) : null)

/** The numbers of one video stream from ffprobe's packets, in file order. */
export function packetNumbers(packets) {
  const times = packets.map((packet) => Number(packet.pts_time))
  const dts = packets.map((packet) => Number(packet.dts_time ?? packet.pts_time))
  const gaps = times.slice(1).map((time, at) => (time - times[at]) * 1000)
  const keys = packets.filter(({ flags }) => flags?.includes('K')).map((p) => Number(p.pts_time))
  const keyGaps = keys.slice(1).map((time, at) => time - keys[at])
  const sizes = packets.map(({ size }) => Number(size))
  // The first second is the encoder finding its rate.
  const after = packets.filter((_, at) => times[at] >= times[0] + 1)
  const span = times.at(-1) - times[0] - 1
  return {
    pictures: packets.length,
    firstToLast: round(times.at(-1) - times[0], 3),
    gapMs: {
      least: round(Math.min(...gaps)),
      median: round(median(gaps)),
      most: round(Math.max(...gaps))
    },
    timesNotRising: gaps.filter((gap) => !(gap > 0)).length,
    dtsNotRising: dts.filter((time, at) => at > 0 && !(time > dts[at - 1])).length,
    keyframes: keys.length,
    mostBetweenKeyframes: round(Math.max(0, ...keyGaps), 3),
    medianBytes: median(sizes),
    leastBytes: Math.min(...sizes),
    megabitsPerSecond: round(
      (after.reduce((sum, p) => sum + Number(p.size), 0) * 8) / span / 1e6,
      1
    )
  }
}
