// The pure parts of `smoke:blind-spots-capture`: each pass's verdict.
//
// The outline lies exactly under the camera, so the finished picture would
// hide a leak: the camera is drawn over it. The separate Screen file is the
// same capture without the camera, and that is where a leak is looked for.

import {
  MAX_CLEAN_RATIO,
  MIN_MOVING_FRAMES,
  MIN_SEEN_RATIO,
  coverFailures,
  pictureAt
} from './notes-capture.mjs'

/** `WindowRole::BlindSpots.smoke_marker()`. */
export const BLIND_SPOTS_MARKER = [0xe0, 0x20, 0xc0]
/** The passes, in order; the script's own header says what each one is. */
export const WAYS = ['control', 'on', 'during', 'look10', 'look3', 'grab', 'refused']
/** What a wrong blur of the block's edge can add to the finished picture. */
export const MAX_UNCOVERED_SHARE = 0.05
/** How far the block's measured size may be from the one the app named. */
export const MAX_SIZE_ERROR = 0.08

/**
 * The passes a run makes: all, or the ones named, always after the control: a
 * clean file proves nothing before the check has seen a leak.
 */
export function waysOf(only) {
  const named = (only ?? '')
    .split(',')
    .map((way) => way.trim())
    .filter(Boolean)
  const unknown = named.filter((way) => !WAYS.includes(way))
  if (unknown.length > 0) throw new Error(`no such pass: ${unknown.join(', ')}`)
  return named.length === 0 ? WAYS : WAYS.filter((way) => way === 'control' || named.includes(way))
}

/**
 * The files one clip can leave: the take, its export and its separate files.
 * Named one by one, never by a pattern: they can sit beside other recordings.
 */
export function takeFiles(path) {
  if (!path) return []
  const stem = path.replace(/\.[^./\\]+$/, '')
  return ['', '-screen', '-camera'].flatMap((role) =>
    ['.mkv', '.mp4', '.mov'].map((extension) => `${stem}${role}${extension}`)
  )
}

/**
 * The outline's window is at level 101 (`ring_light/macos.rs`). The test
 * picture goes right under it, above the menu bar (24) and the Dock (20), so
 * the check sees the window at the level streamers get.
 */
export const PICTURE_LEVEL = 100

/**
 * The test camera's colours for this check: its usual room is magenta, and
 * where that blurs into the hair it comes close to the marker.
 */
export const QUIET_CAMERA = {
  schema: 1,
  room: { cellsPerHeight: 54, magenta: [30, 90, 60], cyan: [60, 120, 90], seed: 283 },
  person: {
    centreX: 0.5,
    sway: 0.02,
    swayPeriodSeconds: 2,
    skin: [170, 180, 150],
    hair: [40, 50, 40],
    shirt: [200, 210, 180]
  }
}

/**
 * The share of the Screen file the app says its spots cover. `display` is the
 * real screen and `video` the file: a screen of another shape is fitted into
 * it whole, between bars.
 */
export function expectedShare(spots, display, video) {
  const area = (spots ?? []).reduce(
    (sum, spot) => sum + spot.covered.width * spot.covered.height,
    0
  )
  const shape = display.width / display.height / (video.width / video.height)
  return (area / (display.width * display.height)) * Math.min(shape, 1 / shape)
}

/**
 * What about the window makes a pass prove nothing. `windows` is front to back
 * and `picture` the test picture's place; `last` is the state as the clip ends.
 */
export function windowFailures(state, windows, picture, last = state) {
  const failures = placeFailures(state?.window, windows, picture)
  if (!state?.window) return failures
  if (state.lit !== true) failures.push(`the outline is not lit (${state.line})`)
  else if (last?.lit !== true)
    failures.push(`the outline went dark during the clip (${last?.line})`)
  if (last?.window?.windowNumber !== state.window.windowNumber)
    failures.push('the outline got another window during the clip')
  return failures
}

/** The window alone, lit or not: what a dry run can check. */
export function placeFailures(window, windows, picture) {
  if (!window) return ['the outline has no window']
  const failures = coverFailures(windows, picture)
  if (window.sharingType !== 'read-only')
    failures.push(
      `the window's sharing type is ${window.sharingType}, not read-only: macOS could hide it by itself`
    )
  const at = windows.findIndex((entry) => entry.id === window.windowNumber)
  if (at < 0) failures.push(`its window ${window.windowNumber} is not on screen`)
  // Behind the test picture nothing could leak, and nothing is proved.
  else if (failures.length === 0 && pictureAt(windows, picture) < at)
    failures.push('the outline is behind the test picture')
  // It must take no click and no focus, whatever the pass.
  for (const [key, wanted] of [
    ['ignoresMouseEvents', true],
    ['nonactivatingPanel', true],
    ['isKey', false]
  ])
    if (window[key] !== wanted) failures.push(`its window's ${key} is ${window[key]}`)
  return failures
}

/** A pass's verdict from the Screen file's frames and the finished video's. */
export function judgeBlindSpotsPass({
  negative,
  screen,
  finished,
  expected,
  windowNumber,
  leftOut,
  setup = []
}) {
  const failures = setup.map((failure) => `proves nothing: ${failure}`)
  if (!(screen.frames > 0)) failures.push('no frame could be read from the Screen file')
  if (!(finished.frames > 0)) failures.push('no frame could be read from the finished video')
  if (negative) {
    if (!(screen.worst > MIN_SEEN_RATIO))
      failures.push(
        `negative control: no frame of the Screen file shows the outline (worst ${screen.worst}, needs over ${MIN_SEEN_RATIO}), so the check can't see it and proves nothing (STOP)`
      )
    else {
      // It leaked on purpose: now its place can be read off the picture.
      const off = Math.abs(screen.worst - expected) / expected
      if (!(off <= MAX_SIZE_ERROR))
        failures.push(`the outline covers ${screen.worst} of the screen, the app said ${expected}`)
      if (finished.worst > screen.worst * MAX_UNCOVERED_SHARE)
        failures.push(
          `the outline is not where the camera is: ${finished.worst} of the finished picture shows it`
        )
    }
  } else {
    for (const [name, read] of [
      ['Screen file', screen],
      ['finished video', finished]
    ]) {
      const leaked = read.ratios.filter((ratio) => ratio >= MAX_CLEAN_RATIO).length
      if (leaked > 0) {
        const first = read.ratios.findIndex((ratio) => ratio >= MAX_CLEAN_RATIO)
        failures.push(
          `${leaked} of ${read.frames} frames of the ${name} show the outline, first at frame ${first}`
        )
      }
    }
    if (typeof windowNumber !== 'number' || !leftOut?.includes(windowNumber))
      failures.push(
        `the capture's filter never took the outline (window ${windowNumber}, filter holds ${JSON.stringify(leftOut ?? null)})`
      )
    if (screen.moving < MIN_MOVING_FRAMES)
      failures.push(
        `the picture did not come back: ${screen.moving} moving frames at the end, needs ${MIN_MOVING_FRAMES}`
      )
  }
  return { pass: failures.length === 0, failures }
}

/**
 * Whether two covered areas are the same corner of the desktop. Not to the
 * pixel: the Preview draws on a smaller canvas than the one the backend works
 * the place out on while the Preview rests, and each rounds to its own pixels.
 */
export function samePlace(a, b) {
  const sides = (area) => [area.x, area.y, area.x + area.width, area.y + area.height]
  return Boolean(a && b) && sides(a).every((side, at) => Math.abs(side - sides(b)[at]) <= 8)
}

/** Every screen or window a scene shows, other than the agreed one. */
export function strangeSources(value, agreed) {
  const found = new Set()
  const walk = (at) => {
    if (typeof at === 'string') {
      if (/^(screen|window):./.test(at) && at !== agreed) found.add(at)
    } else if (at && typeof at === 'object') Object.values(at).forEach(walk)
  }
  walk(value)
  return [...found]
}

/**
 * The same grab, and an app that never says its outline is dark. `answer` is
 * what Record said (null when it started), `after` the app's state then.
 */
export function judgeRefusedPass({ answer, after }) {
  const failures = []
  if (answer === null) failures.push('Record started without a word about the outline')
  else if (!answer.includes('Turn off Blind spots, then record or go live again.'))
    failures.push(`Record was refused, but not with what to do: ${answer}`)
  if (after?.on !== true || after.lit !== true)
    failures.push('the outline did not come back by itself')
  return { pass: failures.length === 0, failures }
}

/**
 * Record, tried again when the backend refuses because the screen gave no
 * picture within its 750 ms, which a slow machine can miss. Such a start
 * records nothing. Any other refusal is an answer, and is passed on at once.
 */
export async function startPatiently(start, { tries, pause }) {
  for (let left = tries - 1; ; left -= 1) {
    try {
      return await start()
    } catch (error) {
      if (left <= 0 || !/preview source\(s\) produced no frames/.test(error?.message)) throw error
      console.log(`the screen gave no picture in time: trying again (${left} left)`)
      await pause()
    }
  }
}

/**
 * Whether FFmpeg really records the one screen there is: `commands` are the
 * running command lines, `devices` is what FFmpeg lists. Without a screen to
 * name, a session falls back to a test pattern, which moves and is clean too.
 */
export function grabFailures(commands, devices) {
  const screens = [...devices.matchAll(/\[(\d+)\] Capture screen \d+/g)].map(([, at]) => at)
  if (screens.length !== 1) return [`FFmpeg lists ${screens.length} screens, not one`]
  const opened = commands
    .filter((command) => /ffmpeg/i.test(command))
    .flatMap((command) => [...command.matchAll(/-f avfoundation .*?-i (\d+):none/g)])
    .map(([, at]) => at)
  return opened.includes(screens[0])
    ? []
    : [
        `no FFmpeg records the screen (it lists ${screens[0]}, open: ${opened.join(', ') || 'none'})`
      ]
}

/**
 * FFmpeg's own grab of the screen. No filter can keep the outline out, so it
 * has to have been dark, and the session has to have waited for that word.
 * `last` is the app's state while it recorded.
 */
export function judgeGrabPass({ finished, last, setup = [] }) {
  const failures = [...setup]
  const hold = last?.status?.hold
  if (typeof hold !== 'number')
    failures.push(
      'proves nothing: the recording did not go through the grab that needs a dark outline'
    )
  else if (last.cleared !== hold) failures.push(`the app never answered hold ${hold}`)
  if (last?.on !== true) failures.push('proves nothing: Blind spots was not on')
  if (last?.lit !== false) failures.push('the outline is lit while FFmpeg grabs the screen')
  if (!(finished.frames > 0)) failures.push('no frame could be read from the finished video')
  const leaked = finished.ratios.filter((ratio) => ratio >= MAX_CLEAN_RATIO).length
  if (leaked > 0) failures.push(`${leaked} of ${finished.frames} frames show the outline`)
  if (finished.moving < MIN_MOVING_FRAMES)
    failures.push(`the picture does not move: ${finished.moving} moving frames`)
  return { pass: failures.length === 0, failures }
}
