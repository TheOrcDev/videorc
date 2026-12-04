// The GPUI status bar's session words for a smoke, in a debug or a release
// build.
//
// The engine button (`Shell::open-health`) is named by the session's own
// words ("Ready", "Recording", "On air"…). A debug build prints element ids in
// the accessibility tree, so `{ id: 'open-health' }` finds it; a release
// build prints none (gpui's provenance is debug-only, ui-driver gap 5), so
// that selector never matches there and a smoke timed out at "Timed out
// waiting for id open-health". Without ids, the words come from
// `studio-state`'s `sessionStatus` (the same `transport::session_status` the
// button is named by), and the button is then found on screen by those
// words, so the read still proves the status bar shows them.

/** How long the id read waits before trying the release path. */
export const STATUS_BAR_ID_WAIT_MS = 2_000

// Drivers whose app was seen printing no element ids: the release path found
// the bar's button and it had no id. Their later reads skip the id wait, so a
// smoke that polls the bar (captions-live) spends it once per run, not on
// every poll. A miss alone proves nothing (the bar may not be drawn yet).
const driversWithoutIds = new WeakSet()

/**
 * The status bar's words: `{ words, via }`, `via` naming the path that read
 * them (`id` in a debug build, `session-status` without element ids).
 * `ui` is a GPUI ui-driver, `smokeCommand(name, params)` a smoke command.
 */
export async function readGpuiStatusBar(
  ui,
  smokeCommand,
  { timeoutMs = 15_000, idWaitMs = STATUS_BAR_ID_WAIT_MS } = {}
) {
  if (!driversWithoutIds.has(ui)) {
    try {
      const node = await ui.waitFor({ id: 'open-health' }, { timeoutMs: idWaitMs })
      return { words: node?.label ?? '', via: 'id' }
    } catch {
      // No element ids (a release build), or the bar isn't drawn yet.
    }
  }
  const deadline = Date.now() + timeoutMs
  let last = null
  for (;;) {
    const state = await smokeCommand('studio-state', {})
    const words = state?.sessionStatus ?? ''
    last = words
    if (words) {
      try {
        const node = await ui.waitFor(
          { name: words, role: 'button' },
          { timeoutMs: Math.min(2_000, Math.max(0, deadline - Date.now())) }
        )
        if (node && !node.id) driversWithoutIds.add(ui)
        return { words, via: 'session-status' }
      } catch {
        // The words changed or the bar hasn't drawn them yet: ask again.
      }
    }
    if (Date.now() >= deadline) {
      throw new Error(
        `The status bar never showed the session's words (last studio-state sessionStatus ${JSON.stringify(last)}).`
      )
    }
    await new Promise((done) => setTimeout(done, 250))
  }
}
