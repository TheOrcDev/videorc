// Pure helpers of `pnpm smoke:multi-camera` (plan 279): which numbered
// fixture camera a frame shows, and its frame counter.

/** `NUMBERED_FIXTURE_COLOURS` in `camera_fixture.rs`; the test keeps them equal. */
export const FIXTURE_COLOURS = Object.freeze([
  [200, 32, 32],
  [32, 160, 48],
  [40, 64, 208],
  [216, 184, 32]
])
const CODE_CELLS = 20
const NUMBER_CELLS = 4
const COUNTER_RANGE = 2 ** 16
/** Bytes per frame of `frameReaderFilter`'s output: two rows of RGB cells. */
export const FRAME_SAMPLE_BYTES = CODE_CELLS * 2 * 3

/** `camera:avfoundation-native:` + hex(`videorc-fixture-camera-N`). */
export function numberedFixtureCameraId(number) {
  return `camera:avfoundation-native:${Buffer.from(`videorc-fixture-camera-${number}`).toString('hex')}`
}

/**
 * Two rows of 20 pixels per frame, RGB: the plain colour above the centre,
 * then the code strip's cells. For a frame the camera fills.
 */
export function frameReaderFilter() {
  return (
    '[0:v]split[a][b];' +
    `[a]crop=iw/2:ih/4:iw/4:ih/8,scale=${CODE_CELLS}:1:flags=area,setsar=1[c];` +
    `[b]crop=iw/2:ih/40:iw/4:ih*0.6125,scale=${CODE_CELLS}:1:flags=area,setsar=1[s];` +
    '[c][s]vstack,format=rgb24[out]'
  )
}

/** What a frame shows: a fixture camera's number, or null for anything else. */
export function cameraInColour([red, green, blue], tolerance = 40) {
  const index = FIXTURE_COLOURS.findIndex(
    (colour) =>
      Math.abs(colour[0] - red) <= tolerance &&
      Math.abs(colour[1] - green) <= tolerance &&
      Math.abs(colour[2] - blue) <= tolerance
  )
  return index < 0 ? null : index + 1
}

/** The size `scenePointFilter` reads a frame at, RGB. */
export const SCENE_SAMPLE = Object.freeze({ width: 64, height: 36 })
const SCENE_SAMPLE_BYTES = SCENE_SAMPLE.width * SCENE_SAMPLE.height * 3

/** The whole frame, small, for scenes with more than one camera. */
export function scenePointFilter() {
  return `[0:v]scale=${SCENE_SAMPLE.width}:${SCENE_SAMPLE.height}:flags=area,format=rgb24[out]`
}

/**
 * Which layout each frame of `scenePointFilter`'s bytes shows, as runs. A
 * layout is `{ name, points: [[x, y, camera], …] }`, points as fractions of
 * the frame; a frame that is none of them is `null`.
 */
export function layoutRuns(bytes, layouts) {
  if (bytes.length % SCENE_SAMPLE_BYTES !== 0) {
    throw new Error(`${bytes.length} bytes is not a whole number of scene samples.`)
  }
  const cameraAt = (frame, [x, y]) => {
    const column = Math.floor(x * SCENE_SAMPLE.width)
    const row = Math.floor(y * SCENE_SAMPLE.height)
    const at = frame + (row * SCENE_SAMPLE.width + column) * 3
    return cameraInColour([bytes[at], bytes[at + 1], bytes[at + 2]])
  }
  const runs = []
  for (let frame = 0; frame < bytes.length; frame += SCENE_SAMPLE_BYTES) {
    const name =
      layouts.find(({ points }) => points.every((point) => cameraAt(frame, point) === point[2]))
        ?.name ?? null
    if (runs.at(-1)?.name === name) runs.at(-1).frames += 1
    else runs.push({ name, start: frame / SCENE_SAMPLE_BYTES, frames: 1 })
  }
  return runs
}

/** Each layout in order, one straight after the other. */
export function assessLayoutRuns(runs, order) {
  const shown = [...runs]
  // Before the first camera frame a file may open on black.
  while (shown[0]?.name === null) shown.shift()
  const names = shown.map((run) => run.name)
  return JSON.stringify(names) === JSON.stringify(order)
    ? []
    : [`it shows ${JSON.stringify(shown)}, expected ${JSON.stringify(order)}`]
}

/** Bytes per frame of `flashReaderFilter`'s output: two RGB pixels. */
const FLASH_SAMPLE_BYTES = 6

/**
 * Two pixels per frame at a steady rate from time 0: the camera's plain
 * colour, and the box that lights up at each clap (plan 279 M8,
 * `clap_into` in `camera_fixture.rs`).
 */
export function flashReaderFilter(fps) {
  return (
    `[0:v]fps=${fps}:start_time=0,split[a][b];` +
    '[a]crop=iw/8:ih/8:iw*0.4375:ih/4,scale=1:1:flags=area,setsar=1[c];' +
    '[b]crop=iw/25:ih/50:iw*0.48:ih*0.045,scale=1:1:flags=area,setsar=1[f];' +
    '[c][f]vstack,format=rgb24[out]'
  )
}

/** Every clap `flashReaderFilter`'s bytes show: `{ camera, seconds }`. */
export function readFlashes(bytes, fps) {
  if (bytes.length % FLASH_SAMPLE_BYTES !== 0) {
    throw new Error(`${bytes.length} bytes is not a whole number of flash samples.`)
  }
  const flashes = []
  let wasLit = true
  for (let at = 0; at < bytes.length; at += FLASH_SAMPLE_BYTES) {
    const camera = cameraInColour([bytes[at], bytes[at + 1], bytes[at + 2]])
    // No fixture's plain colour has all three channels high.
    const lit = Math.min(bytes[at + 3], bytes[at + 4], bytes[at + 5]) > 130
    if (lit && !wasLit) flashes.push({ camera, seconds: at / FLASH_SAMPLE_BYTES / fps })
    wasLit = lit
  }
  return flashes
}

/** When each click in one channel of float samples begins, in seconds. */
export function readClicks(samples, sampleRate) {
  const clicks = []
  for (let index = 0; index < samples.length; index += 1) {
    const seconds = index / sampleRate
    if (Math.abs(samples[index]) >= 0.1 && !(seconds - clicks.at(-1) < 0.5)) clicks.push(seconds)
  }
  return clicks
}

/**
 * How late each camera shows the claps after their click, in ms, one entry per
 * clap. Each flash belongs to the last click before it, or to one that comes
 * up to a tenth of a second after it.
 */
export function flashLags(flashes, clicks, cameraIds) {
  const lags = Object.fromEntries(cameraIds.map((camera) => [camera, []]))
  for (const { camera, seconds } of flashes) {
    const click = clicks.findLast((at) => at <= seconds + 0.1)
    if (click !== undefined && seconds - click < 0.9) {
      lags[camera]?.push(Math.round((seconds - click) * 1000))
    }
  }
  return lags
}

/** Every clap within one frame of its click, on every camera. */
export function assessFlashLags(lags, { fps, least = 2 }) {
  // Opus and AAC move an edge by a few samples.
  const frameMs = 1000 / fps + 3
  return Object.entries(lags).flatMap(([camera, ms]) => {
    if (ms.length < least) return [`camera ${camera} shows ${ms.length} claps, expected ${least}`]
    const off = ms.filter((lag) => Math.abs(lag) > frameMs)
    return off.length === 0
      ? []
      : [`camera ${camera} shows claps ${off.join(', ')} ms after their click, more than a frame`]
  })
}

/** Every frame of `frameReaderFilter`'s bytes: `{ camera, counter }`. */
export function readFrames(bytes) {
  if (bytes.length % FRAME_SAMPLE_BYTES !== 0) {
    throw new Error(`${bytes.length} bytes is not a whole number of frame samples.`)
  }
  const frames = []
  for (let at = 0; at < bytes.length; at += FRAME_SAMPLE_BYTES) {
    const middle = at + (CODE_CELLS / 2) * 3
    const camera = cameraInColour([bytes[middle], bytes[middle + 1], bytes[middle + 2]])
    const cells = Array.from({ length: CODE_CELLS }, (_, cell) => {
      const pixel = at + (CODE_CELLS + cell) * 3
      return bytes[pixel] + bytes[pixel + 1] + bytes[pixel + 2] > 384
    })
    const named = cells.slice(0, NUMBER_CELLS).indexOf(true) + 1
    frames.push({
      camera,
      // The strip names the camera too: a counter from another one is noise.
      counter:
        camera !== null && named === camera
          ? cells.slice(NUMBER_CELLS).reduce((count, bit) => count * 2 + Number(bit), 0)
          : null
    })
  }
  return frames
}

/** The close-up the cut step uses: the middle of the picture, at 160%. */
export const CLOSE_UP = Object.freeze({ zoomPct: 160, offsetX: 0, offsetY: 0 })
/** What `readFramings` calls a camera in that close-up. */
export const CLOSE = 'close'

/**
 * `frameReaderFilter` with a third row: the code strip where `CLOSE_UP` puts
 * it. The two places never overlap, so a frame shows which framing it is.
 */
export function framingReaderFilter() {
  return (
    '[0:v]split=3[a][b][c];' +
    `[a]crop=iw/2:ih/4:iw/4:ih/8,scale=${CODE_CELLS}:1:flags=area,setsar=1[p];` +
    `[b]crop=iw/2:ih/40:iw/4:ih*0.6125,scale=${CODE_CELLS}:1:flags=area,setsar=1[w];` +
    `[c]crop=iw*0.8:ih/25:iw*0.1:ih*0.68,scale=${CODE_CELLS}:1:flags=area,setsar=1[z];` +
    '[p][w][z]vstack=inputs=3,format=rgb24[out]'
  )
}

/**
 * Every frame of `framingReaderFilter`'s bytes, as `readFrames` has them, with
 * `CLOSE` as the camera of a frame in the close-up.
 */
export function readFramings(bytes) {
  const row = CODE_CELLS * 3
  if (bytes.length % (row * 3) !== 0) {
    throw new Error(`${bytes.length} bytes is not a whole number of framing samples.`)
  }
  const frames = []
  for (let at = 0; at < bytes.length; at += row * 3) {
    const rows = [0, 1, 2].map((index) => bytes.subarray(at + index * row, at + (index + 1) * row))
    const [whole] = readFrames(Buffer.concat([rows[0], rows[1]]))
    const [close] = readFrames(Buffer.concat([rows[0], rows[2]]))
    if (whole.counter !== null) frames.push(whole)
    else if (close.counter !== null) frames.push({ camera: CLOSE, counter: close.counter })
    else frames.push({ camera: null, counter: null })
  }
  return frames
}

/**
 * A camera that was never opened again: between two cuts it moved as many of
 * its own frames as the file did.
 */
export function assessOneCapture(cuts, slack = 3) {
  return cuts.slice(1).flatMap((cut, index) => {
    const before = cuts[index]
    const moved = counterDistance(before.counter, cut.counter)
    const passed = cut.frame - before.frame
    return Math.abs(moved - passed) <= slack
      ? []
      : [`the camera moved ${moved} frames over ${passed} frames of the file: it was opened again`]
  })
}

/** Runs of equal cameras: `{ camera, start, frames }`. */
export function cameraRuns(frames) {
  const runs = []
  for (const [index, { camera }] of frames.entries()) {
    const last = runs.at(-1)
    if (last?.camera === camera) last.frames += 1
    else runs.push({ camera, start: index, frames: 1 })
  }
  return runs
}

/**
 * One camera's own file (plan 279 M7): that camera from its first frame to its
 * last, whatever was on air, and never still for a second.
 */
export function assessCameraFile(frames, { camera, fps }) {
  const runs = cameraRuns(frames)
  // Before the camera's first frame a file may open on black.
  if (runs[0]?.camera === null) runs.shift()
  const shown = runs.map((run) => run.camera)
  if (JSON.stringify(shown) !== JSON.stringify([camera])) {
    return [`it shows ${JSON.stringify(shown)}, expected only camera ${camera}`]
  }
  const counters = frames.map((frame) => frame.counter).filter((counter) => counter !== null)
  if (counters.length < frames.length / 2) return ['its frame counter is not readable']
  let still = 0
  let longest = 0
  for (const [index, counter] of counters.entries()) {
    still = counter === counters[index - 1] ? still + 1 : 0
    longest = Math.max(longest, still)
  }
  return longest >= fps ? [`it stands still for ${longest} frames`] : []
}

/**
 * How far a camera's own file is from Combined at the same moments: the middle
 * difference of the camera's frame counter where both show it, in its frames.
 * Both lists hold one frame per tick from the files' start. `null`: never both.
 */
export function pictureOffset(combined, file, { camera }) {
  const offsets = combined.flatMap((shown, tick) => {
    const own = file[tick]
    if (shown.camera !== camera || shown.counter === null || (own?.counter ?? null) === null) {
      return []
    }
    const ahead = counterDistance(shown.counter, own.counter)
    return [ahead > COUNTER_RANGE / 2 ? ahead - COUNTER_RANGE : ahead]
  })
  return offsets.toSorted((one, other) => one - other)[Math.floor(offsets.length / 2)] ?? null
}

/** Frames a camera's own counter moved between two of its frames. */
export function counterDistance(before, after) {
  return (after - before + COUNTER_RANGE) % COUNTER_RANGE
}

/**
 * The pool step's recording: camera `onAir`, a scene without a camera, the
 * camera again. Returns what is wrong, and the camera's gap in its own frames.
 */
export function assessPoolRecording(frames, { onAir, fps, awaySeconds }) {
  const failures = []
  for (const { camera, start, frames: length } of cameraRuns(frames)) {
    if (camera !== null && camera !== onAir) {
      failures.push(`camera ${camera} is on the recording for ${length} frames from frame ${start}`)
    }
  }
  const runs = cameraRuns(frames).filter((run) => run.camera === onAir)
  const [first, back] = [runs.at(0), runs.at(-1)]
  if (runs.length < 2) {
    failures.push(`camera ${onAir} is on the recording ${runs.length} times, not before and after`)
    return { failures, gapFrames: null }
  }
  const before = lastCounter(frames, first)
  const after = firstCounter(frames, back)
  if (before === null || after === null) {
    failures.push('the frame counter is not readable at the switch')
    return { failures, gapFrames: null }
  }
  // A restarted camera counts from 0 again: the distance would be far from
  // the time away.
  const gapFrames = counterDistance(before, after)
  const expected = awaySeconds * fps
  if (Math.abs(gapFrames - expected) > fps) {
    failures.push(
      `camera ${onAir} moved ${gapFrames} of its own frames while ${awaySeconds.toFixed(1)} s off air, expected about ${Math.round(expected)}: it restarted or stalled`
    )
  }
  return { failures, gapFrames }
}

/**
 * One output of the cut step: the cameras in `order`, each change clean (the
 * next camera straight after the one before, never black), and as far apart
 * as the cuts were. Returns the first frame of each camera after a cut.
 */
export function assessCutOutput(frames, { order, cutSeconds, fps }) {
  const failures = []
  const runs = cameraRuns(frames)
  // Before the first camera frame a file may open on black.
  while (runs[0]?.camera === null) runs.shift()
  while (runs.at(-1)?.camera === null) runs.pop()
  const shown = runs.map((run) => run.camera)
  if (JSON.stringify(shown) !== JSON.stringify(order)) {
    failures.push(`it shows ${JSON.stringify(shown)}, expected ${JSON.stringify(order)}`)
    return { failures, cuts: [] }
  }
  const cuts = runs.slice(1).map((run) => ({
    frame: run.start,
    camera: run.camera,
    counter: firstCounter(frames, run)
  }))
  for (let index = 1; index < cuts.length; index += 1) {
    const between = cuts[index].frame - cuts[index - 1].frame
    const expected = (cutSeconds[index] - cutSeconds[index - 1]) * fps
    // One frame for the tick a cut waits for, one for the answer's way back.
    if (Math.abs(between - expected) > 2) {
      failures.push(
        `cuts ${index} and ${index + 1} are ${between} frames apart, expected ${expected.toFixed(1)}`
      )
    }
  }
  return { failures, cuts }
}

/**
 * Two outputs of one session cut on the same composed frame: the first frame
 * of each camera is the same one of that camera's own frames.
 */
export function assessSameFrameCuts(one, other) {
  return one.flatMap((cut, index) => {
    const match = other[index]
    if (match && match.camera === cut.camera && match.counter === cut.counter) return []
    return [
      `cut ${index + 1} starts on frame ${cut.counter} of camera ${cut.camera} in one output and ${match?.counter} of camera ${match?.camera} in the other`
    ]
  })
}

export function firstCounter(frames, run) {
  return (
    frames.slice(run.start, run.start + run.frames).find((frame) => frame.counter !== null)
      ?.counter ?? null
  )
}

export function lastCounter(frames, run) {
  return (
    frames.slice(run.start, run.start + run.frames).findLast((frame) => frame.counter !== null)
      ?.counter ?? null
  )
}

/**
 * `cameras.status` and its events: every camera reached running, never left it
 * after that, and delivers its rate within `tolerance`.
 */
export function assessReadyCameras(statuses, { cameraIds, fps, tolerance = 0.1 }) {
  const failures = []
  for (const cameraId of cameraIds) {
    const seen = statuses
      .map((status) => status.cameras.find((camera) => camera.cameraId === cameraId))
      .filter(Boolean)
    const first = seen.findIndex((camera) => camera.state === 'running')
    if (first < 0) {
      failures.push(`${cameraId} never ran: ${JSON.stringify(seen.at(-1) ?? null)}`)
      continue
    }
    const left = seen.slice(first).find((camera) => camera.state !== 'running')
    if (left) failures.push(`${cameraId} left running: ${JSON.stringify(left)}`)
    const rate = seen.at(-1).mode?.fps
    if (!(Math.abs(rate - fps) <= Math.max(1, fps * tolerance))) {
      failures.push(`${cameraId} runs at ${rate} fps, expected ${fps}`)
    }
  }
  return failures
}
