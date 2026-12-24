/**
 * Waits until an element has kept its place for `stillMs`, and returns it.
 *
 * Right after a start the Studio's rows still move: the row under the Preview
 * jumped by 26 points 1.0 to 1.5 s after the app was ready (hosted Mac, 24
 * December). The GPUI app drops a click whose element is gone from under the
 * pointer at release, so a smoke that clicks into such a jump loses its click.
 */
export async function waitUntilStill(
  read,
  { stillMs = 2000, timeoutMs = 15_000, pollMs = 50, now = () => performance.now(), sleep } = {}
) {
  const pause = sleep ?? ((ms) => new Promise((done) => setTimeout(done, ms)))
  const startedAt = now()
  const places = []
  for (;;) {
    const element = await read()
    const at = now()
    const place = JSON.stringify(element?.bounds ?? null)
    if (places.at(-1)?.place !== place) places.push({ ms: Math.round(at - startedAt), place, at })
    if (element?.bounds && at - places.at(-1).at >= stillMs) return element
    if (at - startedAt >= timeoutMs) {
      const path = places.map(({ ms, place: where }) => `${ms} ms ${where}`).join(', ')
      throw new Error(`It did not stand still for ${stillMs} ms within ${timeoutMs} ms: ${path}`)
    }
    await pause(pollMs)
  }
}
