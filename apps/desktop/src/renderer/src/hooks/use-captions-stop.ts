import { useEffect, useRef } from 'react'

/** How long between two `captions.stop` requests, and how long a stop may take
 * before the page says captions aren't off yet (the app core's `STOP_RETRY`). */
export const CAPTIONS_STOP_RETRY_MS = 1_000

/**
 * Asks for `captions.stop` until captions are off: at once, then once a
 * second for as long as `wanted` holds and no request is on its way
 * (`canAsk`). One failed request used to be the last one: the page read Off
 * while the microphone kept going to the service.
 *
 * It has to work on every page, so it loads at start: keep it short.
 */
export function useCaptionsStop(wanted: boolean, canAsk: boolean, stop: () => Promise<void>): void {
  const askedRef = useRef(false)
  useEffect(() => {
    if (!wanted) askedRef.current = false
    if (!wanted || !canAsk) return
    // A refusal is answered by asking again.
    const ask = (): void => void stop().catch(() => {})
    if (!askedRef.current) ask()
    askedRef.current = true
    const timer = setInterval(ask, CAPTIONS_STOP_RETRY_MS)
    return () => clearInterval(timer)
  }, [canAsk, stop, wanted])
}
