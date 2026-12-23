// The pure parts of `smoke:notes-prompter` (plan 281 S1): what one window of
// Notes playing its text must have done, from two of the app's own readings.

/** The most redraws a second. */
export const MAX_REDRAWS = 60

/**
 * Redraws against the distance: one for each device pixel the text moved, or
 * 60 a second when that is less. `slack` allows for a loaded machine, whose
 * late timers move more than one pixel at a time (fewer redraws, never more).
 */
export function redrawFailures({ before, after, seconds, scale, slack = 0.25 }) {
  const failures = []
  const movedPx = before.remainingPx - after.remainingPx
  const draws = after.draws - before.draws
  const wanted = Math.min(movedPx * scale, MAX_REDRAWS * seconds)
  if (!(movedPx > 0)) failures.push(`the text did not move (${movedPx} px)`)
  if (draws > wanted * 1.05 + 3)
    failures.push(`${draws} redraws for ${wanted.toFixed(1)} steps: it draws when nothing changed`)
  if (draws < wanted * (1 - slack) - 2)
    failures.push(`only ${draws} redraws for ${wanted.toFixed(1)} steps: it jumps`)
  return failures
}

/** The pace held, against the time the app said was left. */
export function paceFailures({ before, after, seconds, tolerance = 0.08 }) {
  const passed = before.secondsLeft - after.secondsLeft
  return Math.abs(passed - seconds) > seconds * tolerance + 0.15
    ? [`${passed.toFixed(2)} s of text went by in ${seconds.toFixed(2)} s`]
    : []
}

/** The words on the reading line before a new layout are still on it. */
export function placeFailures({ text, before, after, what }) {
  const row = text.slice(after.place, before.place)
  return after.place <= before.place && row.length < 120 && !row.includes('\n')
    ? []
    : [`${what}: the reading line went from ${before.place} to ${after.place}`]
}
