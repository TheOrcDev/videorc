// Trial (plan 283), never merged: reads FFmpeg's own timestamp report
// (`-debug_ts` through FFREPORT) of a 4K 60 recording, so each picture in the
// video has the time it was drawn, captured, read by FFmpeg and written.

/** One stamped line of the report as an event, or null. `wall` is epoch ms. */
export function eventOf(line, wall) {
  let found = /^\[vist#0:0\/.*?\] demuxer -> .*?type:video pkt_pts:(-?\d+)/.exec(line)
  if (found) return { kind: 'read', pts: Number(found[1]), wall }
  found = /^\[vost#0:0\/.*?\] muxer <- pts:(-?\d+).*?latency\((.*)\)/.exec(line)
  if (found) return { kind: 'written', pts: Number(found[1]), latency: found[2], wall }
  return null
}

/** Reads a growing file's whole lines, each with the time it was seen. */
export function lineStamper(onLine) {
  let rest = ''
  return (text, wall) => {
    const lines = (rest + text).split(/\r?\n/)
    rest = lines.pop()
    for (const line of lines) onLine(line, wall)
  }
}

const round = (value, digits = 3) =>
  value === null || value === undefined || !Number.isFinite(value)
    ? null
    : Number(value.toFixed(digits))

/** The shares of an average latency line: total, filter and encode, in ms. */
export function latencyOf(text) {
  const read = (name) => {
    const found = new RegExp(`${name}:? ?([\\d.]+)(ms|s|us)`).exec(text ?? '')
    return found ? Number(found[1]) * { s: 1000, ms: 1, us: 0.001 }[found[2]] : null
  }
  return {
    total: read('total'),
    filter: read('(?:^|[ ,])filter'),
    encode: read('(?:^|[ ,])encode')
  }
}

/**
 * One row for each picture in the video. `drawn` holds, for every frame, when
 * its picture was drawn (epoch ms) or null; `hostToWall` turns the capture's
 * microseconds into epoch ms; `zero` is when Record was pressed (epoch ms).
 * `times` holds each frame's own time in the file, in seconds (every 1/fps
 * without it: a branch may leave late pictures out).
 */
export function timeline({ drawn, times, events, fps, hostToWall, zero }) {
  const timeOf = (frame) => times?.[frame] ?? frame / fps
  const inputs = events.filter(({ kind }) => kind === 'read')
  const written = new Map(
    events
      .filter(({ kind }) => kind === 'written')
      .map((event) => [Math.round((event.pts * fps) / 1000), event])
  )
  const start = inputs[0]?.pts ?? 0
  const since = (wall) => (wall === null || wall === undefined ? null : round((wall - zero) / 1000))
  const rows = []
  drawn.forEach((at, frame) => {
    const last = rows.at(-1)
    if (last && last.at === at) {
      last.frames += 1
      return
    }
    const input = inputs
      .filter(({ pts }) => (pts - start) / 1e6 <= timeOf(frame) + 0.5 / fps)
      .at(-1)
    rows.push({
      at,
      videoAt: round(timeOf(frame)),
      frames: 1,
      drawn: since(at),
      captured: input ? since(hostToWall(input.pts)) : null,
      read: input ? since(input.wall) : null,
      written: since(written.get(Math.round(timeOf(frame) * fps))?.wall)
    })
  })
  const end = drawn.length ? timeOf(drawn.length - 1) + 1 / fps : 0
  const gaps = inputs.slice(1).map(({ pts }, at) => (pts - inputs[at].pts) / 1e6)
  const lastWritten = [...written.values()].at(-1)
  return {
    pictures: rows.map(({ at: _at, frames: _frames, ...row }, index) => ({
      ...row,
      shownFor: round((rows[index + 1]?.videoAt ?? end) - row.videoAt)
    })),
    video: { frames: drawn.length, seconds: round(end) },
    input: {
      frames: inputs.length,
      first: since(inputs[0] && hostToWall(inputs[0].pts)),
      last: since(inputs.at(-1) && hostToWall(inputs.at(-1).pts)),
      longestGap: gaps.length ? round(Math.max(...gaps)) : null,
      times: inputs.map(({ pts, wall }) => [since(hostToWall(pts)), since(wall)])
    },
    output: {
      frames: written.size,
      first: since([...written.values()][0]?.wall),
      last: since(lastWritten?.wall),
      latency: latencyOf(lastWritten?.latency)
    }
  }
}

/** Which graph FFmpeg was given, and what sets its pace. */
export function graphOf(command) {
  const graph = / -filter_complex (.*?) -map /.exec(command)?.[1] ?? ''
  const ownClock = ['fps=60', 'color=c=black:s=3840x2160', 'loop=loop=-1'].filter((part) =>
    graph.includes(part)
  )
  return {
    kind: graph.includes('[scene_canvas0]') ? 'scene' : 'plain',
    background: graph.includes('[scene_background]'),
    pace: ownClock.length > 0 ? `own clock (${ownClock.join(', ')})` : 'captured screen',
    graph
  }
}

/** Pictures written in each second since Record was pressed. */
export function writtenEachSecond(events, zero) {
  const seconds = []
  for (const { kind, wall } of events)
    if (kind === 'written') {
      const second = Math.max(0, Math.floor((wall - zero) / 1000))
      seconds[second] = (seconds[second] ?? 0) + 1
    }
  return Array.from(seconds, (count) => count ?? 0)
}

/** How many times the command encodes H.264, and whether it feeds Clips too. */
export const encodesOf = (command) =>
  (command.match(/-c:v(?::\d+)? h264_videotoolbox/g) ?? []).length
