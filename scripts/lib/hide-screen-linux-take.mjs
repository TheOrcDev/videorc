// Reads and judges one take of the Linux Hide screen check from its folder:
// `take.json` (what the check did and saw), `window.log` (what the desktop told
// the test window) and the files the engine wrote. A new take and a saved one
// go through the same code, so a corrected rule can look at old takes again.

import { spawn } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { createInterface } from 'node:readline'

import {
  HIDE_CASES,
  JUDGED_REGION,
  clockOffsetMs,
  glassKnown,
  judgeOutput,
  momentHit,
  shownPictures,
  takeVerdict
} from './hide-screen-linux-gates.mjs'
import { frostFeaturesFromRawFrames } from './smart-scenes-gate.mjs'

const WIDTH = 320
const HEIGHT = 180

/** The pixels of a Preview sample, averaged down to the size that is judged. */
export function shrink({ width, height, rgbBase64 }) {
  const from = Buffer.from(rgbBase64, 'base64')
  const to = Buffer.alloc(WIDTH * HEIGHT * 3)
  for (let y = 0; y < HEIGHT; y += 1) {
    const y0 = Math.floor((y * height) / HEIGHT)
    const y1 = Math.max(y0 + 1, Math.floor(((y + 1) * height) / HEIGHT))
    for (let x = 0; x < WIDTH; x += 1) {
      const x0 = Math.floor((x * width) / WIDTH)
      const x1 = Math.max(x0 + 1, Math.floor(((x + 1) * width) / WIDTH))
      const sum = [0, 0, 0]
      for (let v = y0; v < y1; v += 1)
        for (let u = x0; u < x1; u += 1)
          for (let c = 0; c < 3; c += 1) sum[c] += from[(v * width + u) * 3 + c]
      const count = (y1 - y0) * (x1 - x0)
      for (let c = 0; c < 3; c += 1) to[(y * WIDTH + x) * 3 + c] = Math.round(sum[c] / count)
    }
  }
  return to
}

/** Features of the pictures in `frames`, the first one compared with `before`. */
export function featuresAfter(before, frames) {
  const size = { width: WIDTH, height: HEIGHT }
  if (!before) return frostFeaturesFromRawFrames(frames, size)
  return frostFeaturesFromRawFrames(Buffer.concat([before, frames]), size).slice(1)
}

/** Every picture of a file, read in pieces: a take is too long to hold at once. */
async function readPictures(file, { ffmpeg, ffprobe }) {
  const frameBytes = WIDTH * HEIGHT * 3
  const ptsMs = []
  const entries = 'frame=best_effort_timestamp_time'
  const probe = spawn(ffprobe, [
    ...['-v', 'error', '-select_streams', 'v:0', '-show_entries', entries],
    ...['-of', 'csv=p=0', file]
  ])
  const probed = new Promise((settle) => probe.once('close', settle))
  createInterface({ input: probe.stdout }).on('line', (line) => {
    if (line.trim()) ptsMs.push(Number(line.split(',')[0]) * 1000)
  })
  const crop = `crop=iw*${JUDGED_REGION}:ih*${JUDGED_REGION}:0:0,scale=${WIDTH}:${HEIGHT}:flags=area`
  const decode = spawn(ffmpeg, [
    ...[
      '-v',
      'error',
      '-threads',
      '2',
      '-i',
      file,
      '-map',
      '0:v:0',
      '-vf',
      crop,
      '-fps_mode',
      'passthrough'
    ],
    ...['-pix_fmt', 'rgb24', '-f', 'rawvideo', 'pipe:1']
  ])
  const decoded = new Promise((settle) => decode.once('close', settle))
  const features = []
  let before = null
  let rest = Buffer.alloc(0)
  for await (const chunk of decode.stdout) {
    rest = Buffer.concat([rest, chunk])
    const whole = Math.floor(rest.length / frameBytes) * frameBytes
    if (!whole) continue
    const frames = rest.subarray(0, whole)
    for (const feature of featuresAfter(before, frames))
      features.push({ ...feature, index: features.length })
    before = Buffer.from(frames.subarray(whole - frameBytes))
    rest = Buffer.from(rest.subarray(whole))
  }
  const statuses = await Promise.all([decoded, probed])
  if (statuses.some((status) => status !== 0) || ptsMs.length !== features.length)
    return { features: [], ptsMs: [] } // Nothing judged, which is red.
  return { features, ptsMs }
}

/**
 * @param {string} dir the take's folder
 * @param {{ffmpeg:string, ffprobe:string}} tools
 */
export async function judgeTake(dir, tools) {
  const take = JSON.parse(readFileSync(join(dir, 'take.json'), 'utf8'))
  const log = join(dir, 'window.log')
  const shown = existsSync(log) ? shownPictures(readFileSync(log, 'utf8')) : []
  const { quick, hiddenFromStart } = HIDE_CASES[take.case]
  const stalls = take.chip
    .filter((event) => event.kind === 'left' && event.waitedMs)
    .map((event) => ({ fromMs: event.atMs - event.waitedMs, toMs: event.atMs }))
  const judge = (seen) =>
    judgeOutput({ ...seen, spans: take.spans, quick, hiddenFromStart, shown, stalls })
  const nothing = (failure) => ({ ok: false, failures: [failure], judged: 0, hiddenPictures: 0 })
  const outputs = Object.fromEntries(
    await Promise.all(
      ['recording', 'stream', 'screenFile', 'clip'].map(async (output) => {
        const file = take.files[output] && join(dir, take.files[output])
        if (!file || !existsSync(file)) return [output, nothing('the file is missing')]
        const seen = await readPictures(file, tools)
        const offsetMs = clockOffsetMs(seen.features, seen.ptsMs, take.startAtMs, shown)
        if (offsetMs == null) return [output, nothing('no readable clock in it')]
        return [output, judge({ ...seen, offsetMs })]
      })
    )
  )
  // Takes from before the samples were saved have none; that is said, not passed.
  if (take.preview)
    outputs.preview = judge({
      features: take.preview.map((row, index) => ({ ...row.feature, index })),
      ptsMs: take.preview.map((row) => row.atMs),
      offsetMs: 0,
      sampled: true,
      provenElsewhere: new Set(outputs.recording.provenAtShow)
    })
  const moment = take.missed
    ? { hit: false, why: take.missed }
    : momentHit(take.case, {
        events: take.chip,
        spans: take.spans,
        untilMs: take.untilMs,
        processorPictures: take.processorPictures
      })
  const verdict = takeVerdict({
    moment,
    outputs,
    shedAtMs: take.shedAtMs,
    knowsGlass: glassKnown(shown, take.spans)
  })
  return { ...take, preview: undefined, moment, verdict, outputs }
}
