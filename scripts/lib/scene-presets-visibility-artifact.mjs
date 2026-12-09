// Every decoded frame is required: sampling a few frames cannot rule out a
// startup/rebuild camera flash. YMAX also catches a bright pixel within a frame.
export const VISIBILITY_BACKGROUND_MAX_LUMA = 32

// The camera the visible control selects: the fixture camera, never a real
// one (incident 2026-12-09; VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1 opts in).
export const SCENE_VISIBILITY_FIXTURE =
  'selected fixture camera (or a real one only with VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1); camera-only; no background asset'

/**
 * The darkest full-range BT.601 luma among the fixture camera's colours
 * (`scripts/fixtures/camera-background/fixture.json`, room and figure; the
 * hair is a few small spans): whether its frames can pass the visible
 * control's foreground gate at all.
 */
export function fixtureCameraMinLuma(spec) {
  const luma = ([r, g, b]) => Math.round(0.299 * r + 0.587 * g + 0.114 * b)
  return Math.min(
    ...[spec.room.magenta, spec.room.cyan, spec.person.skin, spec.person.shirt].map(luma)
  )
}

export function parseVisibilityFrames(output) {
  const frames = []
  let current = null
  for (const line of output.split(/\r?\n/)) {
    const header = line.match(/^frame:(\d+)\s+pts:\S+\s+pts_time:([\d.e+-]+)$/)
    if (header) {
      current = { index: Number(header[1]), time: Number(header[2]), maxLuma: null }
      frames.push(current)
    }
    const value = line.match(/^lavfi\.signalstats\.YMAX=(\d+)$/)
    if (value && current) current.maxLuma = Number(value[1])
  }
  return frames
}

export function evaluateVisibilityArtifacts({
  visibleFrames,
  hiddenFrames,
  visibleCount,
  hiddenCount
}) {
  const failures = []
  for (const [role, frames, count] of [
    ['visible control', visibleFrames, visibleCount],
    ['hidden camera', hiddenFrames, hiddenCount]
  ]) {
    if (
      !Number.isSafeInteger(count) ||
      count < 1 ||
      frames.length !== count ||
      frames.some(
        (frame, index) =>
          frame.index !== index ||
          !Number.isFinite(frame.time) ||
          frame.time < 0 ||
          !Number.isInteger(frame.maxLuma) ||
          frame.maxLuma < 0 ||
          frame.maxLuma > 255
      )
    ) {
      failures.push(`${role}: incomplete decoded-frame evidence`)
    }
  }
  if (!visibleFrames.some((frame) => frame.maxLuma > VISIBILITY_BACKGROUND_MAX_LUMA)) {
    failures.push(
      'visible control: camera pixels absent or too dark; visibility acceptance blocked'
    )
  }
  if (hiddenFrames.some((frame) => frame.maxLuma > VISIBILITY_BACKGROUND_MAX_LUMA)) {
    failures.push('hidden camera: foreground pixels in a decoded frame')
  }
  return {
    pass: failures.length === 0,
    failures,
    visibleFrames: visibleFrames.length,
    hiddenFrames: hiddenFrames.length
  }
}
